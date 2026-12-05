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

/// Extra certificate authorities trusted for one upstream (`ca_file`).
///
/// `Debug` prints only how many there are.
#[derive(Clone)]
pub struct TrustRoots(Arc<Vec<CertificateDer<'static>>>);

impl std::fmt::Debug for TrustRoots {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "TrustRoots({} certificates)", self.0.len())
    }
}

/// Loads a PEM bundle of certificate authorities.
///
/// Every certificate in the file must be usable as a trust anchor: a bundle
/// that is partly ignored would be trusted differently from how it reads.
///
/// # Errors
///
/// Returns a message naming the file when it cannot be read, holds no
/// certificate, or holds one that cannot be a trust anchor.
pub fn load_roots(path: &std::path::Path) -> Result<TrustRoots, String> {
    use rustls::pki_types::pem::PemObject;

    let certificates: Vec<CertificateDer<'static>> =
        CertificateDer::pem_slice_iter(&read_pem(path)?)
            .collect::<Result<_, _>>()
            .map_err(|_| format!("`{}` is not a valid PEM certificate bundle", path.display()))?;

    if certificates.is_empty() {
        return Err(format!("`{}` contains no certificate", path.display()));
    }

    let mut store = rustls::RootCertStore::empty();
    for certificate in &certificates {
        store.add(certificate.clone()).map_err(|error| {
            format!(
                "`{}` contains a certificate that cannot be a trust anchor: {error}",
                path.display()
            )
        })?;
    }

    Ok(TrustRoots(Arc::new(certificates)))
}

/// Returns `true` when `error`, or anything it wraps, is a TLS failure: a
/// rejected certificate, a failed handshake, a protocol violation.
///
/// The TLS layer reports through `std::io::Error`, and layers above wrap that
/// in further I/O errors. An I/O error's `source()` skips the error it wraps,
/// so the wrapped error is followed explicitly as well as the source chain.
#[must_use]
pub fn is_tls_failure(error: &(dyn std::error::Error + 'static)) -> bool {
    if error.is::<rustls::Error>() {
        return true;
    }

    if let Some(inner) = error
        .downcast_ref::<std::io::Error>()
        .and_then(std::io::Error::get_ref)
    {
        if is_tls_failure(inner) {
            return true;
        }
    }

    error.source().is_some_and(is_tls_failure)
}

/// Builds the client-side TLS configuration for upstream connections.
///
/// Verification is always on: the upstream's chain must lead to a trusted
/// root, be within its validity period, and match the target's host name. The
/// trusted roots are the operating system's, plus `extra` for an upstream with
/// a `ca_file`. TLS 1.2 is the floor and TLS 1.3 is preferred.
///
/// # Errors
///
/// Returns [`TlsError::Protocol`] when the provider cannot offer the default
/// protocol versions.
pub fn client_config_with(extra: Option<&TrustRoots>) -> Result<rustls::ClientConfig, TlsError> {
    let mut roots = rustls::RootCertStore::empty();
    // Unparsable certificates are counted and skipped by the library.
    let _ = roots.add_parsable_certificates(native_roots().iter().cloned());
    if let Some(extra) = extra {
        // Already checked one by one in `load_roots`.
        let _ = roots.add_parsable_certificates(extra.0.iter().cloned());
    }

    let config = rustls::ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(TlsError::Protocol)?
        .with_root_certificates(roots)
        .with_no_client_auth();

    Ok(config)
}

/// The client configuration that trusts only the operating system's roots.
///
/// # Errors
///
/// As [`client_config_with`].
pub fn client_config() -> Result<rustls::ClientConfig, TlsError> {
    client_config_with(None)
}

/// The largest certificate or key file the gateway will read.
///
/// A real chain is a few kilobytes. The cap keeps a path that points at
/// something else (a device, a huge file) from being read into memory.
const MAX_PEM_BYTES: u64 = 1024 * 1024;

/// The TLS identity of a listener: its certificate chain and private key,
/// already checked against each other.
///
/// `Debug` prints no key material.
#[derive(Clone)]
pub struct ServerTls(Arc<rustls::ServerConfig>);

impl std::fmt::Debug for ServerTls {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ServerTls(..)")
    }
}

impl ServerTls {
    /// The server configuration, for building an acceptor.
    #[must_use]
    pub fn config(&self) -> Arc<rustls::ServerConfig> {
        Arc::clone(&self.0)
    }
}

impl ServerTls {
    /// Performs the server side of the handshake on an accepted connection.
    ///
    /// The caller bounds this with a deadline: a client can stall a handshake
    /// exactly as it can stall a request head.
    ///
    /// # Errors
    ///
    /// Returns the I/O error when the handshake fails, for example because the
    /// peer spoke plaintext, offered no acceptable protocol version, or went
    /// away.
    pub async fn accept<S>(&self, io: S) -> std::io::Result<MaybeTls<S>>
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    {
        let stream = tokio_rustls::TlsAcceptor::from(self.config())
            .accept(io)
            .await?;
        Ok(MaybeTls::Tls(Box::new(stream)))
    }
}

