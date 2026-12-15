//! The packet server, driven by a TCP/IP client over an in-memory link.

mod support;

use std::{
    collections::VecDeque,
    io,
    net::{IpAddr, Ipv4Addr},
    sync::Arc,
    time::Duration,
};

use async_trait::async_trait;
use hickory_proto::{op::Message, rr::RecordType};
use smoltcp::{
    iface::{Config, Interface, SocketHandle, SocketSet},
    phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken},
    socket::{tcp, udp},
    time::Instant,
    wire::{HardwareAddress, IpCidr},
};
use splitway_dns::{PacketIo, Responder, Route, serve};
use support::{FakePolicy, Server, Zone, address, query, txt};
use tokio::{
    sync::{Mutex, mpsc},
    task::JoinHandle,
    time::timeout,
};

const CLIENT: Ipv4Addr = Ipv4Addr::new(198, 18, 53, 1);
const SERVER: Ipv4Addr = Ipv4Addr::new(198, 18, 53, 2);

struct Link {
    tx: mpsc::UnboundedSender<Vec<u8>>,
    rx: Mutex<mpsc::UnboundedReceiver<Vec<u8>>>,
}

#[async_trait]
impl PacketIo for Link {
    async fn recv(&self, buf: &mut [u8]) -> io::Result<usize> {
        let packet = self
            .rx
            .lock()
            .await
            .recv()
            .await
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        buf[..packet.len()].copy_from_slice(&packet);
        Ok(packet.len())
    }

    async fn send(&self, packet: &[u8]) -> io::Result<()> {
        self.tx.send(packet.to_vec()).map_err(io::Error::other)
    }
}

#[derive(Default)]
struct Queue {
    rx: VecDeque<Vec<u8>>,
    tx: VecDeque<Vec<u8>>,
}

struct Rx(Vec<u8>);
struct Tx<'a>(&'a mut VecDeque<Vec<u8>>);

impl RxToken for Rx {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}

impl TxToken for Tx<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut packet = vec![0; len];
        let result = f(&mut packet);
        self.0.push_back(packet);
        result
    }
}

impl Device for Queue {
    type RxToken<'a> = Rx;
    type TxToken<'a> = Tx<'a>;

    fn receive(&mut self, _: Instant) -> Option<(Rx, Tx<'_>)> {
        Some((Rx(self.rx.pop_front()?), Tx(&mut self.tx)))
    }

    fn transmit(&mut self, _: Instant) -> Option<Tx<'_>> {
        Some(Tx(&mut self.tx))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut capabilities = DeviceCapabilities::default();
        capabilities.medium = Medium::Ip;
        capabilities.max_transmission_unit = 1500;
        capabilities
    }
}

struct Client {
    link: Link,
    queue: Queue,
    iface: Interface,
    sockets: SocketSet<'static>,
    next_port: u16,
    server: JoinHandle<io::Result<()>>,
}

impl Client {
    fn new(upstream: &Server) -> Self {
        let (to_server, from_client) = mpsc::unbounded_channel();
        let (to_client, from_server) = mpsc::unbounded_channel();
        let link = |tx, rx| Link {
            tx,
            rx: Mutex::new(rx),
        };
        let responder = Responder::new(FakePolicy::new(Route::Plain).physical(upstream));
        let server = tokio::spawn(serve(
            link(to_client, from_client),
            SERVER,
            Arc::new(responder),
        ));
        let mut queue = Queue::default();
        let mut iface =
            Interface::new(Config::new(HardwareAddress::Ip), &mut queue, Instant::now());
        iface.update_ip_addrs(|ips| ips.push(IpCidr::new(CLIENT.into(), 30)).unwrap());
        Self {
            link: link(to_server, from_server),
            queue,
            iface,
            sockets: SocketSet::new(vec![]),
            next_port: 40000,
            server,
        }
    }

