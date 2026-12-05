//! The one place that touches the TLS library (ADR-0019).
//!
//! Everything here names its crypto provider explicitly. Nothing installs or
//! relies on a process-wide default, so the gateway behaves the same whatever
//! else is linked into the process.

use std::sync::{Arc, OnceLock};

use rustls::crypto::CryptoProvider;
use rustls::pki_types::CertificateDer;

/// A failure while preparing TLS.
#[derive(Debug, thiserror::Error)]
pub enum TlsError {
    /// The provider cannot offer the protocol versions the gateway requires.
    #[error("the TLS provider does not support the required protocol versions: {0}")]
    Protocol(#[source] rustls::Error),
}

/// The crypto provider every TLS configuration in the gateway uses.
fn provider() -> Arc<CryptoProvider> {
    static PROVIDER: OnceLock<Arc<CryptoProvider>> = OnceLock::new();

    Arc::clone(PROVIDER.get_or_init(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider())))
}

/// The operating system's trusted roots, loaded once per process.
///
/// A certificate the platform store holds but the TLS library cannot parse is
/// skipped. An empty result is not an error here: a gateway with only `http`
/// upstreams never needs a root, and an `https` upstream then fails
/// verification at connect time, which is the safe outcome.
fn native_roots() -> &'static [CertificateDer<'static>] {
    static ROOTS: OnceLock<Vec<CertificateDer<'static>>> = OnceLock::new();

    ROOTS.get_or_init(|| rustls_native_certs::load_native_certs().certs)
}

/// Builds the client-side TLS configuration for upstream connections.
///
/// Verification is always on: the upstream's chain must lead to one of the
/// operating system's roots, be within its validity period, and match the
/// target's host name. TLS 1.2 is the floor and TLS 1.3 is preferred.
///
/// # Errors
///
/// Returns [`TlsError::Protocol`] when the provider cannot offer the default
/// protocol versions.
pub fn client_config() -> Result<rustls::ClientConfig, TlsError> {
    let mut roots = rustls::RootCertStore::empty();
    // Unparsable certificates are counted and skipped by the library.
    let _ = roots.add_parsable_certificates(native_roots().iter().cloned());

    let config = rustls::ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(TlsError::Protocol)?
        .with_root_certificates(roots)
        .with_no_client_auth();

    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::{client_config, provider};

    #[test]
    fn the_client_configuration_builds_without_a_process_default_provider() {
        // No provider has been installed process-wide in this test binary.
        assert!(client_config().is_ok());
    }

    #[test]
    fn the_provider_is_shared() {
        assert!(std::sync::Arc::ptr_eq(&provider(), &provider()));
    }
}
