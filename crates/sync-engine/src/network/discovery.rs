//! Finding devices on the network. Says nothing about who they are.

use super::*;

/// A peer found by discovery. This is a hint that a SyncFlow device
/// exists at `host:tcp_port` — it authenticates nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredPeer {
    pub name: String,
    pub host: String,
    pub tcp_port: u16,
    pub protocol: Option<u32>,
    /// Content hash algorithm the peer announced, if any.
    pub hash_algorithm: Option<String>,
}

pub(super) fn parse_announce(data: &[u8], host: &str) -> Option<DiscoveredPeer> {
    let message: Value = serde_json::from_slice(data).ok()?;
    if msg_type(&message) != "announce" {
        return None;
    }
    let tcp_port = message
        .get("tcp_port")
        .and_then(Value::as_u64)
        .and_then(|port| u16::try_from(port).ok())
        .unwrap_or(DEFAULT_PEER_PORT);
    Some(DiscoveredPeer {
        name: message
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
        host: host.to_string(),
        tcp_port,
        protocol: message
            .get("protocol")
            .and_then(Value::as_u64)
            .and_then(|protocol| u32::try_from(protocol).ok()),
        hash_algorithm: message
            .get("hash_algorithm")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

pub(super) fn collect_peers(found: Vec<DiscoveredPeer>) -> Vec<DiscoveredPeer> {
    let mut peers: BTreeMap<(String, u16), DiscoveredPeer> = BTreeMap::new();
    for peer in found {
        peers.insert((peer.host.clone(), peer.tcp_port), peer);
    }
    let mut peers: Vec<DiscoveredPeer> = peers.into_values().collect();
    peers.sort_by(|a, b| {
        (a.name.as_str(), a.host.as_str()).cmp(&(b.name.as_str(), b.host.as_str()))
    });
    peers
}

/// Look for peers for `timeout`. `target` is a broadcast address or one host.
pub fn discover_peers(
    timeout: Duration,
    port: u16,
    target: &str,
) -> PeerResult<Vec<DiscoveredPeer>> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    if target.ends_with(".255") {
        socket.set_broadcast(true)?;
    }
    let probe = serde_json::to_vec(&json!({
        "type": "discover",
        "protocol": PROTOCOL_VERSION,
    }))?;
    socket.send_to(&probe, format!("{target}:{port}"))?;

    let deadline = Instant::now() + timeout;
    let mut found: Vec<DiscoveredPeer> = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        socket.set_read_timeout(Some(remaining))?;
        match socket.recv_from(&mut buffer) {
            Ok((length, addr)) => {
                if let Some(peer) = parse_announce(&buffer[..length], &addr.ip().to_string()) {
                    found.push(peer);
                }
            }
            Err(err)
                if err.kind() == std::io::ErrorKind::WouldBlock
                    || err.kind() == std::io::ErrorKind::TimedOut =>
            {
                break;
            }
            Err(err) => return Err(PeerError::Io(err)),
        }
    }
    // Also ask Bonjour/mDNS when searching the whole LAN.
    if target == "255.255.255.255" {
        found.extend(browse_mdns(Duration::from_secs(1).min(timeout)));
    }
    Ok(collect_peers(found))
}

pub(super) const MDNS_SERVICE: &str = "_syncflow._tcp.local.";

/// Best effort: any mDNS failure just means no extra peers.
pub(super) fn browse_mdns(timeout: Duration) -> Vec<DiscoveredPeer> {
    let mut found = Vec::new();
    let Ok(daemon) = mdns_sd::ServiceDaemon::new() else {
        return found;
    };
    let Ok(events) = daemon.browse(MDNS_SERVICE) else {
        return found;
    };
    let deadline = Instant::now() + timeout;
    while let Ok(event) = events.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        if let mdns_sd::ServiceEvent::ServiceResolved(info) = event {
            if let Some(address) = info.get_addresses_v4().into_iter().next() {
                found.push(DiscoveredPeer {
                    name: info
                        .get_property_val_str("name")
                        .unwrap_or("unknown")
                        .to_string(),
                    host: address.to_string(),
                    tcp_port: info.get_port(),
                    protocol: Some(PROTOCOL_VERSION),
                    hash_algorithm: info.get_property_val_str("hash").map(str::to_string),
                });
            }
        }
    }
    let _ = daemon.shutdown();
    found
}

