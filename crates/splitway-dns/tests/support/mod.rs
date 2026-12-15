//! Loopback DNS servers and a scripted policy.
#![allow(dead_code)] // Each test binary uses a part of this module.

use std::{
    net::{IpAddr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use hickory_proto::{
    op::{Message, MessageType, Query, ResponseCode},
    rr::{Name, RData, Record, RecordType, rdata::TXT},
};
use splitway_core::{DomainName, RuleId};
use splitway_dns::{Policy, Route, Upstream};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, UdpSocket},
};

pub fn name(text: &str) -> Name {
    format!("{text}.").parse().unwrap()
}

pub fn query(text: &str, kind: RecordType) -> Message {
    let mut message = Message::query();
    message.metadata.recursion_desired = true;
    message.add_query(Query::query(name(text), kind));
    message
}

pub fn address(octets: [u8; 4]) -> RData {
    IpAddr::from(octets).into()
}

pub fn txt(len: usize) -> RData {
    let chunks = std::iter::repeat_n(vec![b'x'; 250], len.div_ceil(250));
    RData::TXT(TXT::try_new(chunks).unwrap())
}

#[derive(Default)]
pub struct Zone {
    records: Vec<(Name, Record)>,
    refuse: bool,
    forge: bool,
}

impl Zone {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn refusing() -> Self {
        Self {
            refuse: true,
            ..Self::default()
        }
    }

    /// Adds a record returned when its own name is asked for.
    pub fn with(self, asked: &str, data: RData) -> Self {
        self.with_owner(asked, asked, data)
    }

    /// Adds a record for `owner`, returned when `asked` is asked for.
    pub fn with_owner(mut self, asked: &str, owner: &str, data: RData) -> Self {
        self.records
            .push((name(asked), Record::from_rdata(name(owner), 60, data)));
        self
    }

    /// Sends an answer with another id and one for another name before the real one.
    pub fn sending_forgeries_first(mut self) -> Self {
        self.forge = true;
        self
    }

    fn reply(&self, query: &Message) -> Message {
        let mut reply = query.clone();
        reply.metadata.message_type = MessageType::Response;
        reply.answers = self
            .records
            .iter()
            .filter(|(n, _)| *n == query.queries[0].name)
            .map(|(_, r)| r.clone())
            .collect();
        if self.refuse {
            reply.metadata.response_code = ResponseCode::Refused;
        } else if reply.answers.is_empty() {
            reply.metadata.response_code = ResponseCode::NXDomain;
        }
        reply
    }
}

pub struct Server {
    address: SocketAddr,
    udp: Arc<AtomicUsize>,
    tcp: Arc<AtomicUsize>,
}

impl Server {
    pub async fn start(zone: Zone) -> Self {
        let (server, socket, listener) = Self::bind().await;
        let zone = Arc::new(zone);
        let (z, count) = (zone.clone(), server.udp.clone());
        tokio::spawn(async move {
            let mut buf = [0; 4096];
            loop {
                let (len, peer) = socket.recv_from(&mut buf).await.unwrap();
                count.fetch_add(1, Ordering::SeqCst);
                let query = Message::from_vec(&buf[..len]).unwrap();
                let mut reply = z.reply(&query);
                if z.forge {
                    let mut forged = reply.clone();
                    forged.answers = vec![Record::from_rdata(
                        name("a.example.com"),
                        60,
                        address([192, 0, 2, 66]),
                    )];
                    forged.metadata.id = query.metadata.id.wrapping_add(1);
                    socket
                        .send_to(&forged.to_vec().unwrap(), peer)
                        .await
                        .unwrap();
                    forged.metadata.id = query.metadata.id;
                    forged.queries[0].set_name(name("other.example.com"));
                    socket
                        .send_to(&forged.to_vec().unwrap(), peer)
                        .await
                        .unwrap();
                    socket.send_to(b"junk", peer).await.unwrap();
                }
                if reply.to_vec().unwrap().len() > 512 {
                    reply.answers.clear();
                    reply.metadata.truncation = true;
                }
                socket
                    .send_to(&reply.to_vec().unwrap(), peer)
                    .await
                    .unwrap();
            }
        });
        let count = server.tcp.clone();
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                count.fetch_add(1, Ordering::SeqCst);
                let mut query = vec![0; stream.read_u16().await.unwrap().into()];
                stream.read_exact(&mut query).await.unwrap();
                let reply = zone
                    .reply(&Message::from_vec(&query).unwrap())
                    .to_vec()
                    .unwrap();
                stream
                    .write_u16(reply.len().try_into().unwrap())
                    .await
                    .unwrap();
                stream.write_all(&reply).await.unwrap();
            }
        });
        server
    }

    /// A server that never answers.
    pub async fn silent() -> Self {
        let (server, socket, listener) = Self::bind().await;
        tokio::spawn(async move {
            let _keep = (socket, listener);
            std::future::pending::<()>().await;
        });
        server
    }

    async fn bind() -> (Self, UdpSocket, TcpListener) {
        loop {
            let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            let address = socket.local_addr().unwrap();
            if let Ok(listener) = TcpListener::bind(address).await {
                return (
                    Self {
                        address,
                        udp: Arc::default(),
                        tcp: Arc::default(),
                    },
                    socket,
                    listener,
                );
            }
        }
    }

    pub fn upstream(&self) -> Upstream {
        Upstream {
            servers: vec![self.address],
            interface: "lo".into(),
        }
    }

    pub fn queries(&self) -> usize {
        self.udp.load(Ordering::SeqCst)
    }

    pub fn tcp_queries(&self) -> usize {
        self.tcp.load(Ordering::SeqCst)
    }
}

type Routed = (RuleId, IpAddr, Duration);

#[derive(Clone, Default)]
pub struct Log(Arc<Mutex<Vec<Routed>>>, Arc<Mutex<Vec<RuleId>>>);

impl Log {
    pub fn routed(&self) -> Vec<Routed> {
        self.0.lock().unwrap().clone()
    }

    /// The rules somebody asked Tailscale for.
    pub fn wanted(&self) -> Vec<RuleId> {
        self.1.lock().unwrap().clone()
    }
}

pub struct FakePolicy {
    route: Route,
    physical: Option<Upstream>,
    delay: Duration,
    log: Log,
}

impl FakePolicy {
    pub fn new(route: Route) -> Self {
        Self {
            route,
            physical: None,
            delay: Duration::ZERO,
            log: Log::default(),
        }
    }

    pub fn physical(mut self, server: &Server) -> Self {
        self.physical = Some(server.upstream());
        self
    }

    pub fn routing_takes(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    pub fn log(&self) -> Log {
        self.log.clone()
    }
}

#[async_trait]
impl Policy for FakePolicy {
    fn classify(&self, _: &DomainName) -> Route {
        self.route.clone()
    }

    fn physical(&self) -> Option<Upstream> {
        self.physical.clone()
    }

    async fn wanted(&self, rule: RuleId) {
        self.log.1.lock().unwrap().push(rule);
        tokio::time::sleep(self.delay).await;
    }

    async fn learned(&self, rule: RuleId, addresses: &[(IpAddr, Duration)]) {
        tokio::time::sleep(self.delay).await;
        self.log
            .0
            .lock()
            .unwrap()
            .extend(addresses.iter().map(|(ip, ttl)| (rule, *ip, *ttl)));
    }
}
