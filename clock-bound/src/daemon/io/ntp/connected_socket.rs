//! A UDP socket connected to a single remote peer.
use std::{
    io,
    net::{self, SocketAddr},
};

use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;

/// A tokio UDP socket that has been `connect(2)`ed to exactly one peer, without an explicit
/// `bind(2)`.
///
/// Connecting an unbound UDP socket makes the kernel pick an ephemeral local port and the
/// source address from the route to the peer. No packet is sent by connecting. Afterwards the
/// kernel only delivers datagrams that come from the peer, so callers do not need to filter on
/// the sender address.
#[derive(Debug)]
pub struct ConnectedSocket(UdpSocket);

impl ConnectedSocket {
    /// Creates a UDP socket of the peer's address family and connects it to `peer`.
    ///
    /// This is synchronous on purpose. Connecting a UDP socket only records the peer and picks
    /// the local address from the route table, so it completes immediately without any network
    /// round trip. Taking a [`SocketAddr`] means no DNS resolution can happen here either.
    ///
    /// # Errors
    /// Returns an error if the socket cannot be created or configured, or if `connect(2)`
    /// fails, e.g. because there is no route to `peer` or its address family is unsupported.
    ///
    /// # Panics
    /// Panics if called outside the context of a tokio runtime with the IO driver enabled.
    pub fn connect(peer: SocketAddr) -> io::Result<Self> {
        let socket = Socket::new(Domain::for_address(peer), Type::DGRAM, Some(Protocol::UDP))?;
        // tokio requires the descriptor to be non-blocking before it takes ownership.
        socket.set_nonblocking(true)?;
        socket.connect(&peer.into())?;
        UdpSocket::from_std(net::UdpSocket::from(socket)).map(Self)
    }

    /// Sends `buf` to the peer as a single datagram, returning the number of bytes sent.
    ///
    /// # Errors
    /// Returns an error if the send fails.
    pub async fn send(&self, buf: &[u8]) -> io::Result<usize> {
        self.0.send(buf).await
    }

    /// Receives a single datagram from the peer into `buf`, returning its length.
    ///
    /// Bytes beyond the length of `buf` are discarded. Because the socket is connected, an
    /// ICMP error caused by an earlier send, such as port unreachable, can be reported here.
    ///
    /// # Errors
    /// Returns an error if the receive fails.
    pub async fn recv(&self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.recv(buf).await
    }

    /// Returns the local address chosen by the kernel when connecting.
    ///
    /// # Errors
    /// Returns an error if the address cannot be retrieved.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.local_addr()
    }

    /// Returns the peer this socket is connected to.
    ///
    /// # Errors
    /// Returns an error if the address cannot be retrieved.
    pub fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.0.peer_addr()
    }
}
