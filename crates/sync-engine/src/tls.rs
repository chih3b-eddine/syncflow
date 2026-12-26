//! TLS for peer sync (rustls, ring provider). Certificates are PEM files
//! supplied by the user. The client verifies the server against `ca_file`:
//! a certificate identical to one in the file is accepted as pinned (which
//! covers self-signed certificates), otherwise normal chain and name
//! validation applies. There is no plaintext fallback.
//!
//! The apps need no certificate files: each device makes its own
//! ([`device_identity`]) and partners pin its fingerprint at pairing.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::{Arc, Mutex};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::{ring, verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, RootCertStore, ServerConfig,
    ServerConnection, SignatureScheme, StreamOwned,
};

use crate::hash::hash_bytes;
use crate::network::{PeerError, PeerResult, PeerTlsConfig};
use crate::util::write_bytes_atomic;

/// A plain or encrypted connection.
pub(crate) trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

fn tls_error(err: impl std::fmt::Display) -> PeerError {
    PeerError::Tls(err.to_string())
}

#[allow(deprecated)] // ring avoids the aws-lc C/CMake toolchain
fn provider() -> Arc<CryptoProvider> {
    Arc::new(ring::default_provider())
}

/// This device's own certificate and key, created on first use.
pub fn device_identity(state_dir: &Path) -> PeerResult<PeerTlsConfig> {
    let directory = state_dir.join("tls");
    let (cert_file, key_file) = (directory.join("cert.pem"), directory.join("key.pem"));
    if !cert_file.is_file() || !key_file.is_file() {
        let identity = rcgen::generate_simple_self_signed(vec!["syncflow.local".to_string()])
            .map_err(tls_error)?;
        fs::create_dir_all(&directory)?;
        write_bytes_atomic(&key_file, identity.key_pair.serialize_pem().as_bytes())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&key_file, fs::Permissions::from_mode(0o600))?;
        }
        write_bytes_atomic(&cert_file, identity.cert.pem().as_bytes())?;
    }
    Ok(PeerTlsConfig {
        cert_file: Some(cert_file),
        key_file: Some(key_file),
        ..PeerTlsConfig::default()
    })
}

/// The fingerprint partners pin, as carried in the pairing QR code.
pub fn device_fingerprint(state_dir: &Path) -> PeerResult<String> {
    let identity = device_identity(state_dir)?;
    let cert_file = identity.cert_file.unwrap_or_default();
    Ok(hash_bytes(certificates(&cert_file)?[0].as_ref()))
}

fn certificates(path: &Path) -> PeerResult<Vec<CertificateDer<'static>>> {
    let certs: Vec<_> = CertificateDer::pem_file_iter(path)
        .map_err(tls_error)?
        .collect::<Result<_, _>>()
        .map_err(tls_error)?;
    if certs.is_empty() {
        return Err(tls_error(format!("no certificate in {}", path.display())));
    }
    Ok(certs)
}

pub(crate) fn server_config(tls: &PeerTlsConfig) -> PeerResult<Arc<ServerConfig>> {
    let (Some(cert), Some(key)) = (&tls.cert_file, &tls.key_file) else {
        return Err(tls_error("a TLS server needs both a certificate and a key"));
    };
    let key = PrivateKeyDer::from_pem_file(key).map_err(tls_error)?;
    let config = ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(tls_error)?
        .with_no_client_auth()
        .with_single_cert(certificates(cert)?, key)
        .map_err(tls_error)?;
    Ok(Arc::new(config))
}

#[derive(Debug)]
struct Verifier {
    pinned: Vec<CertificateDer<'static>>,
    webpki: Option<Arc<WebPkiServerVerifier>>,
    insecure: bool,
    fingerprint: Option<String>,
    seen: SeenCertificate,
    provider: Arc<CryptoProvider>,
}

/// Filled with the server's fingerprint during the handshake.
pub(crate) type SeenCertificate = Arc<Mutex<Option<String>>>;

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let actual = hash_bytes(end_entity.as_ref());
        if let Ok(mut seen) = self.seen.lock() {
            *seen = Some(actual.clone());
        }
        // A pinned fingerprint is the only acceptable answer.
        if let Some(expected) = &self.fingerprint {
            return if *expected == actual {
                Ok(ServerCertVerified::assertion())
            } else {
                Err(rustls::Error::General(
                    "this is not the device that was paired".into(),
                ))
            };
        }
        if self.insecure || self.pinned.iter().any(|cert| cert == end_entity) {
            return Ok(ServerCertVerified::assertion());
        }
        match &self.webpki {
            Some(webpki) => {
                webpki.verify_server_cert(end_entity, intermediates, server_name, ocsp, now)
            }
            None => Err(rustls::Error::General(
                "server certificate is not trusted; pass its certificate as the CA file".into(),
            )),
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub(crate) fn connect(
    tcp: TcpStream,
    host: &str,
    tls: &PeerTlsConfig,
    seen: SeenCertificate,
) -> PeerResult<Box<dyn Stream>> {
    let pinned = match &tls.ca_file {
        Some(path) => certificates(path)?,
        None => Vec::new(),
    };
    let mut roots = RootCertStore::empty();
    for cert in &pinned {
        let _ = roots.add(cert.clone());
    }
    let webpki = if roots.is_empty() {
        None
    } else {
        Some(
            WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider())
                .build()
                .map_err(tls_error)?,
        )
    };
    let verifier = Verifier {
        pinned,
        webpki,
        insecure: tls.insecure,
        fingerprint: tls.fingerprint.clone(),
        seen,
        provider: provider(),
    };
    let config = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(tls_error)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    let name = ServerName::try_from(host.to_string()).map_err(tls_error)?;
    let connection = ClientConnection::new(Arc::new(config), name).map_err(tls_error)?;
    Ok(Box::new(StreamOwned::new(connection, tcp)))
}

pub(crate) fn accept(tcp: TcpStream, config: Arc<ServerConfig>) -> PeerResult<Box<dyn Stream>> {
    let connection = ServerConnection::new(config).map_err(tls_error)?;
    Ok(Box::new(StreamOwned::new(connection, tcp)))
}
