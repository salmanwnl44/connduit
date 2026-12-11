//! Admin endpoints: liveness, readiness, statistics, and isolation.

use std::net::SocketAddr;
use std::time::Duration;

use connduit::AppState;
use connduit::admin::{AdminState, Readiness};
use connduit::config::{
    Limits, PathType, Timeouts, ValidatedConfig, ValidatedRoute, ValidatedTarget, ValidatedUpstream,
};
use connduit::telemetry::counters::Counters;
use tokio::net::TcpListener;

async fn start_admin(readiness: Readiness) -> (SocketAddr, tokio::sync::watch::Sender<bool>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind an admin port");
    let address = listener.local_addr().expect("read the address");

    let (stop, mut stopped) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        let _ = connduit::admin::serve(
            listener,
            AdminState::new(readiness, std::sync::Arc::new(Counters::new())),
            async move {
                let _ = stopped.changed().await;
            },
        )
        .await;
    });

    (address, stop)
}

async fn status(address: SocketAddr, path: &str) -> (u16, String) {
    let response = connduit::forwarding::build_client()
        .expect("the test client builds")
        .get(format!("http://{address}{path}"))
        .send()
        .await
        .expect("the admin listener answers");
    let status = response.status().as_u16();
    (status, response.text().await.expect("the body"))
}

#[tokio::test]
async fn livez_stays_up_while_readyz_reports_draining() {
    let readiness = Readiness::new();
    let (address, _stop) = start_admin(readiness.clone()).await;

    assert_eq!(status(address, "/livez").await.0, 200);
    assert_eq!(status(address, "/readyz").await.0, 200);

    let (_, stats) = status(address, "/stats").await;
    assert!(stats.contains("\"ready\":true"), "got: {stats}");
    assert!(
        stats.contains("\"requests_total\":"),
        "counters are exposed: {stats}"
    );
    assert!(
        stats.contains("\"outcomes\":["),
        "the fixed outcome list is exposed: {stats}"
    );

    readiness.set_draining();

    let (live, _) = status(address, "/livez").await;
    let (ready, body) = status(address, "/readyz").await;
    assert_eq!(live, 200, "liveness must not follow readiness");
    assert_eq!(ready, 503, "readiness must report draining");
    assert!(body.contains("draining"), "got: {body}");

    let (_, stats) = status(address, "/stats").await;
    assert!(stats.contains("\"ready\":false"), "got: {stats}");
}

/// `Readiness::default()` is what a composition root gets when it builds the
/// flag without naming a state. It must accept work: a default that started
/// draining would keep the process out of rotation for ever, and readiness is
/// one-way, so nothing could put it back.
#[tokio::test]
async fn a_default_readiness_flag_reports_ready() {
    let (address, _stop) = start_admin(Readiness::default()).await;

    let (ready, body) = status(address, "/readyz").await;
    assert_eq!(ready, 200, "a default flag must accept work");
    assert!(body.contains("ready"), "got: {body}");

    let (_, stats) = status(address, "/stats").await;
    assert!(stats.contains("\"ready\":true"), "got: {stats}");
}

fn config() -> ValidatedConfig {
    ValidatedConfig {
        address: "127.0.0.1:0".parse().expect("the test address parses"),
        trusted_proxies: Vec::new(),
        tls: None,
        timeouts: Timeouts::default(),
        limits: Limits::default(),
        admin_address: "127.0.0.1:0".parse().expect("the admin address parses"),
        upstreams: vec![ValidatedUpstream {
            id: "users".to_owned(),
            targets: vec![ValidatedTarget {
                url: url::Url::parse("http://127.0.0.1:3001").expect("the test URL parses"),
                ca: None,
            }],
            preserve_host: false,
            max_in_flight: None,
            queue_wait: Duration::ZERO,
        }],
        routes: vec![ValidatedRoute {
            id: "users-api".to_owned(),
            path: "/api".to_owned(),
            path_type: PathType::Prefix,
            strip_prefix: false,
            methods: vec![http::Method::GET],
            upstream: "users".to_owned(),
        }],
    }
}

#[tokio::test]
async fn the_admin_routes_are_not_on_the_public_listener() {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a public port");
    let address = listener.local_addr().expect("read the address");
    let client = connduit::forwarding::build_client().expect("the test client builds");
    tokio::spawn(connduit::serve(listener, AppState::new(config(), client)));

    // The proxy answers with its own 404 body, not the admin endpoints.
    for path in ["/livez", "/readyz", "/stats"] {
        let response = connduit::forwarding::build_client()
            .expect("the test client builds")
            .get(format!("http://{address}{path}"))
            .send()
            .await
            .expect("the proxy answers");
        assert_eq!(response.status(), 404, "{path} must not be proxied");
        let body = response.text().await.expect("the body");
        assert!(body.contains("route_not_found"), "got: {body}");
    }
}