    /// Moves packets until `done` returns a value.
    async fn until<T>(&mut self, mut done: impl FnMut(&mut SocketSet<'static>) -> Option<T>) -> T {
        let work = async {
            loop {
                self.iface
                    .poll(Instant::now(), &mut self.queue, &mut self.sockets);
                let result = done(&mut self.sockets);
                self.iface
                    .poll(Instant::now(), &mut self.queue, &mut self.sockets);
                while let Some(packet) = self.queue.tx.pop_front() {
                    self.link.send(&packet).await.unwrap();
                }
                if let Some(result) = result {
                    return result;
                }
                let mut buf = [0; 2000];
                if let Ok(len) = timeout(Duration::from_millis(10), self.link.recv(&mut buf)).await
                {
                    self.queue.rx.push_back(buf[..len.unwrap()].to_vec());
                }
            }
        };
        timeout(Duration::from_secs(10), work)
            .await
            .expect("the server went quiet")
    }

    async fn ask_udp(&mut self, query: &Message) -> Message {
        let buffer = || udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; 4], vec![0; 8192]);
        let mut socket = udp::Socket::new(buffer(), buffer());
        self.next_port += 1;
        socket.bind(self.next_port).unwrap();
        socket
            .send_slice(&query.to_vec().unwrap(), (SERVER, 53))
            .unwrap();
        let handle = self.sockets.add(socket);
        let answer = self
            .until(|s| {
                s.get_mut::<udp::Socket>(handle)
                    .recv()
                    .ok()
                    .map(|(data, _)| data.to_vec())
            })
            .await;
        self.sockets.remove(handle);
        Message::from_vec(&answer).unwrap()
    }

    fn connect(&mut self) -> SocketHandle {
        let buffer = || tcp::SocketBuffer::new(vec![0; 32768]);
        let mut socket = tcp::Socket::new(buffer(), buffer());
        self.next_port += 1;
        socket
            .connect(self.iface.context(), (SERVER, 53), self.next_port)
            .unwrap();
        self.sockets.add(socket)
    }

    async fn send_tcp(&mut self, handle: SocketHandle, bytes: &[u8]) {
        self.until(|s| s.get_mut::<tcp::Socket>(handle).may_send().then_some(()))
            .await;
        assert_eq!(
            self.sockets
                .get_mut::<tcp::Socket>(handle)
                .send_slice(bytes),
            Ok(bytes.len())
        );
    }

    async fn receive_tcp(&mut self, handle: SocketHandle, count: usize) -> Vec<Message> {
        let mut received = Vec::new();
        self.until(|s| {
            let socket = s.get_mut::<tcp::Socket>(handle);
            while socket.can_recv() {
                socket
                    .recv(|data| (data.len(), received.extend_from_slice(data)))
                    .unwrap();
            }
            let mut rest = &received[..];
            let mut messages = Vec::new();
            while let Some((len, tail)) = rest.split_first_chunk() {
                let (message, tail) = tail.split_at_checked(u16::from_be_bytes(*len).into())?;
                messages.push(Message::from_vec(message).unwrap());
                rest = tail;
            }
            (messages.len() == count).then_some(messages)
        })
        .await
    }
}

fn framed(query: &Message) -> Vec<u8> {
    let bytes = query.to_vec().unwrap();
    [
        &u16::try_from(bytes.len()).unwrap().to_be_bytes(),
        &bytes[..],
    ]
    .concat()
}

async fn upstream() -> Server {
    let zone = Zone::new()
        .with("a.example.com", address([192, 0, 2, 1]))
        .with("b.example.com", address([192, 0, 2, 2]))
        .with("big.example.com", txt(3000));
    Server::start(zone).await
}

fn ip(message: &Message) -> IpAddr {
    message.answers[0].data.ip_addr().unwrap()
}

