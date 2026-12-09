//! The connection-limited listener's public contract.
//!
//! `src/listener/mod.rs` owns the unit tests for the limit itself. These cover
//! the parts a caller depends on from outside the module: the address it
//! reports, the permit a connection carries, and the refusal of a limit that
//! could never serve traffic.

use std::time::Duration;

use axum::serve::Listener;
use connduit::listener::LimitedListener;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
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

/// The permit rides on the connection, so every byte of every response passes
/// through this wrapper's `poll_write`. Nothing asserted that those bytes reach
/// the socket. A forward that reported progress without writing would lose
/// every response body without an error anywhere: the gateway would look
/// healthy and answer nothing.
///
/// The deadline only bounds the failure. A working forward delivers the bytes
/// on the next poll, so a passing run does not wait for it.
#[tokio::test]
async fn bytes_written_to_an_accepted_connection_reach_the_client() {
    let bound = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a loopback port");
    let address = bound.local_addr().expect("read the address");
    let mut limited = LimitedListener::new(bound, 1);

    let mut client = TcpStream::connect(address).await.expect("connect a client");
    let (mut accepted, _peer) = limited.accept().await;

    accepted
        .write_all(b"connduit")
        .await
        .expect("the write through the accepted connection reports success");

    let mut received = [0u8; 8];
    tokio::time::timeout(Duration::from_secs(5), client.read_exact(&mut received))
        .await
        .expect("the bytes reach the client inside the deadline")
        .expect("the client reads all eight of them");
    assert_eq!(
        &received, b"connduit",
        "the client must receive exactly what was written to the accepted connection"
    );
}

/// Shutting down the write half is how the gateway ends a response whose length
/// the client cannot know, and how it closes a connection it is done with. The
/// accepted connection is deliberately still alive while the client reads, so
/// dropping it cannot be what ends that read: only a `FIN` that actually
/// reached the socket can. A shutdown that reported success without closing
/// would leave such a client waiting for bytes that are never coming.
#[tokio::test]
async fn shutting_down_an_accepted_connection_ends_the_clients_read() {
    let bound = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a loopback port");
    let address = bound.local_addr().expect("read the address");
    let mut limited = LimitedListener::new(bound, 1);

    let mut client = TcpStream::connect(address).await.expect("connect a client");
    let (mut accepted, _peer) = limited.accept().await;

    accepted
        .shutdown()
        .await
        .expect("the shutdown reports success");

    let mut received = [0u8; 1];
    let read = tokio::time::timeout(Duration::from_secs(5), client.read(&mut received))
        .await
        .expect("the client sees the close inside the deadline")
        .expect("the read ends cleanly rather than failing");
    assert_eq!(
        read, 0,
        "the client must read end of stream, not a byte and not nothing"
    );

    drop(accepted);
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
