//! A DNS server on raw IP packets.

use std::{collections::VecDeque, io, net::Ipv4Addr, sync::Arc, time::Duration};

use async_trait::async_trait;
use smoltcp::{
    iface::{Config, Interface, SocketHandle, SocketSet},
    phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken},
    socket::{
        tcp,
        udp::{self, UdpMetadata},
    },
    time::Instant,
    wire::{HardwareAddress, IpCidr},
};
use tokio::{task::JoinSet, time};
use tracing::debug;

use crate::{Policy, Responder, Transport};

const DNS_PORT: u16 = 53;
const MTU: usize = 1500;
const PREFIX: u8 = 30;
const MAX_IN_FLIGHT: usize = 256;
const UDP_BUFFER: usize = 256 * 1024;
const TCP_SLOTS: usize = 16;
const TCP_BUFFER: usize = 16 * 1024;
/// The largest TCP query, with its length.
const MAX_FRAME: usize = u16::MAX as usize + 2;
const TCP_IDLE: Duration = Duration::from_secs(10);
/// How often idle connections are looked at.
const TICK: Duration = Duration::from_secs(1);

/// A source and sink of IP packets.
#[async_trait]
pub trait PacketIo: Send + Sync {
    async fn recv(&self, buf: &mut [u8]) -> io::Result<usize>;
    async fn send(&self, packet: &[u8]) -> io::Result<()>;
}

struct Tun(tun_rs::AsyncDevice);

#[async_trait]
impl PacketIo for Tun {
    async fn recv(&self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.recv(buf).await
    }

    async fn send(&self, packet: &[u8]) -> io::Result<()> {
        self.0.send(packet).await.map(drop)
    }
}

/// Attaches to an existing tun device owned by this user, without changing it.
///
/// # Errors
/// The device does not exist, is in use or belongs to someone else.
pub fn open_tun(name: &str) -> io::Result<impl PacketIo + use<>> {
    tun_rs::DeviceBuilder::new()
        .name(name)
        .inherit_enable_state()
        .build_async()
        .map(Tun)
}

/// Packets waiting to enter or leave the TCP/IP stack.
#[derive(Default)]
struct Queue {
    incoming: VecDeque<Vec<u8>>,
    outgoing: VecDeque<Vec<u8>>,
}

struct Incoming(Vec<u8>);

struct Outgoing<'a>(&'a mut VecDeque<Vec<u8>>);

impl RxToken for Incoming {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}

impl TxToken for Outgoing<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut packet = vec![0; len];
        let result = f(&mut packet);
        self.0.push_back(packet);
        result
    }
}

impl Device for Queue {
    type RxToken<'a> = Incoming;
    type TxToken<'a> = Outgoing<'a>;

    fn receive(&mut self, _: Instant) -> Option<(Incoming, Outgoing<'_>)> {
        Some((
            Incoming(self.incoming.pop_front()?),
            Outgoing(&mut self.outgoing),
        ))
    }

    fn transmit(&mut self, _: Instant) -> Option<Outgoing<'_>> {
        Some(Outgoing(&mut self.outgoing))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut capabilities = DeviceCapabilities::default();
        capabilities.medium = Medium::Ip;
        capabilities.max_transmission_unit = MTU;
        capabilities
    }
}

/// Who asked, and so where the answer goes.
enum Asker {
    Udp(UdpMetadata),
    /// The slot, and which of its successive connections.
    Tcp(usize, u64),
}

type Answers = JoinSet<(Asker, Option<Vec<u8>>)>;

/// One place for a TCP connection, reused when the connection ends.
struct Slot {
    handle: SocketHandle,
    connection: u64,
    received: Vec<u8>,
    to_send: VecDeque<u8>,
    unanswered: usize,
    last_activity: time::Instant,
}

impl Slot {
    /// Takes the next whole query out of the received bytes.
    fn next_query(&mut self) -> Option<Vec<u8>> {
        let (len, rest) = self.received.split_first_chunk()?;
        let query = rest.get(..u16::from_be_bytes(*len).into())?.to_vec();
        self.received.drain(..len.len() + query.len());
        Some(query)
    }

    fn restart(&mut self, socket: &mut tcp::Socket) {
        self.connection += 1;
        self.received.clear();
        self.to_send.clear();
        self.unanswered = 0;
        // Listening on a fixed port fails only on an open socket, and this one is closed.
        let _ = socket.listen(DNS_PORT);
    }
}

struct Server<P> {
    responder: Arc<Responder<P>>,
    sockets: SocketSet<'static>,
    udp: SocketHandle,
    slots: Vec<Slot>,
    answers: Answers,
}

impl<P: Policy> Server<P> {
    fn new(responder: Arc<Responder<P>>) -> io::Result<Self> {
        let mut sockets = SocketSet::new(Vec::new());
        let buffer = || {
            let metadata = vec![udp::PacketMetadata::EMPTY; MAX_IN_FLIGHT];
            udp::PacketBuffer::new(metadata, vec![0; UDP_BUFFER])
        };
        let mut udp = udp::Socket::new(buffer(), buffer());
        udp.bind(DNS_PORT).map_err(io::Error::other)?;
        let udp = sockets.add(udp);
        let slots = (0..TCP_SLOTS).map(|_| {
            let buffer = || tcp::SocketBuffer::new(vec![0; TCP_BUFFER]);
            Slot {
                handle: sockets.add(tcp::Socket::new(buffer(), buffer())),
                connection: 0,
                received: Vec::new(),
                to_send: VecDeque::new(),
                unanswered: 0,
                last_activity: time::Instant::now(),
            }
        });
        let slots = slots.collect();
        Ok(Self {
            responder,
            sockets,
            udp,
            slots,
            answers: JoinSet::new(),
        })
    }

