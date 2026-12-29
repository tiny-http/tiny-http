use crate::connection::Connection;
use crate::util::refined_tcp_stream::Stream as RefinedStream;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{
    CertificateDer, PrivateKeyDer, PrivatePkcs1KeyDer, PrivatePkcs8KeyDer, PrivateSec1KeyDer,
};
use std::error::Error;
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr};
use std::sync::{Arc, Mutex};
use zeroize::Zeroizing;

/// A wrapper around an owned Rustls connection and corresponding stream.
///
/// Uses an internal Mutex to permit disparate reader & writer threads to access the stream independently.
pub(crate) struct RustlsStream(
    Arc<Mutex<rustls::StreamOwned<rustls::ServerConnection, Connection>>>,
);

impl RustlsStream {
    pub(crate) fn peer_addr(&mut self) -> std::io::Result<Option<SocketAddr>> {
        self.0
            .lock()
            .expect("Failed to lock SSL stream mutex")
            .sock
            .peer_addr()
    }

    pub(crate) fn shutdown(&mut self, how: Shutdown) -> std::io::Result<()> {
        self.0
            .lock()
            .expect("Failed to lock SSL stream mutex")
            .sock
            .shutdown(how)
    }
}

impl Clone for RustlsStream {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl Read for RustlsStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .expect("Failed to lock SSL stream mutex")
            .read(buf)
    }
}

impl Write for RustlsStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .expect("Failed to lock SSL stream mutex")
            .write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0
            .lock()
            .expect("Failed to lock SSL stream mutex")
            .flush()
    }
}

pub(crate) struct RustlsContext(Arc<rustls::ServerConfig>);

impl RustlsContext {
    pub(crate) fn from_pem(
        certificates: Vec<u8>,
        private_key: Zeroizing<Vec<u8>>,
    ) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let certificate_chain =
            CertificateDer::pem_slice_iter(&certificates).collect::<Result<Vec<_>, _>>()?;

        if certificate_chain.is_empty() {
            return Err("Couldn't extract certificate chain from config.".into());
        }

        let private_key = parse_private_key(&private_key)?;

        let tls_conf = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(certificate_chain, private_key)?;

        Ok(Self(Arc::new(tls_conf)))
    }

    pub(crate) fn accept(
        &self,
        stream: Connection,
    ) -> Result<RustlsStream, Box<dyn Error + Send + Sync + 'static>> {
        let connection = rustls::ServerConnection::new(self.0.clone())?;
        Ok(RustlsStream(Arc::new(Mutex::new(
            rustls::StreamOwned::new(connection, stream),
        ))))
    }
}

/// Returns the first private key in `pem`, preferring PKCS#8, then PKCS#1, then SEC1.
///
/// Every PEM section is read, so a malformed one is an error even after a usable key.
fn parse_private_key(pem: &[u8]) -> Result<PrivateKeyDer<'static>, Box<dyn Error + Send + Sync>> {
    let pkcs8_keys = PrivatePkcs8KeyDer::pem_slice_iter(pem).collect::<Result<Vec<_>, _>>()?;
    if let Some(key) = pkcs8_keys.into_iter().next() {
        return Ok(key.into());
    }

    let rsa_keys = PrivatePkcs1KeyDer::pem_slice_iter(pem).collect::<Result<Vec<_>, _>>()?;
    if let Some(key) = rsa_keys.into_iter().next() {
        return Ok(key.into());
    }

    let ec_keys = PrivateSec1KeyDer::pem_slice_iter(pem).collect::<Result<Vec<_>, _>>()?;
    if let Some(key) = ec_keys.into_iter().next() {
        return Ok(key.into());
    }

    Err("Couldn't extract private key from config.".into())
}

impl From<RustlsStream> for RefinedStream {
    fn from(stream: RustlsStream) -> Self {
        Self::Https(stream)
    }
}

#[cfg(test)]
mod tests {
    use super::parse_private_key;
    use rustls_pki_types::PrivateKeyDer;

    // The bodies are placeholders: only the PEM encoding is parsed here, not the keys.
    const PKCS8: &str = "-----BEGIN PRIVATE KEY-----\nAQ==\n-----END PRIVATE KEY-----\n";
    const PKCS8_OTHER: &str = "-----BEGIN PRIVATE KEY-----\nAg==\n-----END PRIVATE KEY-----\n";
    const PKCS1: &str = "-----BEGIN RSA PRIVATE KEY-----\nAw==\n-----END RSA PRIVATE KEY-----\n";
    const SEC1: &str = "-----BEGIN EC PRIVATE KEY-----\nBA==\n-----END EC PRIVATE KEY-----\n";

    fn parse(pem: &str) -> Option<PrivateKeyDer<'static>> {
        parse_private_key(pem.as_bytes()).ok()
    }

    #[test]
    fn first_pkcs8_key_is_preferred() {
        let pem = [PKCS1, PKCS8, PKCS8_OTHER].concat();
        assert!(
            matches!(parse(&pem), Some(PrivateKeyDer::Pkcs8(key)) if key.secret_pkcs8_der() == [1])
        );
    }

    #[test]
    fn pkcs1_key_is_used_without_a_pkcs8_key() {
        assert!(
            matches!(parse(PKCS1), Some(PrivateKeyDer::Pkcs1(key)) if key.secret_pkcs1_der() == [3])
        );
    }

    #[test]
    fn sec1_key_is_used_without_another_key() {
        assert!(
            matches!(parse(SEC1), Some(PrivateKeyDer::Sec1(key)) if key.secret_sec1_der() == [4])
        );
        assert!(matches!(
            parse(&[SEC1, PKCS1].concat()),
            Some(PrivateKeyDer::Pkcs1(_))
        ));
    }

    #[test]
    fn missing_private_key_is_an_error() {
        let encrypted =
            "-----BEGIN ENCRYPTED PRIVATE KEY-----\nAQ==\n-----END ENCRYPTED PRIVATE KEY-----\n";
        let certificate = include_str!("../../examples/ssl-cert.pem");
        for pem in ["", encrypted, certificate] {
            assert!(parse(pem).is_none());
        }
    }

    #[test]
    fn final_newline_is_optional() {
        assert!(parse(PKCS8.trim_end()).is_some());
    }

    #[test]
    fn malformed_section_after_the_key_is_an_error() {
        let pem = [PKCS8, "-----BEGIN PRIVATE KEY-----\nAg==\n"].concat();
        assert!(parse(&pem).is_none());
    }
}
