//! The self-signed certificate a local peer presents.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

/// A certificate for `localhost` and `127.0.0.1` with its private key.
///
/// rcgen's default validity is fixed (1975 to 4096), so no test depends on the
/// current date. Trust it by adding [`PeerIdentity::certificate_der`] as a root.
#[derive(Clone, Debug)]
pub struct PeerIdentity {
    certificate: CertificateDer<'static>,
    private_key_pkcs8: Vec<u8>,
}

impl PeerIdentity {
    /// Generates a new self-signed identity.
    ///
    /// # Errors
    ///
    /// Returns the rcgen error when key generation or signing fails.
    pub fn generate() -> Result<Self, rcgen::Error> {
        let generated = rcgen::generate_simple_self_signed(vec![
            "localhost".to_owned(),
            "127.0.0.1".to_owned(),
        ])?;
        Ok(Self {
            certificate: generated.cert.der().clone(),
            private_key_pkcs8: generated.signing_key.serialize_der(),
        })
    }

    /// The DER certificate, to add as a trusted root.
    #[must_use]
    pub fn certificate_der(&self) -> &[u8] {
        self.certificate.as_ref()
    }

    /// The PEM certificate, for clients that take a PEM root.
    #[must_use]
    pub fn certificate_pem(&self) -> String {
        let encoded = STANDARD.encode(self.certificate.as_ref());
        let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
        for line in encoded.as_bytes().chunks(64) {
            pem.push_str(&String::from_utf8_lossy(line));
            pem.push('\n');
        }
        pem.push_str("-----END CERTIFICATE-----\n");
        pem
    }

    /// A rustls root store trusting only this identity.
    ///
    /// # Errors
    ///
    /// Returns the rustls error when the certificate is not a valid trust anchor.
    pub fn root_store(&self) -> Result<rustls::RootCertStore, rustls::Error> {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(self.certificate.clone())?;
        Ok(roots)
    }

    pub(crate) fn server_chain(&self) -> (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>) {
        (
            vec![self.certificate.clone()],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.private_key_pkcs8.clone())),
        )
    }
}
