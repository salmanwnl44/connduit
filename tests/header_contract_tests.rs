//! The header contract as it reaches a real upstream.
//!
//! The unit tests prove each rule in isolation; these prove the assembled
//! request that leaves the gateway.

mod support;

use std::net::SocketAddr;

use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedTarget,
    ValidatedUpstream, units::parse_cidr,
};
use connduit::{AppState, serve};
use http::Method;
use support::MockUpstream;
use tokio::net::TcpListener;

fn config(upstream: &str, trusted: &[&str], preserve_host: bool) -> ValidatedConfig {
    ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("the test address parses"),
        timeouts: Timeouts::default(),
        admin_address: "127.0.0.1:9901"
            .parse()
            .expect("the test admin address parses"),
        limits: Limits::default(),
        tls: None,
        trusted_proxies: trusted
            .iter()
            .map(|cidr| parse_cidr(cidr).expect("the test CIDR parses"))
            .collect(),
        upstreams: vec![ValidatedUpstream {
            id: "users".to_owned(),
            targets: vec![ValidatedTarget {
                url: url::Url::parse(upstream).expect("the test URL parses"),
                ca: None,
            }],
            preserve_host,
            max_in_flight: None,
            queue_wait: std::time::Duration::ZERO,
        }],
        routes: vec![ValidatedRoute {
            id: "users-api".to_owned(),
            path: "/api".to_owned(),
            path_type: PathType::Prefix,
            strip_prefix: false,
            methods: vec![Method::GET],
            upstream: "users".to_owned(),
        }],
    }
}

fn client() -> reqwest::Client {
    connduit::forwarding::build_client().expect("the test client builds")
}

async fn start(config: ValidatedConfig) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a proxy port");
    let address = listener.local_addr().expect("read the address");
    tokio::spawn(serve(listener, AppState::new(config, client())));
    address
}

/// Reads one request header from the upstream's recorded request text.
fn request_header(request: &str, name: &str) -> Option<String> {
    request
        .lines()
        .take_while(|line| !line.is_empty())
        .skip(1)
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name)
                .then(|| value.trim().to_owned())
        })
}

fn forwarded(upstream: &MockUpstream) -> String {
    upstream
        .requests()
        .first()
        .cloned()
        .expect("the upstream received a request")
}

fn upstream_authority(url: &str) -> String {
    url::Url::parse(url)
        .expect("the upstream URL parses")
        .authority()
        .to_owned()
}

#[tokio::test]
async fn the_upstream_sees_the_configured_host() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url(), &[], false)).await;

    let response = client()
        .get(format!("http://{address}/api/users"))
        .header("host", "evil.example")
        .send()
        .await
        .expect("the gateway answers");

    assert_eq!(response.status(), 200);
    let request = forwarded(&upstream);

    assert_eq!(
        request_header(&request, "host").as_deref(),
        Some(upstream_authority(&upstream.url()).as_str()),
        "the configured target must set Host"
    );
}

#[tokio::test]
async fn preserve_host_keeps_the_client_value() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url(), &[], true)).await;

    client()
        .get(format!("http://{address}/api/users"))
        .header("host", "client.example")
        .send()
        .await
        .expect("the gateway answers");

    let request = forwarded(&upstream);
    assert_eq!(
        request_header(&request, "host").as_deref(),
        Some("client.example")
    );
}

#[tokio::test]
async fn an_untrusted_forwarded_for_is_replaced_and_forwarded_is_dropped() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url(), &[], false)).await;

    client()
        .get(format!("http://{address}/api/users"))
        .header("x-forwarded-for", "1.2.3.4")
        .header("forwarded", "for=1.2.3.4")
        .send()
        .await
        .expect("the gateway answers");

    let request = forwarded(&upstream);

    assert_eq!(
        request_header(&request, "x-forwarded-for").as_deref(),
        Some("127.0.0.1"),
        "an untrusted claim must be replaced by the observed peer"
    );
    assert_eq!(
        request_header(&request, "x-forwarded-proto").as_deref(),
        Some("http")
    );
    assert!(
        request_header(&request, "forwarded").is_none(),
        "an untrusted Forwarded header must not survive"
    );
}

#[tokio::test]
async fn a_trusted_forwarded_for_is_extended_and_forwarded_is_kept() {
    let upstream = MockUpstream::builder().body("ok").start();
    let address = start(config(&upstream.url(), &["127.0.0.1/32"], false)).await;

    client()
        .get(format!("http://{address}/api/users"))
        .header("x-forwarded-for", "1.2.3.4")
        .header("forwarded", "for=1.2.3.4")
        .send()
        .await
        .expect("the gateway answers");

    let request = forwarded(&upstream);

    assert_eq!(
        request_header(&request, "x-forwarded-for").as_deref(),
        Some("1.2.3.4, 127.0.0.1")
    );
    assert_eq!(
        request_header(&request, "forwarded").as_deref(),
        Some("for=1.2.3.4"),
        "a trusted proxy's Forwarded header is preserved"
    );
}
