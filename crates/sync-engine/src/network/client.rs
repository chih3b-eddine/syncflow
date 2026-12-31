//! Connects to another device.

use super::*;

/// Configuration for [`PeerClient`].
#[derive(Clone)]
pub struct PeerClientConfig {
    pub host: String,
    pub port: u16,
    pub device_name: String,
    pub platform: String,
    pub timeout: Duration,
    pub tls: Option<ServerCheck>,
}

impl PeerClientConfig {
    pub fn new(host: impl Into<String>, port: u16, device_name: impl Into<String>) -> Self {
        PeerClientConfig {
            host: host.into(),
            port,
            device_name: device_name.into(),
            platform: "unknown".to_string(),
            timeout: Duration::from_secs(60),
            tls: None,
        }
    }
}

impl fmt::Debug for PeerClientConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PeerClientConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("device_name", &self.device_name)
            .field("platform", &self.platform)
            .field("timeout", &self.timeout)
            .field("tls", &self.tls)
            .finish()
    }
}

/// Connects to a [`PeerServer`] to pair and sync a local folder.
#[derive(Debug)]
pub struct PeerClient {
    config: PeerClientConfig,
    server_name: Mutex<Option<String>>,
    server_node_id: Mutex<Option<String>>,
    server_fingerprint: tls::SeenCertificate,
}

impl PeerClient {
    pub fn new(config: PeerClientConfig) -> Self {
        PeerClient {
            config,
            server_name: Mutex::new(None),
            server_node_id: Mutex::new(None),
            server_fingerprint: Default::default(),
        }
    }

    /// Server name from the most recent handshake, if any.
    pub fn server_name(&self) -> Option<String> {
        lock(&self.server_name).clone()
    }

    /// Folder-sync identity from the most recent handshake, if any.
    pub fn server_node_id(&self) -> Option<String> {
        lock(&self.server_node_id).clone()
    }

    /// The server's certificate fingerprint, when connected over TLS.
    pub fn server_fingerprint(&self) -> Option<String> {
        lock(&self.server_fingerprint).clone()
    }

    pub(crate) fn open(&self) -> PeerResult<FrameIo> {
        let mut last_error: Option<std::io::Error> = None;
        let mut stream: Option<TcpStream> = None;
        for address in (self.config.host.as_str(), self.config.port).to_socket_addrs()? {
            match TcpStream::connect_timeout(&address, self.config.timeout.min(CONNECT_TIMEOUT)) {
                Ok(connected) => {
                    stream = Some(connected);
                    break;
                }
                Err(err) => last_error = Some(err),
            }
        }
        let stream = match stream {
            Some(stream) => stream,
            None => {
                return Err(PeerError::Io(last_error.unwrap_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::AddrNotAvailable,
                        format!("no address for {}:{}", self.config.host, self.config.port),
                    )
                })));
            }
        };
        stream.set_read_timeout(Some(self.config.timeout))?;
        stream.set_write_timeout(Some(self.config.timeout))?;
        let _ = stream.set_nodelay(true);
        let socket = stream.try_clone().ok();
        let stream: Box<dyn Stream> = match &self.config.tls {
            Some(config) => tls::connect(
                stream,
                &self.config.host,
                config,
                Arc::clone(&self.server_fingerprint),
            )?,
            None => Box::new(stream),
        };
        let mut io = FrameIo::new(stream, socket);
        io.send_msg(&json!({
            "type": "hello",
            "protocol": PROTOCOL_VERSION,
            "min_protocol": MIN_PROTOCOL_VERSION,
            "device_name": self.config.device_name,
            "platform": self.config.platform,
            "hash_algorithm": HASH_ALGORITHM,
        }))?;
        let ack = io.recv_msg()?;
        if msg_type(&ack) != "hello_ack" {
            let reason = msg_str(&ack, "reason");
            return Err(PeerError::Protocol(format!(
                "unexpected handshake reply: {}",
                if reason.is_empty() {
                    ack.to_string()
                } else {
                    reason.to_string()
                }
            )));
        }
        *lock(&self.server_name) = ack
            .get("server_name")
            .and_then(Value::as_str)
            .map(str::to_string);
        *lock(&self.server_node_id) = ack
            .get("node_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        // Fail before sending a code or token if the hash algorithms differ.
        if let Some(algorithm) = ack.get("hash_algorithm").and_then(Value::as_str) {
            if algorithm != HASH_ALGORITHM {
                return Err(PeerError::Protocol(format!(
                    "unsupported hash algorithm {algorithm:?}: this peer \
                     uses {HASH_ALGORITHM} and hashes are never compared \
                     across algorithms"
                )));
            }
        }
        Ok(io)
    }

    /// Pair by showing that both sides know `code`, then send `request`.
    /// The answer is only returned once the other device has proven itself.
    pub(crate) fn prove_code(
        &self,
        io: &mut FrameIo,
        code: &str,
        mut request: Value,
    ) -> PeerResult<Value> {
        let rejected = |reply: &Value| {
            let reason = msg_str(reply, "reason");
            let reason = if reason == "authentication required" {
                "the other device needs a newer version of SyncFlow"
            } else if reason.is_empty() {
                "the other device gave no reason"
            } else {
                reason
            };
            PeerError::Pairing(format!("pairing rejected: {reason}"))
        };
        let started = pake::start_client(code, self.server_fingerprint().as_deref());
        io.send_msg(&json!({"type": "pair_start", "share": pake::hex(&started.share)}))?;
        let reply = io.recv_msg()?;
        if msg_type(&reply) != "pair_share" {
            return Err(rejected(&reply));
        }
        let proofs = started.finish(&pake::unhex(msg_str(&reply, "share"))?)?;
        request["proof"] = json!(proofs.client);
        io.send_msg(&request)?;
        let reply = io.recv_msg()?;
        if msg_type(&reply) != "paired" {
            return Err(rejected(&reply));
        }
        if !constant_time_eq(
            proofs.server.as_bytes(),
            msg_str(&reply, "proof").as_bytes(),
        ) {
            return Err(PeerError::Pairing(
                "pairing rejected: the other device does not know the code".to_string(),
            ));
        }
        Ok(reply)
    }
}
