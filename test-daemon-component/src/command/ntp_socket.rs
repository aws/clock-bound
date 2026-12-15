//! `ConnectedSocket` executable.
//!
//! This executable tests that [`ConnectedSocket`] connects a UDP socket without an explicit
//! bind: the kernel must assign a concrete local address and port, and the socket must only
//! exchange datagrams with its peer.
use clock_bound::daemon::io::ntp::ConnectedSocket;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::time::timeout;

/// Address of the Amazon Time Sync Service. Connecting a UDP socket sends no packet.
const AMAZON_TIME_SYNC: SocketAddr =
    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(169, 254, 169, 123)), 123);

/// How long to wait for a datagram that must never arrive.
const NO_DATAGRAM_WAIT: Duration = Duration::from_millis(250);

/// How long to wait for a datagram that must arrive.
const DATAGRAM_TIMEOUT: Duration = Duration::from_secs(5);

/// Run the NTP socket test.
///
/// # Panics
///
/// Panics if any check fails, or if the host has no route to the Amazon Time Sync Service.
pub async fn run() {
    test_loopback_exchange().await;
    test_datagrams_from_other_peers_are_dropped().await;
    test_routed_local_addr();
    println!("ntp_socket: all checks passed");
}

/// A connected socket sends to and receives from its peer, and the kernel assigned it a
/// concrete local address and port.
async fn test_loopback_exchange() {
    let server = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let server_addr = server.local_addr().unwrap();

    let socket = ConnectedSocket::connect(server_addr).unwrap();
    let local_addr = socket.local_addr().unwrap();
    println!("  loopback: local_addr={local_addr} peer_addr={server_addr}");

    assert_eq!(socket.peer_addr().unwrap(), server_addr);
    assert!(
        !local_addr.ip().is_unspecified(),
        "local address must not be UNSPECIFIED after connect: {local_addr}"
    );
    assert_ne!(local_addr.port(), 0, "kernel must assign a local port");

    socket.send(b"ping").await.unwrap();
    let mut buf = vec![0u8; 64];
    let (len, client_addr) = timeout(DATAGRAM_TIMEOUT, server.recv_from(&mut buf))
        .await
        .expect("server timed out waiting for the request")
        .unwrap();
    assert_eq!(&buf[..len], b"ping");
    assert_eq!(client_addr, local_addr, "request must come from local_addr");

    server.send_to(b"pong", client_addr).await.unwrap();
    let len = timeout(DATAGRAM_TIMEOUT, socket.recv(&mut buf))
        .await
        .expect("client timed out waiting for the response")
        .unwrap();
    assert_eq!(&buf[..len], b"pong");
}

/// A connected socket does not receive datagrams sent by anyone other than its peer.
async fn test_datagrams_from_other_peers_are_dropped() {
    let server = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let stranger = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();

    let socket = ConnectedSocket::connect(server.local_addr().unwrap()).unwrap();
    let local_addr = socket.local_addr().unwrap();

    stranger.send_to(b"intruder", local_addr).await.unwrap();

    let mut buf = vec![0u8; 64];
    let result = timeout(NO_DATAGRAM_WAIT, socket.recv(&mut buf)).await;
    assert!(
        result.is_err(),
        "datagram from a non-peer must be dropped, got {result:?}"
    );
    println!("  filtering: datagram from a non-peer was dropped");
}

/// Connecting to a routed address makes the kernel pick a specific, non-loopback source
/// address from the route to the peer.
fn test_routed_local_addr() {
    let socket = ConnectedSocket::connect(AMAZON_TIME_SYNC).unwrap();
    let local_addr = socket.local_addr().unwrap();
    println!("  route: local_addr={local_addr} peer_addr={AMAZON_TIME_SYNC}");

    assert_eq!(socket.peer_addr().unwrap(), AMAZON_TIME_SYNC);
    assert!(
        !local_addr.ip().is_unspecified(),
        "local address must not be UNSPECIFIED after connect: {local_addr}"
    );
    assert!(
        !local_addr.ip().is_loopback(),
        "local address must come from the route to the peer: {local_addr}"
    );
    assert_ne!(local_addr.port(), 0, "kernel must assign a local port");
}