/// Advertise over Bonjour/mDNS; dropping the daemon's handle is not
/// enough, so the responder shuts it down on stop.
pub(super) fn advertise_mdns(name: &str, tcp_port: u16) -> Option<mdns_sd::ServiceDaemon> {
    let daemon = mdns_sd::ServiceDaemon::new().ok()?;
    let id = util::generate_uuid_v4();
    let properties = [("name", name), ("hash", HASH_ALGORITHM)];
    let info = mdns_sd::ServiceInfo::new(
        MDNS_SERVICE,
        &format!("syncflow-{}", &id[..8]),
        &format!("syncflow-{}.local.", &id[..8]),
        "",
        tcp_port,
        &properties[..],
    )
    .ok()?
    .enable_addr_auto();
    daemon.register(info).ok()?;
    Some(daemon)
}

/// Answers UDP discovery probes with this device's name and TCP port.
/// Dropping (or [`DiscoveryResponder::stop`]) ends the responder thread.
pub struct DiscoveryResponder {
    port: u16,
    /// Where a packet wakes the thread that waits for them.
    wake: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    mdns: Option<mdns_sd::ServiceDaemon>,
}

impl std::fmt::Debug for DiscoveryResponder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscoveryResponder")
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

impl DiscoveryResponder {
    pub fn start(name: &str, tcp_port: u16, host: &str, udp_port: u16) -> PeerResult<Self> {
        let socket = UdpSocket::bind(format!("{host}:{udp_port}"))?;
        let mut wake = socket.local_addr()?;
        if wake.ip().is_unspecified() {
            wake.set_ip(Ipv4Addr::LOCALHOST.into());
        }
        let port = wake.port();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        // Loopback-only responders stay off the network.
        let mdns = (host == "0.0.0.0")
            .then(|| advertise_mdns(name, tcp_port))
            .flatten();
        let name = name.to_string();
        let thread = thread::Builder::new()
            .name("syncflow-discovery".to_string())
            .spawn(move || {
                let reply = serde_json::to_vec(&json!({
                    "type": "announce",
                    "name": name,
                    "tcp_port": tcp_port,
                    "protocol": PROTOCOL_VERSION,
                    "hash_algorithm": HASH_ALGORITHM,
                }))
                .unwrap_or_default();
                let mut buffer = [0u8; 4096];
                // Waits for a packet; stopping sends one.
                loop {
                    let received = socket.recv_from(&mut buffer);
                    if thread_stop.load(Ordering::SeqCst) {
                        return;
                    }
                    match received {
                        Ok((length, addr)) => {
                            let is_discover = serde_json::from_slice::<Value>(&buffer[..length])
                                .map(|message| msg_type(&message) == "discover")
                                .unwrap_or(false);
                            if is_discover {
                                let _ = socket.send_to(&reply, addr);
                            }
                        }
                        Err(err)
                            if err.kind() == std::io::ErrorKind::WouldBlock
                                || err.kind() == std::io::ErrorKind::TimedOut =>
                        {
                            continue;
                        }
                        Err(_) => return,
                    }
                }
            })?;
        Ok(DiscoveryResponder {
            port,
            wake,
            stop,
            thread: Some(thread),
            mdns,
        })
    }

    /// The bound UDP port (useful when started with port 0).
    #[cfg(test)]
    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn stop(&mut self) {
        if let Some(daemon) = self.mdns.take() {
            let _ = daemon.shutdown();
        }
        self.stop.store(true, Ordering::SeqCst);
        let Some(thread) = self.thread.take() else {
            return;
        };
        // The thread ends at its next packet, so send one.
        let woken =
            UdpSocket::bind("127.0.0.1:0").and_then(|socket| socket.send_to(&[0], self.wake));
        if woken.is_ok() {
            let _ = thread.join();
        }
    }
}

impl Drop for DiscoveryResponder {
    fn drop(&mut self) {
        self.stop();
    }
}
