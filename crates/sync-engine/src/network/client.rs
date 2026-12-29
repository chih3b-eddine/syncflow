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
    pub tls: Option<PeerTlsConfig>,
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

/// Result of pairing. Store `token`: the server cannot show it again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingResult {
    pub device_id: String,
    pub token: String,
    pub server_name: Option<String>,
    /// The certificate proven by the code; `None` without encryption.
    pub server_fingerprint: Option<String>,
}

/// The outcome for one file in a [`PeerSyncReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerActionResult {
    pub kind: ActionKind,
    pub path: String,
    pub direction: Option<Direction>,
    pub reason: String,
    pub status: ActionStatus,
    pub detail: String,
    pub resumed_from_bytes: u64,
    pub preserved_path: Option<String>,
    pub conflict_copy: Option<String>,
}

impl PeerActionResult {
    fn from_wire(value: &Value) -> PeerResult<Self> {
        let kind = match msg_str(value, "kind") {
            "add" => ActionKind::Add,
            "update" => ActionKind::Update,
            "delete" => ActionKind::Delete,
            "unchanged" => ActionKind::Unchanged,
            "conflict" => ActionKind::Conflict,
            other => {
                return Err(PeerError::Protocol(format!(
                    "unknown action kind in sync report: {other:?}"
                )));
            }
        };
        let direction = match value.get("direction").and_then(Value::as_str) {
            None => None,
            Some("source_to_destination") => Some(Direction::SourceToDestination),
            Some("destination_to_source") => Some(Direction::DestinationToSource),
            Some("destination") => Some(Direction::DeleteDestination),
            Some("source") => Some(Direction::DeleteSource),
            Some(other) => {
                return Err(PeerError::Protocol(format!(
                    "unknown action direction in sync report: {other:?}"
                )));
            }
        };
        let status = match msg_str(value, "status") {
            "applied" => ActionStatus::Applied,
            "unchanged" => ActionStatus::Unchanged,
            "conflict" => ActionStatus::Conflict,
            "failed" => ActionStatus::Failed,
            // Peer sync cannot be cancelled, so treat this as a failure.
            "cancelled" => ActionStatus::Failed,
            other => {
                return Err(PeerError::Protocol(format!(
                    "unknown action status in sync report: {other:?}"
                )));
            }
        };
        Ok(PeerActionResult {
            kind,
            path: msg_str(value, "path").to_string(),
            direction,
            reason: msg_str(value, "reason").to_string(),
            status,
            detail: msg_str(value, "detail").to_string(),
            resumed_from_bytes: msg_u64(value, "resumed_from_bytes").unwrap_or(0),
            preserved_path: value
                .get("preserved_path")
                .and_then(Value::as_str)
                .map(str::to_string),
            conflict_copy: value
                .get("conflict_copy")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
    }
}

/// Result of a peer sync. `success` means nothing failed or conflicted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerSyncReport {
    pub success: bool,
    /// Counts by status name; `applied`/`unchanged`/`conflict`/
    /// `failed`/`cancelled` are always present.
    pub counts: BTreeMap<String, u64>,
    pub results: Vec<PeerActionResult>,
    pub transaction_id: Option<String>,
    pub server_name: Option<String>,
}

/// Connects to a [`PeerServer`] to pair and sync a local folder.
#[derive(Debug)]
pub struct PeerClient {
    config: PeerClientConfig,
    server_name: Mutex<Option<String>>,
    server_node_id: Mutex<Option<String>>,
    server_fingerprint: tls::SeenCertificate,
    pairing_available: Mutex<bool>,
}

impl PeerClient {
    pub fn new(config: PeerClientConfig) -> Self {
        PeerClient {
            config,
            server_name: Mutex::new(None),
            server_node_id: Mutex::new(None),
            server_fingerprint: Default::default(),
            pairing_available: Mutex::new(false),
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

    /// Whether the most recent handshake said pairing was offered.
    pub fn pairing_available(&self) -> bool {
        *lock(&self.pairing_available)
    }

    pub(crate) fn open(&self) -> PeerResult<FrameIo> {
        let mut last_error: Option<std::io::Error> = None;
        let mut stream: Option<TcpStream> = None;
        for address in (self.config.host.as_str(), self.config.port).to_socket_addrs()? {
            match TcpStream::connect_timeout(&address, self.config.timeout) {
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
        *lock(&self.pairing_available) = ack
            .get("pairing_available")
            .and_then(Value::as_bool)
            .unwrap_or(false);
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

    /// Pair using the short code shown by the server.
    pub fn pair(&self, code: &str) -> PeerResult<PairingResult> {
        let mut io = self.open()?;
        let reply = self.prove_code(
            &mut io,
            code,
            json!({
                "type": "pair",
                "device_name": self.config.device_name,
                "platform": self.config.platform,
            }),
        )?;
        Ok(PairingResult {
            server_fingerprint: self.server_fingerprint(),
            device_id: msg_str(&reply, "device_id").to_string(),
            token: msg_str(&reply, "token").to_string(),
            server_name: self.server_name(),
        })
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

    /// Sync `source_dir` with the peer, and record it in the local history if possible.
    pub fn sync(
        &self,
        source_dir: &Path,
        mode: SyncMode,
        device_id: &str,
        token: &str,
        exclusions: &[String],
        progress: Option<ProgressCallback>,
    ) -> PeerResult<PeerSyncReport> {
        let endpoint = LocalEndpoint::new(source_dir)?;
        let manifest = apply_exclusions(&endpoint.scan()?, exclusions);
        let metadata = endpoint.metadata_root()?;
        let mut io = self.open()?;
        io.send_msg(&json!({
            "type": "auth",
            "device_id": device_id,
            "token": token,
        }))?;
        let reply = io.recv_msg()?;
        if msg_type(&reply) != "auth_ok" {
            let reason = msg_str(&reply, "reason");
            return Err(PeerError::Authentication(format!(
                "authentication rejected: {}",
                if reason.is_empty() {
                    reply.to_string()
                } else {
                    reason.to_string()
                }
            )));
        }
        io.send_msg(&json!({
            "type": "sync_request",
            "mode": mode.cli_name(),
            "exclusions": exclusions,
            "manifest": serde_json::to_value(&manifest)?,
        }))?;

        let report = loop {
            let message = io.recv_msg()?;
            match msg_type(&message) {
                "plan" => emit(&progress, PeerEvent::new("plan")),
                "request_file" => {
                    self.upload(&mut io, &endpoint, &message, &progress)?;
                }
                "send_file" => {
                    self.download(&mut io, &endpoint, &metadata, &message, &progress)?;
                }
                "move_file" => {
                    let from = msg_str(&message, "path");
                    let to = msg_str(&message, "to");
                    let ok = validate_relative_path(from).is_ok()
                        && validate_relative_path(to).is_ok()
                        && sync::move_verified(&endpoint, from, to, msg_str(&message, "hash"));
                    io.send_msg(&json!({"type": "file_result", "path": from, "ok": ok}))?;
                }
                "delete_file" => {
                    self.delete_local(&mut io, &endpoint, &metadata, &message)?;
                }
                "action_result" => {
                    let mut event = PeerEvent::new("action");
                    if let Some(result) = message.get("result") {
                        event.path = Some(msg_str(result, "path").to_string());
                        event.status = Some(msg_str(result, "status").to_string());
                    }
                    emit(&progress, event);
                }
                "sync_complete" => break self.parse_report(&message)?,
                "rejected" | "error" => {
                    let reason = msg_str(&message, "reason");
                    return Err(PeerError::Protocol(format!(
                        "peer error: {}",
                        if reason.is_empty() {
                            message.to_string()
                        } else {
                            reason.to_string()
                        }
                    )));
                }
                other => {
                    return Err(PeerError::Protocol(format!("unexpected message {other:?}")));
                }
            }
        };
        let _ = io.send_msg(&json!({ "type": "bye" }));
        self.record_history(&endpoint, &metadata, mode, &report);
        Ok(report)
    }

    fn parse_report(&self, message: &Value) -> PeerResult<PeerSyncReport> {
        let mut counts: BTreeMap<String, u64> = BTreeMap::from([
            ("applied".to_string(), 0),
            ("unchanged".to_string(), 0),
            ("conflict".to_string(), 0),
            ("failed".to_string(), 0),
            ("cancelled".to_string(), 0),
        ]);
        if let Some(object) = message.get("counts").and_then(Value::as_object) {
            for (key, value) in object {
                if let Some(count) = value.as_u64() {
                    counts.insert(key.clone(), count);
                }
            }
        }
        let mut results = Vec::new();
        if let Some(items) = message.get("results").and_then(Value::as_array) {
            for item in items {
                results.push(PeerActionResult::from_wire(item)?);
            }
        }
        Ok(PeerSyncReport {
            success: message
                .get("success")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            counts,
            results,
            transaction_id: message
                .get("transaction_id")
                .and_then(Value::as_str)
                .map(str::to_string),
            server_name: self.server_name(),
        })
    }

    fn upload(
        &self,
        io: &mut FrameIo,
        endpoint: &LocalEndpoint,
        message: &Value,
        progress: &Option<ProgressCallback>,
    ) -> PeerResult<()> {
        let path = msg_str(message, "path").to_string();
        let offset = msg_u64(message, "offset").unwrap_or(0);
        let size = msg_u64(message, "size")
            .ok_or_else(|| PeerError::Protocol("request_file without a size".to_string()))?;
        if offset > size {
            return Err(PeerError::Protocol(format!(
                "peer asked to resume {path} at byte {offset} beyond its size {size}"
            )));
        }
        let source_path = resolve_peer_path(&endpoint.root, &path)?;
        let mut sent = offset;
        {
            let mut source = File::open(&source_path)?;
            source.seek(SeekFrom::Start(offset))?;
            let mut buffer = vec![0u8; NETWORK_CHUNK_SIZE];
            while sent < size {
                let remaining = (size - sent).min(NETWORK_CHUNK_SIZE as u64) as usize;
                let read = source.read(&mut buffer[..remaining])?;
                if read == 0 {
                    break; // File shrank; server hash check will fail.
                }
                io.send_chunk(&path, sent, &buffer[..read])?;
                sent += read as u64;
                let mut event = PeerEvent::new("sending");
                event.path = Some(path.clone());
                event.sent = Some(sent);
                event.size = Some(size);
                emit(progress, event);
            }
        }
        io.send_msg(&json!({
            "type": "file_end",
            "path": path,
        }))
    }

    fn download(
        &self,
        io: &mut FrameIo,
        endpoint: &LocalEndpoint,
        metadata: &Path,
        message: &Value,
        progress: &Option<ProgressCallback>,
    ) -> PeerResult<()> {
        let path = msg_str(message, "path").to_string();
        // Checked here so that a full disk ends the sync with its own message;
        // the sender cannot recover from a refusal at this point anyway.
        ensure_free_space(&endpoint.root, msg_u64(message, "size").unwrap_or(0))?;
        match self.download_inner(io, endpoint, metadata, message, progress) {
            Ok(()) => io.send_msg(&json!({
                "type": "file_result",
                "path": path,
                "ok": true,
            })),
            // A protocol failure means the stream is desynchronized;
            // abort the sync instead of pretending to continue.
            Err(err @ PeerError::Protocol(_)) => Err(err),
            Err(err) => io.send_msg(&json!({
                "type": "file_result",
                "path": path,
                "ok": false,
                "detail": err.to_string(),
            })),
        }
    }

    fn download_inner(
        &self,
        io: &mut FrameIo,
        endpoint: &LocalEndpoint,
        metadata: &Path,
        message: &Value,
        progress: &Option<ProgressCallback>,
    ) -> PeerResult<()> {
        let path = msg_str(message, "path").to_string();
        validate_relative_path(&path)?;
        let size = msg_u64(message, "size")
            .ok_or_else(|| PeerError::Protocol("send_file without a size".to_string()))?;
        let expected_hash = msg_str(message, "hash").to_string();
        let mtime = message.get("mtime").and_then(Value::as_f64).unwrap_or(0.0);
        for subdir in ["staging", "versions", "trash", "history"] {
            fs::create_dir_all(metadata.join(subdir))?;
        }
        let (part_path, sidecar_path) = staging_paths(&metadata.join("staging"), &path);
        if let Some(parent) = part_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let offset = resume_offset(&part_path, &sidecar_path, &path, size, &expected_hash);
        write_sidecar(&sidecar_path, &path, size, &expected_hash, offset)?;
        io.send_msg(&json!({
            "type": "ready",
            "path": path,
            "offset": offset,
        }))?;

        let mut received = offset;
        {
            let mut part = OpenOptions::new()
                .write(true)
                .create(true)
                .append(offset > 0)
                .truncate(offset == 0)
                .open(&part_path)?;
            loop {
                let chunk_msg = io.recv_msg()?;
                match msg_type(&chunk_msg) {
                    "chunk" => {
                        let length = msg_u64(&chunk_msg, "length").ok_or_else(|| {
                            PeerError::Protocol("chunk without a length".to_string())
                        })?;
                        let data = io.recv_chunk_data(length)?;
                        if msg_str(&chunk_msg, "path") != path
                            || msg_u64(&chunk_msg, "offset") != Some(received)
                        {
                            return Err(PeerError::Protocol(format!(
                                "unexpected chunk for {:?} at offset {:?} \
                                 while receiving {path:?} at {received}",
                                msg_str(&chunk_msg, "path"),
                                msg_u64(&chunk_msg, "offset")
                            )));
                        }
                        if received + data.len() as u64 > size {
                            return Err(PeerError::Protocol(format!(
                                "peer sent more bytes than announced for                                  {path} ({} > {size})",
                                received + data.len() as u64
                            )));
                        }
                        part.write_all(&data)?;
                        received += data.len() as u64;
                        let mut event = PeerEvent::new("receiving");
                        event.path = Some(path.clone());
                        event.received = Some(received);
                        event.size = Some(size);
                        emit(progress, event);
                    }
                    "file_end" => break,
                    other => {
                        return Err(PeerError::Protocol(format!(
                            "unexpected {other} mid-transfer"
                        )));
                    }
                }
            }
            part.flush()?;
            part.sync_all()?;
        }
        if received != size || hash_file(&part_path)? != expected_hash {
            let _ = fs::remove_file(&part_path);
            let _ = fs::remove_file(&sidecar_path);
            return Err(PeerError::Integrity(format!(
                "hash verification failed for {path} from peer"
            )));
        }
        let target = resolve_peer_path(&endpoint.root, &path)?;
        if target.is_file() {
            let stamp = format!("{}-{}", util::timestamp_slug(), util::unique_suffix());
            preserve_file(&target, &metadata.join("versions").join(stamp), &path)?;
        }
        move_into_place(&part_path, &target)?;
        let _ = fs::remove_file(&sidecar_path);
        if mtime != 0.0 {
            util::set_mtime_best_effort(&target, mtime);
        }
        Ok(())
    }

    fn delete_local(
        &self,
        io: &mut FrameIo,
        endpoint: &LocalEndpoint,
        metadata: &Path,
        message: &Value,
    ) -> PeerResult<()> {
        let path = msg_str(message, "path").to_string();
        let outcome = (|| -> PeerResult<()> {
            let target = resolve_peer_path(&endpoint.root, &path)?;
            if target.is_file() {
                let stamp = format!("{}-{}", util::timestamp_slug(), util::unique_suffix());
                preserve_file(&target, &metadata.join("trash").join(stamp), &path)?;
            }
            Ok(())
        })();
        match outcome {
            Ok(()) => io.send_msg(&json!({
                "type": "file_result",
                "path": path,
                "ok": true,
            })),
            Err(err) => io.send_msg(&json!({
                "type": "file_result",
                "path": path,
                "ok": false,
                "detail": err.to_string(),
            })),
        }
    }

    fn record_history(
        &self,
        endpoint: &LocalEndpoint,
        metadata: &Path,
        mode: SyncMode,
        report: &PeerSyncReport,
    ) {
        // Best effort: the server keeps its own record.
        let history_dir = metadata.join("history");
        if fs::create_dir_all(&history_dir).is_err() {
            return;
        }
        let stamp = format!("{}-{}", util::timestamp_slug(), util::unique_suffix());
        let actions: Vec<Value> = report
            .results
            .iter()
            .filter(|result| result.kind != ActionKind::Unchanged)
            .map(|result| {
                json!({
                    "kind": result.kind.as_str(),
                    "path": result.path,
                    "direction": result.direction.map(|direction| direction.as_str()),
                    "reason": result.reason,
                    "status": result.status.as_str(),
                    "detail": result.detail,
                    "resumed_from_bytes": result.resumed_from_bytes,
                    "preserved_path": result.preserved_path,
                    "conflict_copy": result.conflict_copy,
                })
            })
            .collect();
        let record = json!({
            "transaction_id": report.transaction_id,
            "mode": mode.cli_name(),
            "transport": "peer-tcp",
            "source": util::path_string(&endpoint.root),
            "destination": format!(
                "peer:{} ({}:{})",
                self.server_name().unwrap_or_default(),
                self.config.host,
                self.config.port
            ),
            "started_at": util::utc_now_iso(),
            "finished_at": util::utc_now_iso(),
            "success": report.success,
            "counts": report.counts,
            "checkpoint_updated": report.success,
            "actions": actions,
        });
        let _ = util::write_json_atomic(&history_dir.join(format!("{stamp}.json")), &record);
    }
}
