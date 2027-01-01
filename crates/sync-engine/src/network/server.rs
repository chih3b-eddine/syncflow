//! Answers other devices.

use super::*;

/// Settings for [`PeerServer`]. New devices can pair while `pairing_code` is set.
#[derive(Clone)]
pub struct PeerServerConfig {
    pub state_dir: PathBuf,
    pub host: String,
    pub port: u16,
    pub name: String,
    pub pairing_code: Option<String>,
    pub tls: Option<DeviceIdentity>,
}

impl PeerServerConfig {
    pub fn new(state_dir: impl Into<PathBuf>) -> Self {
        PeerServerConfig {
            state_dir: state_dir.into(),
            host: "0.0.0.0".to_string(),
            port: DEFAULT_PEER_PORT,
            name: default_device_name(),
            pairing_code: None,
            tls: None,
        }
    }
}

impl fmt::Debug for PeerServerConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PeerServerConfig")
            .field("state_dir", &self.state_dir)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("name", &self.name)
            .field("pairing_code", &self.pairing_code.as_ref().map(|_| "<set>"))
            .field("tls", &self.tls)
            .finish_non_exhaustive()
    }
}

/// Fallback device name when the caller gives none.
pub(super) fn default_device_name() -> String {
    for variable in ["HOSTNAME", "COMPUTERNAME"] {
        if let Ok(name) = std::env::var(variable) {
            if !name.trim().is_empty() {
                return name;
            }
        }
    }
    "SyncFlow device".to_string()
}

/// The pairing code on offer. It works once, for a while, and for a few wrong tries.
#[derive(Debug)]
pub(super) struct PairingOffer {
    code: Option<String>,
    failures: u32,
    since: Instant,
}

impl PairingOffer {
    fn new(code: Option<String>) -> Self {
        PairingOffer {
            code,
            failures: 0,
            since: Instant::now(),
        }
    }

    fn current(&self) -> Option<String> {
        self.code
            .clone()
            .filter(|_| self.since.elapsed() < PAIRING_CODE_LIFETIME)
    }

    /// Count a try before its outcome is known, so that parallel or
    /// abandoned tries count too. A right one withdraws the code anyway.
    fn count_try(&mut self) {
        self.failures += 1;
        if self.failures >= MAX_PAIRING_ATTEMPTS {
            self.code = None;
        }
    }
}

impl fmt::Debug for ServerState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServerState")
            .field("state_dir", &self.state_dir)
            .finish_non_exhaustive()
    }
}

pub(super) struct ServerState {
    state_dir: PathBuf,
    registry: Mutex<DeviceRegistry>,
    name: String,
    pairing_code: Arc<Mutex<PairingOffer>>,
    /// Of this server's certificate; `None` without encryption.
    fingerprint: Option<String>,
    /// Serialized writes: one sync session at a time.
    sync_lock: Mutex<()>,
    /// Counts what other devices changed here.
    news: AtomicU64,
    /// Ids of paired devices that connected since the app last asked.
    heard: Mutex<BTreeSet<String>>,
    /// What paired devices said has changed there, until the app asks.
    told: Mutex<BTreeMap<String, Vec<Changes>>>,
    /// Called when there is something new for the app.
    listener: Mutex<Option<Listener>>,
}

/// Called from the server's threads.
pub type Listener = Arc<dyn Fn() + Send + Sync>;

impl ServerState {
    /// Another device changed something here.
    fn news(&self) {
        self.news.fetch_add(1, Ordering::SeqCst);
        self.tell();
    }

    fn tell(&self) {
        let listener = lock(&self.listener).clone();
        if let Some(listener) = listener {
            listener();
        }
    }
}

/// Serves the folders of accepted rules to paired peers over TCP until stopped or dropped.
#[derive(Debug)]
pub struct PeerServer {
    port: u16,
    /// Where a connection wakes the thread that waits for them.
    wake: SocketAddr,
    name: String,
    pairing_code: Arc<Mutex<PairingOffer>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    state: Arc<ServerState>,
}

