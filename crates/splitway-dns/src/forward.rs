//! Queries to upstream servers.

use std::{io, net::SocketAddr, time::Duration};

use hickory_proto::{
    op::{Message, ResponseCode},
    rr::{Name, RecordType},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpSocket, UdpSocket},
    time::timeout,
};
use tracing::debug;

use crate::message::Query;

const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(2);

/// DNS servers and the interface that leads to them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upstream {
    pub servers: Vec<SocketAddr>,
    pub interface: String,
}

/// Whether any of the servers answers at all, whatever the answer is.
pub async fn probe(upstream: &Upstream) -> bool {
    let mut message = Message::query();
    message.metadata.recursion_desired = true;
    message.add_query(hickory_proto::op::Query::query(
        Name::root(),
        RecordType::NS,
    ));
    let Ok(bytes) = message.to_vec() else {
        return false;
    };
    let Some(query) = Query::parse(&bytes) else {
        return false;
    };
    forward(&query, &bytes, [upstream.clone()]).await.is_some()
}

/// An upstream answer, as received and decoded.
#[derive(Debug)]
pub(crate) struct Reply {
    pub(crate) bytes: Vec<u8>,
    pub(crate) message: Message,
}

/// Asks each server in order until one gives a usable answer.
///
/// A server that fails or refuses is skipped. If all of them do, the last
/// refusal is the answer. A name that does not exist is a usable answer.
pub(crate) async fn forward(
    query: &Query,
    bytes: &[u8],
    upstreams: impl IntoIterator<Item = Upstream>,
) -> Option<Reply> {
    let mut refusal = None;
    for upstream in upstreams {
        for server in &upstream.servers {
            let attempt = ask(query, bytes, *server, &upstream.interface);
            match timeout(ATTEMPT_TIMEOUT, attempt).await {
                Ok(Ok(reply)) if is_usable(&reply) => return Some(reply),
                Ok(Ok(reply)) => refusal = Some(reply),
                Ok(Err(error)) => debug!(%error, "a DNS server failed"),
                Err(_) => debug!("a DNS server did not answer in time"),
            }
        }
    }
    refusal
}

fn is_usable(reply: &Reply) -> bool {
    matches!(
        reply.message.metadata.response_code,
        ResponseCode::NoError | ResponseCode::NXDomain
    )
}

async fn ask(
    query: &Query,
    bytes: &[u8],
    server: SocketAddr,
    interface: &str,
) -> io::Result<Reply> {
    // A fresh id and source port for each attempt make answers hard to forge.
    let id: u16 = rand::random();
    let mut request = bytes.to_vec();
    request[..2].copy_from_slice(&id.to_be_bytes());
    let mut reply = ask_udp(query, &request, id, server, interface).await?;
    if reply.message.metadata.truncation {
        reply = ask_tcp(query, &request, id, server, interface).await?;
    }
    // The client expects its own id back.
    reply.bytes[..2].copy_from_slice(&bytes[..2]);
    Ok(reply)
}

async fn ask_udp(
    query: &Query,
    request: &[u8],
    id: u16,
    server: SocketAddr,
    interface: &str,
) -> io::Result<Reply> {
    let any = if server.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let socket = UdpSocket::bind(any).await?;
    socket.bind_device(Some(interface.as_bytes()))?;
    socket.connect(server).await?;
    socket.send(request).await?;
    let mut buf = vec![0; usize::from(u16::MAX)];
    loop {
        let len = socket.recv(&mut buf).await?;
        if let Some(reply) = decode(query, &buf[..len], id) {
            return Ok(reply);
        }
    }
}

async fn ask_tcp(
    query: &Query,
    request: &[u8],
    id: u16,
    server: SocketAddr,
    interface: &str,
) -> io::Result<Reply> {
    let socket = if server.is_ipv4() {
        TcpSocket::new_v4()
    } else {
        TcpSocket::new_v6()
    }?;
    socket.bind_device(Some(interface.as_bytes()))?;
    let mut stream = socket.connect(server).await?;
    let len = u16::try_from(request.len()).map_err(io::Error::other)?;
    stream
        .write_all(&[&len.to_be_bytes(), request].concat())
        .await?;
    let mut buf = vec![0; stream.read_u16().await?.into()];
    stream.read_exact(&mut buf).await?;
    decode(query, &buf, id).ok_or_else(|| io::Error::other("the answer does not match the query"))
}

fn decode(query: &Query, bytes: &[u8], id: u16) -> Option<Reply> {
    let message = Message::from_vec(bytes).ok()?;
    query.is_answered_by(&message, id).then(|| Reply {
        bytes: bytes.to_vec(),
        message,
    })
}
