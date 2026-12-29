//! Answers other devices.

use super::*;

/// Settings for [`PeerServer`]. New devices can pair while `pairing_code` is set.
#[derive(Clone)]
pub struct PeerServerConfig {
    pub root: PathBuf,
    pub state_dir: PathBuf,
    pub host: String,
    pub port: u16,
    pub name: String,
    pub pairing_code: Option<String>,
    pub tls: Option<PeerTlsConfig>,
    pub progress: Option<ProgressCallback>,
}

impl PeerServerConfig {
    pub fn new(root: impl Into<PathBuf>, state_dir: impl Into<PathBuf>) -> Self {
        PeerServerConfig {
            root: root.into(),
            state_dir: state_dir.into(),
            host: "0.0.0.0".to_string(),
            port: DEFAULT_PEER_PORT,
            name: default_device_name(),
            pairing_code: None,
            tls: None,
            progress: None,
        }
    }
}

impl fmt::Debug for PeerServerConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PeerServerConfig")
            .field("root", &self.root)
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
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

pub(super) struct ServerState {
    root: PathBuf,
    state_dir: PathBuf,
    registry: Mutex<DeviceRegistry>,
    name: String,
    pairing_code: Arc<Mutex<PairingOffer>>,
    /// Of this server's certificate; `None` without encryption.
    fingerprint: Option<String>,
    progress: Option<ProgressCallback>,
    /// Serialized writes: one sync session at a time.
    sync_lock: Mutex<()>,
}