impl PeerServer {
    pub fn start(config: PeerServerConfig) -> PeerResult<Self> {
        let tls = config.tls.as_ref().map(tls::server_config).transpose()?;
        fs::create_dir_all(&config.state_dir)?;
        let listener = TcpListener::bind(format!("{}:{}", config.host, config.port))?;
        let mut wake = listener.local_addr()?;
        if wake.ip().is_unspecified() {
            wake.set_ip(Ipv4Addr::LOCALHOST.into());
        }
        let port = wake.port();
        let pairing_code = Arc::new(Mutex::new(PairingOffer::new(config.pairing_code.clone())));
        let fingerprint = match &config.tls {
            Some(identity) => Some(identity.fingerprint()?),
            None => None,
        };
        let state = Arc::new(ServerState {
            state_dir: config.state_dir.clone(),
            registry: Mutex::new(DeviceRegistry::new(config.state_dir.clone())),
            name: config.name.clone(),
            pairing_code: Arc::clone(&pairing_code),
            fingerprint,
            sync_lock: Mutex::new(()),
            news: AtomicU64::new(0),
            heard: Mutex::default(),
            told: Mutex::default(),
            listener: Mutex::default(),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let serving = Arc::clone(&state);
        let open = Arc::new(());
        let thread = thread::Builder::new()
            .name("syncflow-peer-server".to_string())
            .spawn(move || {
                // Waits for a connection; stopping makes one.
                loop {
                    let accepted = listener.accept();
                    if thread_stop.load(Ordering::SeqCst) {
                        return;
                    }
                    match accepted {
                        Ok((stream, _addr)) => {
                            // Each connection holds a clone; the listener holds one.
                            if Arc::strong_count(&open) > MAX_CONNECTIONS {
                                continue;
                            }
                            let slot = Arc::clone(&open);
                            let state = Arc::clone(&state);
                            let tls = tls.clone();
                            let _ = thread::Builder::new()
                                .name("syncflow-peer-connection".to_string())
                                .spawn(move || {
                                    handle_connection(&state, stream, tls);
                                    drop(slot);
                                });
                        }
                        // Out of sockets, for example: not in a tight loop.
                        Err(_) => thread::sleep(Duration::from_millis(250)),
                    }
                }
            })?;
        Ok(PeerServer {
            port,
            wake,
            name: config.name,
            pairing_code,
            stop,
            thread: Some(thread),
            state: serving,
        })
    }

    /// The bound TCP port (useful when started with port 0).
    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether another device is syncing with this one right now.
    pub fn is_syncing(&self) -> bool {
        self.state.sync_lock.try_lock().is_err()
    }

    /// Grows whenever another device paired, changed the rules or finished a sync.
    pub fn news(&self) -> u64 {
        self.state.news.load(Ordering::SeqCst)
    }

    /// Paired devices that connected since the last call: they can be reached again.
    pub fn heard_from(&self) -> Vec<String> {
        std::mem::take(&mut *lock(&self.state.heard))
            .into_iter()
            .collect()
    }

    /// What paired devices said has changed there since the last call. A device that said
    /// so can be reached.
    pub fn told_changes(&self) -> Vec<DeviceChanges> {
        std::mem::take(&mut *lock(&self.state.told))
            .into_iter()
            .map(|(device, told)| DeviceChanges {
                rules: seen_from(&self.state.state_dir, &device, told),
                device,
            })
            .collect()
    }

    /// Have `listener` called whenever [`Self::news`], [`Self::heard_from`] or
    /// [`Self::told_changes`] has something new.
    pub fn set_listener(&self, listener: Option<Listener>) {
        *lock(&self.state.listener) = listener;
    }

    /// Allow pairing with this code, or stop allowing it. Only show the code on screen.
    pub fn set_pairing_code(&self, pairing_code: Option<String>) {
        *lock(&self.pairing_code) = PairingOffer::new(pairing_code);
    }

    pub fn pairing_code(&self) -> Option<String> {
        lock(&self.pairing_code).current()
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let Some(thread) = self.thread.take() else {
            return;
        };
        // The thread ends at its next connection, so make one.
        if TcpStream::connect_timeout(&self.wake, Duration::from_secs(2)).is_ok() {
            let _ = thread.join();
        }
    }
}

impl Drop for PeerServer {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(super) fn handle_connection(
    state: &ServerState,
    stream: TcpStream,
    tls: Option<Arc<rustls::ServerConfig>>,
) {
    let _ = stream.set_read_timeout(Some(LOGIN_TIMEOUT));
    let _ = stream.set_write_timeout(Some(SESSION_TIMEOUT));
    let _ = stream.set_nodelay(true);
    let Ok(address) = stream.peer_addr() else {
        return;
    };
    let socket = stream.try_clone().ok();
    let stream: Box<dyn Stream> = match tls {
        Some(config) => match tls::accept(stream, config) {
            Ok(stream) => stream,
            Err(_) => return,
        },
        None => Box::new(stream),
    };
    let mut io = FrameIo::new(stream, socket);
    io.max_header = MAX_UNPAIRED_HEADER_BYTES;
    // Connection-level failures end the session quietly; per-file failures are reported inside the sync itself.
    let _ = serve_connection(state, &mut io, address.ip());
}

/// Whether a version both sides know exists. A side that names no oldest version knows only one.
pub(super) fn shares_protocol(message: &Value) -> bool {
    let Some(newest) = msg_u64(message, "protocol") else {
        return false;
    };
    let oldest = msg_u64(message, "min_protocol").unwrap_or(newest);
    newest >= u64::from(MIN_PROTOCOL_VERSION) && oldest <= u64::from(PROTOCOL_VERSION)
}

pub(super) fn serve_connection(
    state: &ServerState,
    io: &mut FrameIo,
    host: IpAddr,
) -> PeerResult<()> {
    let hello = io.recv_msg()?;
    if msg_type(&hello) != "hello" || !shares_protocol(&hello) {
        let _ = io.send_msg(&json!({
            "type": "rejected",
            "reason": "unsupported protocol; update SyncFlow on both devices",
        }));
        return Ok(());
    }
    io.send_msg(&json!({
        "type": "hello_ack",
        "server_name": state.name,
        "protocol": PROTOCOL_VERSION,
        "min_protocol": MIN_PROTOCOL_VERSION,
        "pairing_available": lock(&state.pairing_code).current().is_some(),
        "hash_algorithm": HASH_ALGORITHM,
        "node_id": folder::node_id(&state.state_dir).ok(),
    }))?;
    let device = match authenticate(state, io, host)? {
        Some(device) => device,
        None => return Ok(()), // rejection already sent
    };
    io.max_header = MAX_HEADER_BYTES;
    io.set_read_timeout(SESSION_TIMEOUT);
    loop {
        let message = io.recv_msg()?;
        match msg_type(&message) {
            "bye" => return Ok(()),
            "rules" => match folder_net::serve_rules(&state.state_dir, io, &device.id, &message) {
                Ok(false) => {}
                Ok(true) => state.news(),
                Err(err) => {
                    let _ = io.send_msg(&json!({"type": "error", "reason": err.to_string()}));
                    return Err(err);
                }
            },
            "changes" => {
                match folder_net::serve_changes(&state.state_dir, io, &device.id, &message) {
                    Ok((partner, Some(told))) => {
                        lock(&state.told).insert(partner, told);
                        state.tell();
                    }
                    Ok((_, None)) => {}
                    Err(err) => {
                        let _ = io.send_msg(&json!({"type": "error", "reason": err.to_string()}));
                        return Err(err);
                    }
                }
            }
            "folder_open" => {
                let served = {
                    let _turn = wait_for_turn(state, io)?;
                    folder_net::serve_folder(&state.state_dir, io, &device.id, &message)
                };
                crate::home::forget_listed(&state.state_dir);
                state.news();
                if let Err(err) = served {
                    let _ = io.send_msg(&json!({"type": "error", "reason": err.to_string()}));
                    return Err(err);
                }
            }
            other => {
                let _ = io.send_msg(&json!({
                    "type": "error",
                    "reason": format!("unexpected {other}"),
                }));
                return Ok(());
            }
        }
    }
}

/// Wait for a sync with another device to end, telling this one now and then.
fn wait_for_turn<'a>(state: &'a ServerState, io: &mut FrameIo) -> PeerResult<MutexGuard<'a, ()>> {
    let mut told = Instant::now();
    loop {
        match state.sync_lock.try_lock() {
            Ok(turn) => return Ok(turn),
            Err(TryLockError::Poisoned(turn)) => return Ok(turn.into_inner()),
            Err(TryLockError::WouldBlock) => thread::sleep(Duration::from_millis(100)),
        }
        if told.elapsed() >= folder_net::SIGN_OF_LIFE {
            io.send_msg(&json!({"type": "working"}))?;
            told = Instant::now();
        }
    }
}

pub(super) fn authenticate(
    state: &ServerState,
    io: &mut FrameIo,
    host: IpAddr,
) -> PeerResult<Option<Device>> {
    let message = io.recv_msg()?;
    match msg_type(&message) {
        "pair_start" => {
            let code = {
                let mut offer = lock(&state.pairing_code);
                let code = offer.current();
                offer.count_try();
                code
            };
            let Some(code) = code else {
                io.send_msg(&json!({"type": "rejected", "reason": "pairing not offered"}))?;
                return Ok(None);
            };
            let started = pake::start_server(&code, state.fingerprint.as_deref());
            io.send_msg(&json!({"type": "pair_share", "share": pake::hex(&started.share)}))?;
            let proofs = started.finish(&pake::unhex(msg_str(&message, "share"))?)?;
            let message = io.recv_msg()?;
            // The other device proves first, so a guess teaches it nothing.
            if msg_type(&message) != "pair"
                || !constant_time_eq(
                    proofs.client.as_bytes(),
                    msg_str(&message, "proof").as_bytes(),
                )
            {
                let reason = if lock(&state.pairing_code).current().is_some() {
                    "wrong pairing code"
                } else {
                    "wrong pairing code; too many tries, show a new code"
                };
                io.send_msg(&json!({"type": "rejected", "reason": reason}))?;
                return Ok(None);
            }
            // A code pairs one device, unless a newer code was offered meanwhile.
            {
                let mut offer = lock(&state.pairing_code);
                if offer.code.as_ref() == Some(&code) {
                    offer.code = None;
                }
            }
            let device_name = {
                let name = msg_str(&message, "device_name");
                if name.is_empty() {
                    "unknown device"
                } else {
                    name
                }
            };
            let platform = {
                let platform = msg_str(&message, "platform");
                if platform.is_empty() {
                    "unknown"
                } else {
                    platform
                }
            };
            let (device, token) = {
                let registry = lock(&state.registry);
                let device = registry.register(device_name, platform)?;
                let token = registry.issue_token(&device.id)?;
                (device, token)
            };
            folder_net::accept_partner(
                &state.state_dir,
                &message,
                device_name,
                platform,
                host,
                &device.id,
            )?;
            state.news();
            io.send_msg(&json!({
                "type": "paired",
                "platform": std::env::consts::OS,
                "device_id": device.id,
                "token": token,
                "proof": proofs.server,
            }))?;
            Ok(Some(device))
        }
        "auth" => {
            let device_id = msg_str(&message, "device_id").to_string();
            let token = msg_str(&message, "token").to_string();
            let verified = {
                let registry = lock(&state.registry);
                registry.verify_token(&device_id, &token)?
            };
            if verified {
                let device = lock(&state.registry).get(&device_id)?;
                let partner = folder_net::note_address(&state.state_dir, &device.id, host);
                if let Some(partner) = partner {
                    lock(&state.heard).insert(partner);
                    state.tell();
                }
                io.send_msg(&json!({
                    "type": "auth_ok",
                    "device_id": device_id,
                }))?;
                Ok(Some(device))
            } else {
                io.send_msg(&json!({
                    "type": "rejected",
                    "reason": "authentication failed",
                }))?;
                Ok(None)
            }
        }
        "pair" => {
            // Older versions sent the code itself.
            io.send_msg(&json!({
                "type": "rejected",
                "reason": "update SyncFlow on this device to pair",
            }))?;
            Ok(None)
        }
        _ => {
            io.send_msg(&json!({
                "type": "rejected",
                "reason": "authentication required",
            }))?;
            Ok(None)
        }
    }
}