#[tokio::test]
async fn serves_udp() {
    let upstream = upstream().await;
    let mut client = Client::new(&upstream);
    for (name, last) in [("a.example.com", 1), ("b.example.com", 2)] {
        let answer = client.ask_udp(&query(name, RecordType::A)).await;
        assert_eq!(ip(&answer), IpAddr::from([192, 0, 2, last]));
    }
    assert!(
        client
            .ask_udp(&query("big.example.com", RecordType::TXT))
            .await
            .metadata
            .truncation
    );
}

#[tokio::test]
async fn serves_tcp_with_several_queries_on_one_connection() {
    let upstream = upstream().await;
    let mut client = Client::new(&upstream);
    let handle = client.connect();
    let first = query("a.example.com", RecordType::A);
    let second = query("big.example.com", RecordType::TXT);
    let bytes = [framed(&first), framed(&second)].concat();
    // A frame split across segments, followed by a pipelined one.
    client.send_tcp(handle, &bytes[..7]).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    client.send_tcp(handle, &bytes[7..]).await;
    let mut answers = client.receive_tcp(handle, 2).await;
    answers.sort_by_key(|a| a.metadata.id == second.metadata.id);
    assert_eq!(ip(&answers[0]), IpAddr::from([192, 0, 2, 1]));
    assert!(answers[1].to_vec().unwrap().len() > 3000);

    client.sockets.get_mut::<tcp::Socket>(handle).close();
    client
        .until(|s| {
            let state = s.get::<tcp::Socket>(handle).state();
            matches!(state, tcp::State::Closed | tcp::State::TimeWait).then_some(())
        })
        .await;
}

#[tokio::test]
async fn a_burst_followed_by_a_half_close_is_answered_in_full() {
    let upstream = upstream().await;
    let mut client = Client::new(&upstream);
    let handle = client.connect();
    let burst = framed(&query("a.example.com", RecordType::A)).repeat(300);
    client.send_tcp(handle, &burst).await;
    client.sockets.get_mut::<tcp::Socket>(handle).close();
    assert_eq!(client.receive_tcp(handle, 300).await.len(), 300);
}

#[tokio::test]
async fn serves_more_clients_than_tcp_slots_over_time() {
    let upstream = upstream().await;
    let mut client = Client::new(&upstream);
    for _ in 0..40 {
        let handle = client.connect();
        client
            .send_tcp(handle, &framed(&query("a.example.com", RecordType::A)))
            .await;
        assert_eq!(client.receive_tcp(handle, 1).await.len(), 1);
        client.sockets.get_mut::<tcp::Socket>(handle).close();
        client
            .until(|s| (!s.get::<tcp::Socket>(handle).may_recv()).then_some(()))
            .await;
        client.sockets.remove(handle);
    }
}

#[tokio::test]
async fn idle_connections_are_closed() {
    let upstream = upstream().await;
    let mut client = Client::new(&upstream);
    let handle = client.connect();
    client
        .until(|s| s.get::<tcp::Socket>(handle).may_send().then_some(()))
        .await;
    tokio::time::sleep(Duration::from_secs(9)).await;
    client
        .until(|s| (!s.get::<tcp::Socket>(handle).may_recv()).then_some(()))
        .await;
}

#[tokio::test]
async fn garbage_packets_are_ignored() {
    let upstream = upstream().await;
    let mut client = Client::new(&upstream);
    let mut truncated_header = vec![0x45, 0, 0xff, 0xff];
    truncated_header.resize(20, 0);
    for packet in [
        vec![],
        vec![0],
        vec![0x60; 40],
        vec![0xff; 1500],
        truncated_header,
    ] {
        client.link.send(&packet).await.unwrap();
    }
    assert_eq!(
        client
            .ask_udp(&query("a.example.com", RecordType::A))
            .await
            .answers
            .len(),
        1
    );
}

#[tokio::test]
async fn a_failed_device_ends_the_server() {
    let upstream = upstream().await;
    let Client { link, server, .. } = Client::new(&upstream);
    drop(link);
    assert!(server.await.unwrap().is_err());
}