/// A client connection that is either plaintext or TLS.
///
/// One type for both keeps the layers above it (idle deadlines, HTTP) unaware
/// of which it is.
#[derive(Debug)]
pub enum MaybeTls<S> {
    /// The listener has no `tls` table.
    Plain(S),
    /// The handshake completed. Boxed: the TLS state is large.
    Tls(Box<tokio_rustls::server::TlsStream<S>>),
}

impl<S> tokio::io::AsyncRead for MaybeTls<S>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buffer: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Plain(stream) => std::pin::Pin::new(stream).poll_read(cx, buffer),
            Self::Tls(stream) => std::pin::Pin::new(stream.as_mut()).poll_read(cx, buffer),
        }
    }
}

impl<S> tokio::io::AsyncWrite for MaybeTls<S>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buffer: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(stream) => std::pin::Pin::new(stream).poll_write(cx, buffer),
            Self::Tls(stream) => std::pin::Pin::new(stream.as_mut()).poll_write(cx, buffer),
        }
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Plain(stream) => std::pin::Pin::new(stream).poll_flush(cx),
            Self::Tls(stream) => std::pin::Pin::new(stream.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Plain(stream) => std::pin::Pin::new(stream).poll_shutdown(cx),
            Self::Tls(stream) => std::pin::Pin::new(stream.as_mut()).poll_shutdown(cx),
        }
    }
}

/// Why a listener's TLS material was refused, and which file is at fault.
///
/// The messages name the problem and the path. They never contain file
/// contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerTlsError {
    /// The certificate file is missing, unreadable, or holds no usable chain.
    Certificate(String),
    /// The private-key file is missing, unreadable, holds no usable key, or
    /// does not belong to the certificate.
    PrivateKey(String),
}

/// Reads at most [`MAX_PEM_BYTES`] of a regular file.
fn read_pem(path: &std::path::Path) -> Result<Vec<u8>, String> {
    use std::io::Read;

    let metadata = std::fs::metadata(path)
        .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
    if !metadata.is_file() {
        return Err(format!("`{}` is not a regular file", path.display()));
    }
    if metadata.len() > MAX_PEM_BYTES {
        return Err(format!(
            "`{}` is larger than {MAX_PEM_BYTES} bytes",
            path.display()
        ));
    }

    let file = std::fs::File::open(path)
        .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(MAX_PEM_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read `{}`: {error}", path.display()))?;

    Ok(bytes)
}

/// Loads a listener's certificate chain and private key and checks that they
/// belong together.
///
/// The resulting configuration offers TLS 1.3 and TLS 1.2, requests no client
/// certificate, and advertises only `http/1.1` through ALPN (`TLS.md`).
///
/// # Errors
///
/// Returns [`ServerTlsError`] naming the file at fault.
pub fn load_server(
    certificate: &std::path::Path,
    private_key: &std::path::Path,
) -> Result<ServerTls, ServerTlsError> {
    use rustls::pki_types::PrivateKeyDer;
    use rustls::pki_types::pem::PemObject;

    let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(
        &read_pem(certificate).map_err(ServerTlsError::Certificate)?,
    )
    .collect::<Result<_, _>>()
    .map_err(|_| {
        ServerTlsError::Certificate(format!(
            "`{}` is not a valid PEM certificate chain",
            certificate.display()
        ))
    })?;

    if chain.is_empty() {
        return Err(ServerTlsError::Certificate(format!(
            "`{}` contains no certificate",
            certificate.display()
        )));
    }

    let key =
        PrivateKeyDer::from_pem_slice(&read_pem(private_key).map_err(ServerTlsError::PrivateKey)?)
            .map_err(|_| {
                ServerTlsError::PrivateKey(format!(
                    "`{}` contains no usable PEM private key",
                    private_key.display()
                ))
            })?;

    let mut config = rustls::ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(|error| ServerTlsError::Certificate(error.to_string()))?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(|error| {
            // The library's message describes the mismatch, never the key.
            ServerTlsError::PrivateKey(format!(
                "`{}` cannot be used with the certificate: {error}",
                private_key.display()
            ))
        })?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];

    Ok(ServerTls(Arc::new(config)))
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
    fn a_tls_error_is_found_under_nested_io_errors() {
        use std::io::{Error, ErrorKind};

        // The shape the HTTP client reports: an I/O error wrapping an I/O
        // error wrapping the TLS error.
        let tls = rustls::Error::General("handshake failed".to_owned());
        let nested = Error::other(Error::new(ErrorKind::InvalidData, tls));
        assert!(super::is_tls_failure(&nested));

        let plain = Error::new(ErrorKind::ConnectionRefused, "refused");
        assert!(!super::is_tls_failure(&plain));
        assert!(!super::is_tls_failure(&Error::other(plain)));
    }

    #[test]
    fn the_provider_is_shared() {
        assert!(std::sync::Arc::ptr_eq(&provider(), &provider()));
    }
}
