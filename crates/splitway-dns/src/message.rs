//! Reading and building DNS messages.

use std::{net::IpAddr, time::Duration};

use hickory_proto::{
    op::{Message, MessageType, OpCode, ResponseCode},
    rr::RecordType,
};
use splitway_core::DomainName;

/// The largest UDP answer that fits the device without fragments.
const MAX_UDP_PAYLOAD: u16 = 1472;

/// A well-formed query with exactly one question.
#[derive(Debug)]
pub(crate) struct Query(Message);

impl Query {
    pub(crate) fn parse(bytes: &[u8]) -> Option<Self> {
        let message = Message::from_vec(bytes).ok()?;
        let valid = message.metadata.message_type == MessageType::Query
            && message.metadata.op_code == OpCode::Query
            && message.queries.len() == 1;
        valid.then_some(Self(message))
    }

    /// The name asked for, unless no rule could ever match it.
    pub(crate) fn name(&self) -> Option<DomainName> {
        self.0.queries[0].name().to_ascii().parse().ok()
    }

    pub(crate) fn kind(&self) -> RecordType {
        self.0.queries[0].query_type()
    }

    /// An answer without records.
    pub(crate) fn empty_reply(&self, code: ResponseCode) -> Option<Vec<u8>> {
        let mut reply = Message::response(self.0.metadata.id, OpCode::Query);
        reply.metadata.recursion_desired = self.0.metadata.recursion_desired;
        reply.metadata.recursion_available = true;
        reply.metadata.response_code = code;
        reply.add_query(self.0.queries[0].clone());
        reply.to_vec().ok()
    }

    /// Whether `reply` answers this query, sent upstream with `id`.
    pub(crate) fn is_answered_by(&self, reply: &Message, id: u16) -> bool {
        reply.metadata.message_type == MessageType::Response
            && reply.metadata.id == id
            && reply.queries == self.0.queries
    }

    /// Shortens an answer the client could not receive over UDP, so that it
    /// asks again over TCP.
    pub(crate) fn fit_udp(&self, reply: Vec<u8>) -> Option<Vec<u8>> {
        let limit = self.0.max_payload().clamp(512, MAX_UDP_PAYLOAD);
        if reply.len() <= limit.into() {
            return Some(reply);
        }
        Message::from_vec(&reply).ok()?.truncate().to_vec().ok()
    }
}

/// Every address in the answer section, at the end of aliases too.
pub(crate) fn addresses(reply: &Message) -> Vec<(IpAddr, Duration)> {
    let records = reply.answers.iter();
    records
        .filter_map(|r| Some((r.data.ip_addr()?, Duration::from_secs(r.ttl.into()))))
        .collect()
}

/// A query for the IPv4 addresses of a name.
pub(crate) fn address_query(name: &DomainName) -> Option<Vec<u8>> {
    let mut message = Message::query();
    message.metadata.recursion_desired = true;
    let name = format!("{name}.").parse().ok()?;
    message.add_query(hickory_proto::op::Query::query(name, RecordType::A));
    message.to_vec().ok()
}
