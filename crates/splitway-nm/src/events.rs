//! What NetworkManager announces.
//!
//! Its signals and its answers share one connection, and a signal that nobody
//! takes stops everything behind it. One VPN that connects brings hundreds. So
//! a task takes them at once, always, however long the caller is busy.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use futures_util::{
    StreamExt,
    stream::{self, BoxStream},
};
use splitway_core::VpnId;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use zbus::{MatchRule, Message, MessageStream, message};

use crate::{
    ConnectionId, FailReason, NetworkManager, NmError, NmEvent,
    bus::{NM, ROOT, Section},
    client::{ACTIVE, IP4, IP6},
};

/// A signal that matters, with what is needed of it.
#[derive(Debug)]
enum Signal {
    Owner {
        present: bool,
    },
    Vpn {
        path: String,
        state: u32,
        reason: u32,
    },
    Network,
}

impl Signal {
    fn read(message: &Message) -> Option<Self> {
        let header = message.header();
        let body = message.body();
        match header.member()?.as_str() {
            "NameOwnerChanged" => {
                let (_, _, new): (String, String, String) = body.deserialize().ok()?;
                Some(Self::Owner {
                    present: !new.is_empty(),
                })
            }
            "VpnStateChanged" => {
                let (state, reason) = body.deserialize().ok()?;
                let path = header.path()?.to_string();
                Some(Self::Vpn {
                    path,
                    state,
                    reason,
                })
            }
            "PropertiesChanged" => {
                let (interface, values, _): (String, Section, Vec<String>) =
                    body.deserialize().ok()?;
                let relevant = match interface.as_str() {
                    NM => ["ActiveConnections", "PrimaryConnection", "Devices"]
                        .iter()
                        .any(|name| values.contains_key(*name)),
                    IP4 | IP6 => true,
                    ACTIVE => values.contains_key("State"),
                    _ => false,
                };
                relevant.then_some(Self::Network)
            }
            _ => None,
        }
    }
}

pub(crate) async fn follow(nm: &NetworkManager) -> Result<BoxStream<'static, NmEvent>, NmError> {
    let signals = || MatchRule::builder().msg_type(message::Type::Signal);
    let changes = signals().sender(NM).path_namespace(ROOT).build()?;
    let owners = signals()
        .sender("org.freedesktop.DBus")
        .interface("org.freedesktop.DBus")
        .member("NameOwnerChanged")
        .add_arg(NM)
        .build()?;
    let subscribe = |rule| MessageStream::for_match_rule(rule, nm.connection(), None);
    let messages = stream::select(subscribe(changes).await?, subscribe(owners).await?);

    let (read, unread) = unbounded_channel();
    tokio::spawn(take(messages, read));
    // After subscribing, so that nothing ends unseen in between.
    let known = nm.active_ids().await?;
    let (events, ready) = unbounded_channel();
    // Set while a "something changed" waits: one says as much as a hundred.
    let waiting = Arc::new(AtomicBool::new(false));
    tokio::spawn(translate(
        nm.clone(),
        known,
        unread,
        events,
        waiting.clone(),
    ));
    let next = stream::unfold((ready, waiting), |(mut ready, waiting)| async {
        let event = ready.recv().await?;
        if event == NmEvent::NetworkChanged {
            waiting.store(false, Ordering::Release);
        }
        Some((event, (ready, waiting)))
    });
    Ok(next.boxed())
}

/// Never waits for anything but the next message.
async fn take(
    mut messages: impl futures_util::Stream<Item = zbus::Result<Message>> + Unpin,
    read: UnboundedSender<Signal>,
) {
    loop {
        tokio::select! {
            () = read.closed() => return,
            message = messages.next() => match message {
                None => return,
                Some(Err(_)) => {}
                Some(Ok(message)) => {
                    if let Some(signal) = Signal::read(&message) {
                        let _ = read.send(signal);
                    }
                }
            }
        }
    }
}

/// Finds out what each signal is about, which can take a question. `known`
/// remembers which VPN each object is, since the object can be gone when the
/// signal about its end is read.
async fn translate(
    nm: NetworkManager,
    mut known: HashMap<String, VpnId>,
    mut unread: tokio::sync::mpsc::UnboundedReceiver<Signal>,
    events: UnboundedSender<NmEvent>,
    waiting: Arc<AtomicBool>,
) {
    loop {
        let signal = tokio::select! {
            () = events.closed() => return,
            signal = unread.recv() => signal,
        };
        let event = match signal {
            None => return,
            Some(Signal::Network) => {
                if waiting.swap(true, Ordering::AcqRel) {
                    continue;
                }
                NmEvent::NetworkChanged
            }
            Some(Signal::Owner { present }) => {
                known = nm.active_ids().await.unwrap_or_default();
                if !present {
                    continue;
                }
                NmEvent::Restarted
            }
            Some(Signal::Vpn {
                path,
                state,
                reason,
            }) => {
                let connection = ConnectionId(path.clone());
                let vpn = match known.get(&path) {
                    Some(vpn) => vpn.clone(),
                    None => match nm.active_id(&path).await {
                        Ok(Some(vpn)) => known.entry(path).or_insert(vpn).clone(),
                        _ => continue,
                    },
                };
                match (state, reason) {
                    (6, 9 | 10) => NmEvent::VpnFailed(vpn, FailReason::Credentials),
                    (6, _) => NmEvent::VpnFailed(vpn, FailReason::Other(reason)),
                    (7, _) => NmEvent::VpnStopped {
                        vpn,
                        connection,
                        by_user: reason == 2,
                    },
                    _ => NmEvent::VpnChanged(vpn),
                }
            }
        };
        let _ = events.send(event);
    }
}