/// Serves one folder to paired peers over TCP until stopped or dropped.
#[derive(Debug)]
pub struct PeerServer {
    port: u16,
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
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let pairing_code = Arc::new(Mutex::new(PairingOffer::new(config.pairing_code.clone())));
        let fingerprint = match config.tls.as_ref().and_then(|tls| tls.cert_file.as_ref()) {
            Some(cert_file) => Some(tls::certificate_fingerprint(cert_file)?),
            None => None,
        };
        let state = Arc::new(ServerState {
            root: config.root.clone(),
            state_dir: config.state_dir.clone(),
            registry: Mutex::new(DeviceRegistry::new(config.state_dir.clone())),
            name: config.name.clone(),
            pairing_code: Arc::clone(&pairing_code),
            fingerprint,
            progress: config.progress.clone(),
            sync_lock: Mutex::new(()),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let serving = Arc::clone(&state);
        let open = Arc::new(());
        let thread = thread::Builder::new()
            .name("syncflow-peer-server".to_string())
            .spawn(move || {
                while !thread_stop.load(Ordering::SeqCst) {
                    match listener.accept() {
                        Ok((stream, _addr)) => {
                            // Each connection holds a clone; the listener holds one.
                            if Arc::strong_count(&open) > MAX_CONNECTIONS {
                                continue;
                            }
                            let slot = Arc::clone(&open);
                            let state = Arc::clone(&state);
                            let tls = tls.clone();
                            // Accepted sockets inherit non-blocking mode on macOS.
                            let _ = stream.set_nonblocking(false);
                            let _ = thread::Builder::new()
                                .name("syncflow-peer-connection".to_string())
                                .spawn(move || {
                                    handle_connection(&state, stream, tls);
                                    drop(slot);
                                });
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(25));
                        }
                        Err(_) => {
                            if thread_stop.load(Ordering::SeqCst) {
                                return;
                            }
                            thread::sleep(Duration::from_millis(25));
                        }
                    }
                }
            })?;
        Ok(PeerServer {
            port,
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

    /// Allow pairing with this code, or stop allowing it. Only show the code on screen.
    pub fn set_pairing_code(&self, pairing_code: Option<String>) {
        *lock(&self.pairing_code) = PairingOffer::new(pairing_code);
    }

    pub fn pairing_code(&self) -> Option<String> {
        lock(&self.pairing_code).current()
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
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
            "folder_open" => {
                let _guard = lock(&state.sync_lock);
                let served = folder_net::serve_folder(
                    &state.root,
                    &state.state_dir,
                    io,
                    &device.id,
                    &message,
                );
                if let Err(err) = served {
                    let _ = io.send_msg(&json!({"type": "error", "reason": err.to_string()}));
                    return Err(err);
                }
                emit(&state.progress, PeerEvent::new("folder_synced"));
            }
            "sync_request" => {
                let _guard = lock(&state.sync_lock);
                if let Err(err) = serve_sync(state, io, &device, &message) {
                    // The stream can no longer be trusted, so abort.
                    // The checkpoint stays, and verified files are not copied again.
                    let _ = io.send_msg(&json!({
                        "type": "error",
                        "reason": err.to_string(),
                    }));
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
            io.send_msg(&json!({
                "type": "paired",
                "platform": std::env::consts::OS,
                "device_id": device.id,
                "token": token,
                "proof": proofs.server,
            }))?;
            let mut event = PeerEvent::new("paired");
            event.device = Some(device.name.clone());
            emit(&state.progress, event);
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
                folder_net::note_address(&state.state_dir, &device.id, host);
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

pub(super) fn serve_sync(
    state: &ServerState,
    io: &mut FrameIo,
    device: &Device,
    request: &Value,
) -> PeerResult<()> {
    let mode = SyncMode::parse(msg_str(request, "mode"))
        .map_err(|err| PeerError::Protocol(format!("invalid sync_request: {err}")))?;
    let exclusions: Vec<String> = match request.get("exclusions") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str().map(str::to_string).ok_or_else(|| {
                    PeerError::Protocol(
                        "invalid sync_request: exclusions must be strings".to_string(),
                    )
                })
            })
            .collect::<PeerResult<Vec<String>>>()?,
        Some(_) => {
            return Err(PeerError::Protocol(
                "invalid sync_request: exclusions must be an array".to_string(),
            ));
        }
        None => Vec::new(),
    };
    let manifest_value = request
        .get("manifest")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let client_manifest: Manifest = serde_json::from_value(manifest_value)
        .map_err(|err| PeerError::Protocol(format!("invalid sync_request manifest: {err}")))?;
    // Reject cross-algorithm manifests before writing any state.
    validate_peer_manifest(&client_manifest)?;

    let endpoint = LocalEndpoint::new(&state.root)?;
    fs::create_dir_all(&endpoint.root)?;
    let metadata = endpoint.metadata_root()?;
    for subdir in [
        "manifests/checkpoints",
        "history",
        "journal",
        "versions",
        "trash",
        "staging",
    ] {
        fs::create_dir_all(metadata.join(subdir))?;
    }

    let peer_key = PathBuf::from(format!("peer-{}", device.id));
    let checkpoint = filtered_checkpoint(
        sync::load_checkpoint(&metadata, &peer_key, &endpoint.root, mode)?,
        &exclusions,
    );
    let plan = build_plan(
        &apply_exclusions(&client_manifest, &exclusions),
        &apply_exclusions(&endpoint.scan()?, &exclusions),
        mode,
        checkpoint.as_ref(),
    );

    let transaction_id = util::generate_uuid_v4();
    let stamp = format!(
        "{}-{}",
        util::timestamp_slug(),
        transaction_id.chars().take(8).collect::<String>()
    );
    let started_at = util::utc_now_iso();
    let journal_path = metadata.join("journal").join(format!("{stamp}.json"));
    let planned_actions: Vec<Value> = plan
        .actions
        .iter()
        .filter(|action| action.kind != ActionKind::Unchanged)
        .map(sync::action_json)
        .collect();
    let mut journal = json!({
        "transaction_id": transaction_id,
        "status": "in_progress",
        "mode": mode.cli_name(),
        "transport": "peer-tcp",
        "source": format!("peer:{} ({})", device.name, device.id),
        "destination": util::path_string(&endpoint.root),
        "started_at": started_at,
        "planned_actions": planned_actions,
    });
    ensure_free_space(
        &endpoint.root,
        sync::incoming_bytes(&plan, Direction::SourceToDestination),
    )?;
    util::write_json_atomic(&journal_path, &journal)?;

    io.send_msg(&json!({
        "type": "plan",
        "actions": plan.actions.iter().map(sync::action_json).collect::<Vec<Value>>(),
    }))?;

    let moved = apply_peer_renames(io, &endpoint, &plan)?;
    let mut results: Vec<ActionResult> = Vec::new();
    for action in &plan.actions {
        let result = match moved.get(&action.path) {
            Some(detail) => {
                ActionResult::new(action.clone(), ActionStatus::Applied, detail.clone())
            }
            None => execute_action(state, io, &endpoint, action, &metadata, &stamp)?,
        };
        let mut event = PeerEvent::new("action");
        event.path = Some(action.path.clone());
        event.status = Some(result.status.as_str().to_string());
        emit(&state.progress, event);
        io.send_msg(&json!({
            "type": "action_result",
            "result": sync::result_json(&result),
        }))?;
        results.push(result);
    }

    let mut counts: BTreeMap<&str, u64> = BTreeMap::from([
        ("applied", 0),
        ("unchanged", 0),
        ("conflict", 0),
        ("failed", 0),
        ("cancelled", 0),
    ]);
    for result in &results {
        *counts.entry(result.status.as_str()).or_insert(0) += 1;
    }
    let success = counts["failed"] == 0 && counts["conflict"] == 0;
    let finished_at = util::utc_now_iso();

    // The checkpoint advances only on a fully successful, verified run.
    let mut checkpoint_updated = false;
    if success {
        let checkpoint_path = sync::checkpoint_path(&metadata, &peer_key, &endpoint.root, mode);
        let record = json!({
            "schema_version": sync::CHECKPOINT_SCHEMA_VERSION,
            "mode": mode.cli_name(),
            "source": format!("peer:{}", device.id),
            "destination": util::path_string(&endpoint.root),
            "transaction_id": transaction_id,
            "updated_at": finished_at,
            "hash_algorithm": HASH_ALGORITHM,
            "entries": sync::checkpoint_entries(&plan),
        });
        util::write_json_atomic(&checkpoint_path, &record)?;
        checkpoint_updated = true;
    }

    let history_path = metadata.join("history").join(format!("{stamp}.json"));
    let history_actions: Vec<Value> = results
        .iter()
        .filter(|result| result.action.kind != ActionKind::Unchanged)
        .map(sync::result_json)
        .collect();
    let history_record = json!({
        "transaction_id": transaction_id,
        "mode": mode.cli_name(),
        "transport": "peer-tcp",
        "source": format!("peer:{} ({})", device.name, device.id),
        "destination": util::path_string(&endpoint.root),
        "started_at": started_at,
        "finished_at": finished_at,
        "success": success,
        "counts": counts,
        "checkpoint_updated": checkpoint_updated,
        "actions": history_actions,
    });
    util::write_json_atomic(&history_path, &history_record)?;

    journal["status"] = json!(if success {
        "completed"
    } else {
        "completed_with_issues"
    });
    journal["finished_at"] = json!(finished_at);
    journal["counts"] = json!(counts);
    journal["checkpoint_updated"] = json!(checkpoint_updated);
    journal["history_record"] = json!(util::path_string(&history_path));
    util::write_json_atomic(&journal_path, &journal)?;

    io.send_msg(&json!({
        "type": "sync_complete",
        "success": success,
        "counts": counts,
        "results": results.iter().map(sync::result_json).collect::<Vec<Value>>(),
        "transaction_id": transaction_id,
    }))?;
    Ok(())
}

/// Apply renames as moves. Unsafe ones are left to the normal copy and trash path.
pub(super) fn apply_peer_renames(
    io: &mut FrameIo,
    endpoint: &LocalEndpoint,
    plan: &SyncPlan,
) -> PeerResult<BTreeMap<String, String>> {
    let mut moved = BTreeMap::new();
    for (old, new) in detect_renames(plan) {
        let Some(removed) = plan.actions.iter().find(|action| action.path == old) else {
            continue;
        };
        let ok = match removed.direction {
            Some(Direction::DeleteDestination) => removed
                .dest_entry
                .as_ref()
                .is_some_and(|entry| sync::move_verified(endpoint, &old, &new, &entry.hash)),
            Some(Direction::DeleteSource) => match &removed.source_entry {
                // The entry for a client-side deletion is the client's copy.
                Some(entry) => request_move(io, &old, &new, &entry.hash)?,
                None => match &removed.dest_entry {
                    Some(entry) => request_move(io, &old, &new, &entry.hash)?,
                    None => false,
                },
            },
            _ => false,
        };
        if ok {
            let detail = format!("moved {old} -> {new} without copying");
            moved.insert(old, detail.clone());
            moved.insert(new, detail);
        }
    }
    Ok(moved)
}

pub(super) fn request_move(io: &mut FrameIo, from: &str, to: &str, hash: &str) -> PeerResult<bool> {
    io.send_msg(&json!({"type": "move_file", "path": from, "to": to, "hash": hash}))?;
    let reply = io.recv_msg()?;
    Ok(msg_type(&reply) == "file_result" && reply.get("ok").and_then(Value::as_bool) == Some(true))
}

/// Carry out one action. File errors become a `failed` result; protocol errors abort.
pub(super) fn execute_action(
    state: &ServerState,
    io: &mut FrameIo,
    endpoint: &LocalEndpoint,
    action: &PlanAction,
    metadata: &Path,
    stamp: &str,
) -> PeerResult<ActionResult> {
    match execute_action_inner(state, io, endpoint, action, metadata, stamp) {
        Ok(result) => Ok(result),
        Err(err @ PeerError::Protocol(_)) => Err(err),
        Err(err) => Ok(ActionResult::new(
            action.clone(),
            ActionStatus::Failed,
            err.to_string(),
        )),
    }
}

pub(super) fn execute_action_inner(
    state: &ServerState,
    io: &mut FrameIo,
    endpoint: &LocalEndpoint,
    action: &PlanAction,
    metadata: &Path,
    stamp: &str,
) -> PeerResult<ActionResult> {
    match action.kind {
        ActionKind::Unchanged => Ok(ActionResult::new(
            action.clone(),
            ActionStatus::Unchanged,
            action.reason.clone(),
        )),
        ActionKind::Conflict => execute_conflict(state, io, endpoint, action, metadata, stamp),
        ActionKind::Delete => match action.direction {
            Some(Direction::DeleteDestination) => {
                let target = resolve_peer_path(&endpoint.root, &action.path)?;
                if !target.is_file() {
                    return Ok(ActionResult::new(
                        action.clone(),
                        ActionStatus::Applied,
                        "already absent on server".to_string(),
                    ));
                }
                let preserved =
                    preserve_file(&target, &metadata.join("trash").join(stamp), &action.path)?;
                let mut result = ActionResult::new(
                    action.clone(),
                    ActionStatus::Applied,
                    "moved to server trash".to_string(),
                );
                result.preserved_path = Some(util::path_string(&preserved));
                Ok(result)
            }
            Some(Direction::DeleteSource) => {
                io.send_msg(&json!({
                    "type": "delete_file",
                    "path": action.path,
                }))?;
                let reply = io.recv_msg()?;
                let ok = msg_type(&reply) == "file_result"
                    && reply.get("ok").and_then(Value::as_bool) == Some(true);
                Ok(ActionResult::new(
                    action.clone(),
                    if ok {
                        ActionStatus::Applied
                    } else {
                        ActionStatus::Failed
                    },
                    if ok {
                        "moved to client trash".to_string()
                    } else {
                        msg_str(&reply, "detail").to_string()
                    },
                ))
            }
            _ => Ok(ActionResult::new(
                action.clone(),
                ActionStatus::Failed,
                "delete action without a direction".to_string(),
            )),
        },
        ActionKind::Add | ActionKind::Update => match action.direction {
            Some(Direction::SourceToDestination) => {
                receive_file(state, io, endpoint, action, metadata, stamp, None)
            }
            Some(Direction::DestinationToSource) => send_file(state, io, endpoint, action),
            _ => Ok(ActionResult::new(
                action.clone(),
                ActionStatus::Failed,
                "transfer action without a direction".to_string(),
            )),
        },
    }
}

/// Receive a file, verify it and move it into place, at `target_rel` if given.
pub(super) fn receive_file(
    state: &ServerState,
    io: &mut FrameIo,
    endpoint: &LocalEndpoint,
    action: &PlanAction,
    metadata: &Path,
    stamp: &str,
    target_rel: Option<&str>,
) -> PeerResult<ActionResult> {
    let entry = action.source_entry.as_ref().ok_or_else(|| {
        PeerError::InvalidInput(format!(
            "plan action for {} has no source entry",
            action.path
        ))
    })?;
    let target_rel = target_rel.unwrap_or(&action.path);
    validate_relative_path(target_rel)?;
    let (part_path, sidecar_path) = staging_paths(&metadata.join("staging"), target_rel);
    if let Some(parent) = part_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let offset = resume_offset(
        &part_path,
        &sidecar_path,
        target_rel,
        entry.size,
        &entry.hash,
    );
    write_sidecar(&sidecar_path, target_rel, entry.size, &entry.hash, offset)?;
    io.send_msg(&json!({
        "type": "request_file",
        "path": action.path,
        "offset": offset,
        "size": entry.size,
        "hash": entry.hash,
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
            let message = io.recv_msg()?;
            match msg_type(&message) {
                "chunk" => {
                    let length = msg_u64(&message, "length")
                        .ok_or_else(|| PeerError::Protocol("chunk without a length".to_string()))?;
                    // Always consume the payload before validating, so a
                    // merely-wrong chunk does not desync the stream.
                    let data = io.recv_chunk_data(length)?;
                    if msg_str(&message, "path") != action.path
                        || msg_u64(&message, "offset") != Some(received)
                    {
                        return Err(PeerError::Protocol(format!(
                            "unexpected chunk for {:?} at offset {:?} while \
                             receiving {:?} at {received}",
                            msg_str(&message, "path"),
                            msg_u64(&message, "offset"),
                            action.path
                        )));
                    }
                    if received + data.len() as u64 > entry.size {
                        return Err(PeerError::Protocol(format!(
                            "peer sent more bytes than the manifest size                              for {} ({} > {})",
                            action.path,
                            received + data.len() as u64,
                            entry.size
                        )));
                    }
                    part.write_all(&data)?;
                    received += data.len() as u64;
                    let mut event = PeerEvent::new("receiving");
                    event.path = Some(action.path.clone());
                    event.received = Some(received);
                    event.size = Some(entry.size);
                    emit(&state.progress, event);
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

    if received != entry.size || hash_file(&part_path)? != entry.hash {
        let _ = fs::remove_file(&part_path);
        let _ = fs::remove_file(&sidecar_path);
        return Err(PeerError::Integrity(format!(
            "hash verification failed for {} over peer transfer; partial \
             discarded, destination untouched",
            action.path
        )));
    }
    let target_path = resolve_peer_path(&endpoint.root, target_rel)?;
    let mut preserved: Option<PathBuf> = None;
    if target_path.is_file() && target_rel == action.path {
        preserved = Some(preserve_file(
            &target_path,
            &metadata.join("versions").join(stamp),
            &action.path,
        )?);
    }
    move_into_place(&part_path, &target_path)?;
    let _ = fs::remove_file(&sidecar_path);
    util::set_mtime_best_effort(&target_path, entry.mtime);

    let mut detail = "transferred over peer connection and hash-verified".to_string();
    if offset > 0 {
        detail.push_str(&format!("; resumed from byte {offset}"));
    }
    let mut result = ActionResult::new(action.clone(), ActionStatus::Applied, detail);
    result.resumed_from_bytes = offset;
    result.preserved_path = preserved.map(|path| util::path_string(&path));
    Ok(result)
}

pub(super) fn send_file(
    state: &ServerState,
    io: &mut FrameIo,
    endpoint: &LocalEndpoint,
    action: &PlanAction,
) -> PeerResult<ActionResult> {
    let entry = action.dest_entry.as_ref().ok_or_else(|| {
        PeerError::InvalidInput(format!(
            "plan action for {} has no destination entry",
            action.path
        ))
    })?;
    io.send_msg(&json!({
        "type": "send_file",
        "path": action.path,
        "size": entry.size,
        "hash": entry.hash,
        "mtime": entry.mtime,
    }))?;
    let ready = io.recv_msg()?;
    if msg_type(&ready) != "ready" {
        return Err(PeerError::Protocol(format!(
            "expected ready, got {}",
            msg_type(&ready)
        )));
    }
    let offset = msg_u64(&ready, "offset").unwrap_or(0);
    if offset > entry.size {
        return Err(PeerError::Protocol(format!(
            "peer asked to resume {} at byte {offset} beyond its size {}",
            action.path, entry.size
        )));
    }
    let source_path = resolve_peer_path(&endpoint.root, &action.path)?;
    let mut sent = offset;
    {
        let mut source = File::open(&source_path)?;
        source.seek(SeekFrom::Start(offset))?;
        let mut buffer = vec![0u8; NETWORK_CHUNK_SIZE];
        while sent < entry.size {
            let remaining = (entry.size - sent).min(NETWORK_CHUNK_SIZE as u64) as usize;
            let read = source.read(&mut buffer[..remaining])?;
            if read == 0 {
                break; // Source shrank mid-send; peer hash check will fail.
            }
            io.send_chunk(&action.path, sent, &buffer[..read])?;
            sent += read as u64;
            let mut event = PeerEvent::new("sending");
            event.path = Some(action.path.clone());
            event.sent = Some(sent);
            event.size = Some(entry.size);
            emit(&state.progress, event);
        }
    }
    io.send_msg(&json!({
        "type": "file_end",
        "path": action.path,
    }))?;
    let reply = io.recv_msg()?;
    let ok =
        msg_type(&reply) == "file_result" && reply.get("ok").and_then(Value::as_bool) == Some(true);
    let mut result = ActionResult::new(
        action.clone(),
        if ok {
            ActionStatus::Applied
        } else {
            ActionStatus::Failed
        },
        if ok {
            "sent to peer and hash-verified there".to_string()
        } else {
            let detail = msg_str(&reply, "detail");
            if detail.is_empty() {
                "peer rejected file".to_string()
            } else {
                detail.to_string()
            }
        },
    );
    result.resumed_from_bytes = offset;
    Ok(result)
}

pub(super) fn execute_conflict(
    state: &ServerState,
    io: &mut FrameIo,
    endpoint: &LocalEndpoint,
    action: &PlanAction,
    metadata: &Path,
    stamp: &str,
) -> PeerResult<ActionResult> {
    if action.source_entry.is_some() && action.dest_entry.is_some() {
        // Keep the server version in place; save the peer version next
        // to it under a clearly marked conflict name.
        let conflict_rel = sync::conflict_relative_path(&action.path, stamp);
        let received = receive_file(
            state,
            io,
            endpoint,
            action,
            metadata,
            stamp,
            Some(&conflict_rel),
        )?;
        let mut result = ActionResult::new(
            action.clone(),
            ActionStatus::Conflict,
            format!(
                "{}; server version kept, peer version saved as \
                 {conflict_rel} — resolve manually",
                action.reason
            ),
        );
        result.resumed_from_bytes = received.resumed_from_bytes;
        result.conflict_copy = Some(util::path_string(&resolve_peer_path(
            &endpoint.root,
            &conflict_rel,
        )?));
        return Ok(result);
    }
    // Delete-vs-modify: the surviving file is the only copy. Keep it.
    let survivor = if action.source_entry.is_some() {
        "peer"
    } else {
        "server"
    };
    Ok(ActionResult::new(
        action.clone(),
        ActionStatus::Conflict,
        format!(
            "{}; {survivor} version kept untouched — resolve manually",
            action.reason
        ),
    ))
}
