//! TLS between devices. Each has its own certificate; pairing pins the fingerprint.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{ring, verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, ServerConfig, ServerConnection,
    SignatureScheme, StreamOwned,
};

use crate::hash::hash_bytes;
use crate::network::{PeerError, PeerResult};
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

/// This device's own certificate and key, as PEM files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceIdentity {
    pub cert_file: PathBuf,
    pub key_file: PathBuf,
}

impl DeviceIdentity {
    /// What partners pin, as carried in the pairing QR code.
    pub fn fingerprint(&self) -> PeerResult<String> {
        Ok(hash_bytes(certificates(&self.cert_file)?[0].as_ref()))
    }
}

/// This device's identity, created on first use.
pub fn device_identity(state_dir: &Path) -> PeerResult<DeviceIdentity> {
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
    Ok(DeviceIdentity {
        cert_file,
        key_file,
    })
}

/// How a client knows it reached the right device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerCheck {
    /// Accept only this certificate.
    Fingerprint(String),
    /// Accept any certificate, because the pairing code proves it right after.
    PairingCode,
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

pub(crate) fn server_config(identity: &DeviceIdentity) -> PeerResult<Arc<ServerConfig>> {
    let key = PrivateKeyDer::from_pem_file(&identity.key_file).map_err(tls_error)?;
    let config = ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(tls_error)?
        .with_no_client_auth()
        .with_single_cert(certificates(&identity.cert_file)?, key)
        .map_err(tls_error)?;
    Ok(Arc::new(config))
}

#[derive(Debug)]
struct Verifier {
    check: ServerCheck,
    seen: SeenCertificate,
    provider: Arc<CryptoProvider>,
}

/// Filled with the server's fingerprint during the handshake.
pub(crate) type SeenCertificate = Arc<Mutex<Option<String>>>;

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let actual = hash_bytes(end_entity.as_ref());
        if let Ok(mut seen) = self.seen.lock() {
            *seen = Some(actual.clone());
        }
        match &self.check {
            ServerCheck::Fingerprint(expected) if *expected != actual => Err(
                rustls::Error::General("this is not the device that was paired".into()),
            ),
            _ => Ok(ServerCertVerified::assertion()),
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
    check: &ServerCheck,
    seen: SeenCertificate,
) -> PeerResult<Box<dyn Stream>> {
    let verifier = Verifier {
        check: check.clone(),
        seen,
        provider: provider(),
    };
    let config = ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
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
