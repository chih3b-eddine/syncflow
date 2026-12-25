//! TLS for peer sync (rustls, ring provider). Certificates are PEM files
//! supplied by the user. The client verifies the server against `ca_file`:
//! a certificate identical to one in the file is accepted as pinned (which
//! covers self-signed certificates), otherwise normal chain and name
//! validation applies. There is no plaintext fallback.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::{ring, verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, RootCertStore, ServerConfig,
    ServerConnection, SignatureScheme, StreamOwned,
};

use crate::network::{PeerError, PeerResult, PeerTlsConfig};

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
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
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
