//! The connection-limited listener's public contract.
//!
//! `src/listener/mod.rs` owns the unit tests for the limit itself. These cover
//! the parts a caller depends on from outside the module: the address it
//! reports, the permit a connection carries, and the refusal of a limit that
//! could never serve traffic.

use axum::serve::Listener;
use connduit::listener::LimitedListener;
use tokio::net::TcpStream;

/// A caller that binds port `0` learns the port from the listener and nowhere
/// else, so an address that is not the accepting socket sends every client
/// somewhere the gateway is not.
#[tokio::test]
async fn the_address_the_listener_reports_is_the_socket_it_accepts_on() {
    let bound = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a loopback port");
    let mut limited = LimitedListener::new(bound, 1);

    let reported =
        Listener::local_addr(&limited).expect("the limited listener reports its address");

    let client = TcpStream::connect(reported)
        .await
        .expect("the reported address accepts connections");
    let dialled_from = client.local_addr().expect("read the client's own address");

    let (_accepted, peer) = limited.accept().await;
    assert_eq!(
        peer, dialled_from,
        "the connection accepted must be the one that dialled the reported address"
    );
}

/// The limit is only real because the permit rides on the connection: nothing
/// in the accept loop hands it back. A connection that kept its permit after
/// being dropped would shrink the limit by one for the rest of the process.
#[tokio::test]
async fn an_accepted_connection_holds_a_permit_until_it_is_dropped() {
    let bound = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a loopback port");
    let address = bound.local_addr().expect("read the address");
    let mut limited = LimitedListener::new(bound, 2);

    assert_eq!(limited.in_flight(), 0, "nothing has been accepted yet");

    let client = TcpStream::connect(address).await.expect("connect a client");
    let (accepted, _peer) = limited.accept().await;
    assert_eq!(
        limited.in_flight(),
        1,
        "the accepted connection holds one of the two permits"
    );

    drop(accepted);
    assert_eq!(
        limited.in_flight(),
        0,
        "dropping the connection returns its permit"
    );

    drop(client);
}

/// A zero limit cannot be served: the accept loop would wait on a permit the
/// semaphore can never grant, so the gateway would bind its port, accept
/// nothing, and report nothing. The documented panic is the diagnostic that
/// failure mode lacks.
#[tokio::test]
#[should_panic(expected = "a connection limit of zero cannot serve traffic")]
async fn a_connection_limit_of_zero_is_refused_at_construction() {
    let bound = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a loopback port");

    let _ = LimitedListener::new(bound, 0);
}