    fn spawn(&mut self, asker: Asker, query: Vec<u8>) {
        let via = match asker {
            Asker::Udp(_) => Transport::Udp,
            Asker::Tcp(..) => Transport::Tcp,
        };
        let responder = self.responder.clone();
        self.answers.spawn(async move {
            let answer = responder.answer(&query, via).await;
            (asker, answer)
        });
    }

    /// Takes new queries and moves TCP connections forward.
    fn advance(&mut self) {
        // What does not fit in flight waits in the socket's buffer.
        while self.answers.len() < MAX_IN_FLIGHT {
            let Ok((query, from)) = self.sockets.get_mut::<udp::Socket>(self.udp).recv() else {
                break;
            };
            let query = query.to_vec();
            self.spawn(Asker::Udp(from), query);
        }
        for index in 0..self.slots.len() {
            self.advance_tcp(index);
        }
    }

    fn advance_tcp(&mut self, index: usize) {
        let slot = &mut self.slots[index];
        let socket = self.sockets.get_mut::<tcp::Socket>(slot.handle);
        if !socket.is_open() {
            slot.restart(socket);
            return;
        }
        if !socket.is_active() {
            slot.last_activity = time::Instant::now();
            return;
        }
        // One whole query is enough to buffer; the rest waits in the socket.
        while socket.can_recv() && slot.received.len() < MAX_FRAME {
            let Ok(len) = socket.recv(|data| {
                slot.received.extend_from_slice(data);
                (data.len(), data.len())
            }) else {
                break;
            };
            slot.last_activity = time::Instant::now();
            if len == 0 {
                break;
            }
        }
        while socket.can_send() && !slot.to_send.is_empty() {
            let (bytes, _) = slot.to_send.as_slices();
            let Ok(sent) = socket.send_slice(bytes) else {
                break;
            };
            slot.to_send.drain(..sent);
            slot.last_activity = time::Instant::now();
        }
        let busy = slot.unanswered > 0 || !slot.to_send.is_empty();
        // Not the same as being unable to receive, which is also true mid-handshake.
        let client_finished = socket.state() == tcp::State::CloseWait;
        if !busy && client_finished && slot.received.is_empty() {
            // It has every answer too.
            socket.close();
        } else if slot.unanswered == 0 && slot.last_activity.elapsed() >= TCP_IDLE {
            socket.abort();
        }
        let mut queries = Vec::new();
        while self.answers.len() + queries.len() < MAX_IN_FLIGHT
            && let Some(query) = slot.next_query()
        {
            slot.unanswered += 1;
            queries.push(query);
        }
        let has_room = self.answers.len() + queries.len() < MAX_IN_FLIGHT;
        if has_room && client_finished && !socket.can_recv() {
            // What is left is part of a query that will never be whole.
            slot.received.clear();
        }
        let connection = slot.connection;
        for query in queries {
            self.spawn(Asker::Tcp(index, connection), query);
        }
    }

    fn deliver(&mut self, asker: &Asker, answer: Option<Vec<u8>>) {
        match *asker {
            Asker::Udp(to) => {
                if let Some(answer) = answer
                    && let Err(error) = self
                        .sockets
                        .get_mut::<udp::Socket>(self.udp)
                        .send_slice(&answer, to)
                {
                    debug!(%error, "an answer was dropped");
                }
            }
            Asker::Tcp(index, connection) => {
                let slot = &mut self.slots[index];
                if slot.connection != connection {
                    return;
                }
                slot.unanswered -= 1;
                slot.last_activity = time::Instant::now();
                if let Some(answer) = answer
                    && let Ok(len) = u16::try_from(answer.len())
                {
                    slot.to_send.extend(len.to_be_bytes());
                    slot.to_send.extend(answer);
                }
            }
        }
    }
}

/// Answers DNS over UDP and TCP on `address` until the device fails.
///
/// # Errors
/// Reading from or writing to the device failed.
pub async fn serve<P: Policy>(
    io: impl PacketIo,
    address: Ipv4Addr,
    responder: Arc<Responder<P>>,
) -> io::Result<()> {
    let mut queue = Queue::default();
    let mut config = Config::new(HardwareAddress::Ip);
    config.random_seed = rand::random();
    let mut iface = Interface::new(config, &mut queue, Instant::now());
    iface.update_ip_addrs(|ips| {
        // The list is empty and holds at least one address.
        let _ = ips.push(IpCidr::new(address.into(), PREFIX));
    });
    let mut server = Server::new(responder)?;
    let mut buf = vec![0; usize::from(u16::MAX)];
    loop {
        iface.poll(Instant::now(), &mut queue, &mut server.sockets);
        server.advance();
        iface.poll(Instant::now(), &mut queue, &mut server.sockets);
        while let Some(packet) = queue.outgoing.pop_front() {
            io.send(&packet).await?;
        }
        let delay = iface.poll_delay(Instant::now(), &server.sockets);
        let delay = delay.map_or(TICK, |d| Duration::from(d).min(TICK));
        tokio::select! {
            len = io.recv(&mut buf) => queue.incoming.push_back(buf[..len?].to_vec()),
            Some(done) = server.answers.join_next() => match done {
                Ok((asker, answer)) => server.deliver(&asker, answer),
                Err(error) => return Err(io::Error::other(error)),
            },
            () = time::sleep(delay) => {}
        }
    }
}
