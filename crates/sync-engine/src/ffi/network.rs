//! Pairing codes, answering other devices, and being found by them.

use std::sync::{Arc, Mutex};

use super::PeerSyncError;
use crate::network;
use crate::sync::DeviceChanges;

type PeerFfiResult<T> = Result<T, PeerSyncError>;

/// How to reach and identify to a peer, shared by the client calls.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PeerConnectionConfig {
    pub host: String,
    pub port: u16,
    pub device_name: String,
    pub platform: String,
}

impl PeerConnectionConfig {
    pub(crate) fn client_config(&self) -> network::PeerClientConfig {
        let mut config =
            network::PeerClientConfig::new(self.host.clone(), self.port, self.device_name.clone());
        config.platform = self.platform.clone();
        config
    }
}

/// Generate a short pairing code (e.g. `483-920`) to show out of band
/// while a peer server offers pairing.
#[uniffi::export]
pub fn generate_pairing_code() -> PeerFfiResult<String> {
    Ok(network::generate_pairing_code()?)
}

/// Told when a paired device did something that the app should look at. Called on the
/// server's threads: it must be quick and must not throw.
#[uniffi::export(callback_interface)]
pub trait ServerListener: Send + Sync {
    fn on_news(&self);
}

/// Handle to a running peer server. Created by [`super::start_device_server`];
/// `stop()` is idempotent and dropping the handle also stops it.
#[derive(Debug, uniffi::Object)]
pub struct PeerServerHandle {
    inner: Mutex<Option<network::PeerServer>>,
}

#[uniffi::export]
impl PeerServerHandle {
    /// The bound TCP port (useful when started with port 0).
    pub fn port(&self) -> u16 {
        self.inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_ref()
            .map(|server| server.port())
            .unwrap_or(0)
    }

    /// Whether another device is syncing with this one right now.
    pub fn is_syncing(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_ref()
            .is_some_and(|server| server.is_syncing())
    }

    /// Grows whenever another device paired, changed the rules or finished a sync.
    pub fn news(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_ref()
            .map_or(0, |server| server.news())
    }

    /// Ids of paired devices that connected since the last call: they can be reached again.
    pub fn heard_from(&self) -> Vec<String> {
        self.inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_ref()
            .map_or_else(Vec::new, |server| server.heard_from())
    }

    /// What paired devices said has changed there since the last call. A device that said
    /// so can be reached.
    pub fn told_changes(&self) -> Vec<DeviceChanges> {
        self.inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_ref()
            .map_or_else(Vec::new, |server| server.told_changes())
    }

    /// Have `listener` told whenever `news`, `heard_from` or `told_changes` has something
    /// new, instead of asking again and again.
    pub fn set_listener(&self, listener: Option<Box<dyn ServerListener>>) {
        if let Some(server) = self
            .inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_ref()
        {
            let listener = listener.map(|listener| -> network::Listener {
                let listener: Arc<dyn ServerListener> = Arc::from(listener);
                Arc::new(move || listener.on_news())
            });
            server.set_listener(listener);
        }
    }

    /// Offer or withdraw pairing with a short code shown out of band.
    pub fn set_pairing_code(&self, pairing_code: Option<String>) {
        if let Some(server) = self
            .inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_ref()
        {
            server.set_pairing_code(pairing_code);
        }
    }

    /// Stop accepting connections. In-flight syncs are not interrupted.
    pub fn stop(&self) {
        let server = self
            .inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .take();
        drop(server);
    }
}

impl PeerServerHandle {
    pub(crate) fn wrap(server: network::PeerServer) -> Arc<Self> {
        Arc::new(PeerServerHandle {
            inner: Mutex::new(Some(server)),
        })
    }
}

/// Handle to a running discovery responder. Created by
/// [`start_discovery_responder`]; `stop()` is idempotent.
#[derive(Debug, uniffi::Object)]
pub struct DiscoveryResponderHandle {
    inner: Mutex<Option<network::DiscoveryResponder>>,
}

#[uniffi::export]
impl DiscoveryResponderHandle {
    pub fn stop(&self) {
        let responder = self
            .inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .take();
        drop(responder);
    }
}

/// Start answering UDP discovery probes with this device's name and the
/// TCP port its peer server listens on. Discovery is not authentication.
#[uniffi::export]
pub fn start_discovery_responder(
    name: String,
    tcp_port: u16,
    host: String,
    udp_port: u16,
) -> PeerFfiResult<Arc<DiscoveryResponderHandle>> {
    let responder = network::DiscoveryResponder::start(&name, tcp_port, &host, udp_port)?;
    Ok(Arc::new(DiscoveryResponderHandle {
        inner: Mutex::new(Some(responder)),
    }))
}
