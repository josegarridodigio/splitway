//! What the kernel really does with a destination, asked over netlink.

use std::{collections::HashSet, io, net::IpAddr};

use netlink_packet_core::{
    NLM_F_DUMP, NLM_F_REQUEST, NetlinkDeserializable, NetlinkHeader, NetlinkMessage,
    NetlinkPayload, NetlinkSerializable,
};
use netlink_packet_route::{
    AddressFamily, RouteNetlinkMessage,
    route::{RouteAttribute, RouteMessage},
};
use netlink_packet_sock_diag::{
    SockDiagMessage,
    constants::{AF_INET, AF_INET6, IPPROTO_TCP},
    inet::{ExtensionFlags, InetRequest, SocketId, StateFlags},
};
use netlink_sys::{
    Socket, SocketAddr,
    protocols::{NETLINK_ROUTE, NETLINK_SOCK_DIAG},
};
use nix::net::if_::if_indextoname;

/// Read-only questions to the kernel.
pub trait Kernel: Send + Sync {
    /// The interface a new connection to `ip` would leave through.
    ///
    /// # Errors
    /// There is no route, or netlink failed.
    fn route_interface(&self, ip: IpAddr) -> io::Result<String>;

    /// The far ends of every TCP connection that is not closed.
    ///
    /// # Errors
    /// Netlink failed.
    fn tcp_peers(&self) -> io::Result<HashSet<IpAddr>>;
}

/// The running kernel.
#[derive(Debug, Clone, Copy, Default)]
pub struct Netlink;

impl Kernel for Netlink {
    fn route_interface(&self, ip: IpAddr) -> io::Result<String> {
        let mut question = RouteMessage::default();
        (
            question.header.address_family,
            question.header.destination_prefix_length,
        ) = match ip {
            IpAddr::V4(_) => (AddressFamily::Inet, 32),
            IpAddr::V6(_) => (AddressFamily::Inet6, 128),
        };
        question
            .attributes
            .push(RouteAttribute::Destination(ip.into()));
        let mut index = None;
        ask(
            NETLINK_ROUTE,
            RouteNetlinkMessage::GetRoute(question),
            0,
            |answer| {
                if let RouteNetlinkMessage::NewRoute(route) = answer {
                    index = route
                        .attributes
                        .iter()
                        .find_map(|attribute| match attribute {
                            RouteAttribute::Oif(index) => Some(*index),
                            _ => None,
                        });
                }
            },
        )?;
        let index = index.ok_or(io::ErrorKind::NetworkUnreachable)?;
        let name = if_indextoname(index)?;
        name.into_string().map_err(io::Error::other)
    }

    fn tcp_peers(&self) -> io::Result<HashSet<IpAddr>> {
        let mut peers = HashSet::new();
        for (family, socket_id) in [
            (AF_INET, SocketId::new_v4()),
            (AF_INET6, SocketId::new_v6()),
        ] {
            let question = SockDiagMessage::InetRequest(InetRequest {
                family,
                protocol: IPPROTO_TCP,
                extensions: ExtensionFlags::empty(),
                states: StateFlags::all() - StateFlags::LISTEN - StateFlags::CLOSE,
                socket_id,
            });
            ask(NETLINK_SOCK_DIAG, question, NLM_F_DUMP, |answer| {
                if let SockDiagMessage::InetResponse(socket) = answer {
                    // IPv4 destinations of IPv6 sockets come in their mapped form.
                    peers.insert(socket.header.socket_id.destination_address.to_canonical());
                }
            })?;
        }
        Ok(peers)
    }
}

/// Sends one question and reads every part of the answer. The kernel answers
/// at once, so blocking is fine.
fn ask<T>(protocol: isize, question: T, flags: u16, mut each: impl FnMut(T)) -> io::Result<()>
where
    T: NetlinkSerializable + NetlinkDeserializable,
{
    let mut socket = Socket::new(protocol)?;
    socket.bind_auto()?;
    socket.connect(&SocketAddr::new(0, 0))?;
    let mut header = NetlinkHeader::default();
    header.flags = NLM_F_REQUEST | flags;
    let mut request = NetlinkMessage::new(header, NetlinkPayload::InnerMessage(question));
    request.finalize();
    let mut bytes = vec![0; request.buffer_len()];
    request.serialize(&mut bytes);
    socket.send(&bytes, 0)?;
    loop {
        let (datagram, _) = socket.recv_from_full()?;
        let mut rest = &datagram[..];
        while !rest.is_empty() {
            let part = NetlinkMessage::<T>::deserialize(rest).map_err(io::Error::other)?;
            // Parts are padded to four bytes.
            let len = (part.header.length as usize).next_multiple_of(4);
            match part.payload {
                NetlinkPayload::InnerMessage(answer) => each(answer),
                NetlinkPayload::Error(error) => return Err(error.to_io()),
                NetlinkPayload::Done(_) => return Ok(()),
                _ => {}
            }
            if flags & NLM_F_DUMP == 0 {
                return Ok(());
            }
            rest = rest.get(len.max(1)..).unwrap_or_default();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream};

    use super::*;

    #[test]
    fn loopback_leaves_through_lo() {
        for ip in ["127.0.0.1", "::1"] {
            assert_eq!(
                Netlink.route_interface(ip.parse().unwrap()).unwrap(),
                "lo",
                "{ip}"
            );
        }
    }

    #[test]
    fn open_connections_are_seen_and_closed_ones_are_not() {
        // Any address of 127.0.0.0/8 works, and nothing else uses this one.
        let listener = TcpListener::bind("127.83.7.1:0").unwrap();
        let peer = listener.local_addr().unwrap().ip();
        assert!(!Netlink.tcp_peers().unwrap().contains(&peer));
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        assert!(Netlink.tcp_peers().unwrap().contains(&peer));
        drop(stream);
    }
}
