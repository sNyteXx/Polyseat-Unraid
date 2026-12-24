//! TLS, and the two ways to know the server.

use std::io::{self, ErrorKind};
use std::path::Path;
use std::sync::Arc;

use rustls::client::Resumption;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{
    WebPkiSupportedAlgorithms, ring, verify_tls12_signature, verify_tls13_signature,
};
use rustls::pki_types::pem::{self, PemObject};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, Error, RootCertStore, SignatureScheme,
    StreamOwned,
};

use crate::net::Timed;
use crate::{Trust, at, broken};

/// Where Unraid (Slackware) and Debian keep the certificate authorities.
pub const AUTHORITIES: &str = "/etc/ssl/certs/ca-certificates.crt";

pub type Session = StreamOwned<ClientConnection, Timed>;

/// Shakes hands. The server has proved who it is when this returns.
pub fn connect(
    config: ClientConfig,
    name: ServerName<'static>,
    mut socket: Timed,
) -> io::Result<Session> {
    let mut session =
        ClientConnection::new(Arc::new(config), name).map_err(|e| broken(e.to_string()))?;
    session.complete_io(&mut socket)?;
    if session.is_handshaking() {
        return Err(ErrorKind::UnexpectedEof.into());
    }
    Ok(StreamOwned::new(session, socket))
}

pub fn config(trust: &Trust, authorities: &Path) -> io::Result<ClientConfig> {
    // All that rustls holds against ring is that it has no post-quantum key exchange. The provider
    // that has one would be a second crypto library, because Web Push needs ring in any case.
    #[allow(deprecated)]
    let provider = Arc::new(ring::default_provider());
    let algorithms = provider.signature_verification_algorithms;
    let builder = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| broken(e.to_string()))?;
    let mut config = match trust {
        Trust::System => builder
            .with_root_certificates(
                read_authorities(authorities).map_err(at(authorities.display()))?,
            )
            .with_no_client_auth(),
        Trust::Pinned(certificate) => builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pinned {
                certificate: certificate.clone(),
                algorithms,
            }))
            .with_no_client_auth(),
    };
    // Each connection has a config of its own, so the cache would never see a session again.
    config.resumption = Resumption::disabled();
    Ok(config)
}

pub fn first_certificate(pem: &[u8]) -> io::Result<Vec<u8>> {
    CertificateDer::from_pem_slice(pem)
        .map(|certificate| certificate.to_vec())
        .map_err(|e| broken(format!("no certificate in the PEM text: {e}")))
}

/// One certificate at a time, because only a third of each has to stay in memory.
fn read_authorities(path: &Path) -> io::Result<RootCertStore> {
    let mut roots = RootCertStore::empty();
    for certificate in CertificateDer::pem_file_iter(path).map_err(from_pem)? {
        match certificate {
            // Old bundles hold a few that rustls does not accept. The rest is still good.
            Ok(certificate) => drop(roots.add(certificate)),
            Err(e @ pem::Error::Io(_)) => return Err(from_pem(e)),
            Err(_) => {}
        }
    }
    if roots.is_empty() {
        return Err(broken(
            "there is no certificate authority in it, so no server can be verified",
        ));
    }
    Ok(roots)
}

fn from_pem(e: pem::Error) -> io::Error {
    match e {
        pem::Error::Io(e) => e,
        e => broken(e.to_string()),
    }
}

/// Accepts one certificate, for a server that signed its own.
///
/// Comparing it is only half of the check: a certificate is public, and anybody can show a copy. The
/// signatures below prove that the server holds the key that belongs to it, so they are verified
/// like those of any other server.
#[derive(Debug)]
struct Pinned {
    certificate: Vec<u8>,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if end_entity.as_ref() != self.certificate {
            return Err(Error::General(
                "the server shows another certificate than the pinned one".into(),
            ));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}
