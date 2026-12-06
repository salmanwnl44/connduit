//! Spike S8: the TLS stack chosen in ADR-0019 works on every platform the test
//! suite runs on.
//!
//! The Tier 1 build jobs prove the stack **compiles** for each target. This
//! file proves it **works**: a certificate generated here, a server and a
//! client built on the ring provider, a full handshake, and bytes in both
//! directions. Nothing here is production code; listener and upstream TLS are
//! separate tasks.

use std::sync::Arc;

use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_rustls::{TlsAcceptor, TlsConnector};

/// A self-signed certificate for `localhost`, generated for this run only.
fn certificate() -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
    let generated = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])
        .expect("generate a throwaway certificate");

    let certificate = generated.cert.der().clone();
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
        generated.signing_key.serialize_der(),
    ));

    (certificate, key)
}

fn server_config(
    certificate: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
) -> rustls::ServerConfig {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());

    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("the provider supports the default protocol versions")
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key)
        .expect("the certificate and key match");
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    config
}

fn client_config(trusted: Option<CertificateDer<'static>>) -> rustls::ClientConfig {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());

    let mut roots = rustls::RootCertStore::empty();
    if let Some(certificate) = trusted {
        roots.add(certificate).expect("the certificate is a root");
    }

    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("the provider supports the default protocol versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    config
}

#[tokio::test]
async fn a_handshake_completes_and_bytes_flow_both_ways() {
    let (certificate, key) = certificate();
    let acceptor = TlsAcceptor::from(Arc::new(server_config(certificate.clone(), key)));
    let connector = TlsConnector::from(Arc::new(client_config(Some(certificate))));

    let (client_io, server_io) = tokio::io::duplex(16 * 1024);

    let server = tokio::spawn(async move {
        let mut stream = acceptor
            .accept(server_io)
            .await
            .expect("the server accepts");
        let mut request = [0u8; 4];
        stream
            .read_exact(&mut request)
            .await
            .expect("read the request");
        stream.write_all(b"pong").await.expect("write the reply");
        stream.shutdown().await.expect("close the stream");
        request
    });

    let name = ServerName::try_from("localhost").expect("a valid server name");
    let mut stream = connector
        .connect(name, client_io)
        .await
        .expect("the handshake completes");

    // ALPN is how HTTP/1.1-only is advertised (TLS.md).
    assert_eq!(
        stream.get_ref().1.alpn_protocol(),
        Some(&b"http/1.1"[..]),
        "the negotiated protocol is http/1.1"
    );

    stream.write_all(b"ping").await.expect("write the request");
    let mut reply = Vec::new();
    stream
        .read_to_end(&mut reply)
        .await
        .expect("read the reply");

    assert_eq!(reply, b"pong");
    assert_eq!(&server.await.expect("the server task completes"), b"ping");
}

#[tokio::test]
async fn an_untrusted_certificate_fails_the_handshake() {
    let (certificate, key) = certificate();
    let acceptor = TlsAcceptor::from(Arc::new(server_config(certificate, key)));
    // The client trusts nothing, so verification must fail.
    let connector = TlsConnector::from(Arc::new(client_config(None)));

    let (client_io, server_io) = tokio::io::duplex(16 * 1024);
    let server = tokio::spawn(async move { acceptor.accept(server_io).await.is_ok() });

    let name = ServerName::try_from("localhost").expect("a valid server name");
    let result = connector.connect(name, client_io).await;

    assert!(result.is_err(), "verification is on by default");
    assert!(
        !server.await.expect("the server task completes"),
        "the server side sees the failed handshake too"
    );
}

#[tokio::test]
async fn a_certificate_for_another_name_fails_the_handshake() {
    let (certificate, key) = certificate();
    let acceptor = TlsAcceptor::from(Arc::new(server_config(certificate.clone(), key)));
    let connector = TlsConnector::from(Arc::new(client_config(Some(certificate))));

    let (client_io, server_io) = tokio::io::duplex(16 * 1024);
    let server = tokio::spawn(async move { acceptor.accept(server_io).await.is_ok() });

    // Trusted issuer, wrong name.
    let name = ServerName::try_from("other.example").expect("a valid server name");
    let result = connector.connect(name, client_io).await;

    assert!(result.is_err(), "the host name is verified");
    let _ = server.await;
}
