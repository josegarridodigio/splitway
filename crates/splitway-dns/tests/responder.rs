//! The responder against real upstream servers on loopback.

mod support;

use std::{net::IpAddr, time::Duration};

use hickory_proto::{
    op::{Message, ResponseCode},
    rr::{RData, RecordType, rdata::CNAME},
};
use splitway_core::RuleId;
use splitway_dns::{Responder, Route, Transport, probe};
use support::{FakePolicy, Server, Zone, address, query, txt};
use tokio::time::Instant;

const RULE: RuleId = RuleId(7);

async fn ask(responder: &Responder<FakePolicy>, name: &str, kind: RecordType) -> Message {
    ask_via(responder, name, kind, Transport::Udp).await
}

async fn ask_via(
    r: &Responder<FakePolicy>,
    name: &str,
    kind: RecordType,
    via: Transport,
) -> Message {
    let query = query(name, kind);
    let answer = r
        .answer(&query.to_vec().unwrap(), via)
        .await
        .expect("an answer");
    let answer = Message::from_vec(&answer).unwrap();
    assert_eq!(answer.metadata.id, query.metadata.id);
    assert_eq!(answer.queries, query.queries);
    answer
}

fn ips(message: &Message) -> Vec<IpAddr> {
    message
        .answers
        .iter()
        .filter_map(|r| r.data.ip_addr())
        .collect()
}

fn vpn(server: &Server) -> Route {
    Route::Vpn {
        rule: RULE,
        upstream: Some(server.upstream()),
        has_ipv6: false,
    }
}

#[tokio::test]
async fn route_is_installed_before_the_answer() {
    let server = Server::start(Zone::new().with("a.example.com", address([203, 0, 113, 1]))).await;
    let policy = FakePolicy::new(vpn(&server)).routing_takes(Duration::from_millis(100));
    let log = policy.log();
    let start = Instant::now();
    let answer = ask(&Responder::new(policy), "a.example.com", RecordType::A).await;
    assert!(start.elapsed() >= Duration::from_millis(100));
    assert_eq!(ips(&answer), [IpAddr::from([203, 0, 113, 1])]);
    assert_eq!(
        log.routed(),
        [(RULE, [203, 0, 113, 1].into(), Duration::from_mins(1))]
    );
}

#[tokio::test]
async fn answers_after_500_ms_if_routing_stalls() {
    let server = Server::start(Zone::new().with("a.example.com", address([203, 0, 113, 1]))).await;
    let policy = FakePolicy::new(vpn(&server)).routing_takes(Duration::from_mins(1));
    let start = Instant::now();
    let answer = ask(&Responder::new(policy), "a.example.com", RecordType::A).await;
    assert!(
        (450..1500).contains(&start.elapsed().as_millis()),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(ips(&answer).len(), 1);
}

#[tokio::test]
async fn cname_chain_routes_final_addresses() {
    let alias = RData::CNAME(CNAME("edge.example.net.".parse().unwrap()));
    let zone = Zone::new().with("a.example.com", alias).with_owner(
        "a.example.com",
        "edge.example.net",
        address([203, 0, 113, 5]),
    );
    let server = Server::start(zone).await;
    let policy = FakePolicy::new(vpn(&server));
    let log = policy.log();
    let answer = ask(&Responder::new(policy), "a.example.com", RecordType::A).await;
    assert_eq!(answer.answers.len(), 2);
    assert_eq!(
        log.routed().iter().map(|r| (r.0, r.1)).collect::<Vec<_>>(),
        [(RULE, [203, 0, 113, 5].into())]
    );
}

#[tokio::test]
async fn aaaa_is_empty_without_vpn_ipv6() {
    let v6: IpAddr = "2001:db8::1".parse().unwrap();
    let server = Server::start(Zone::new().with("a.example.com", v6.into())).await;
    let answer = ask(
        &Responder::new(FakePolicy::new(vpn(&server))),
        "a.example.com",
        RecordType::AAAA,
    )
    .await;
    assert_eq!(answer.metadata.response_code, ResponseCode::NoError);
    assert_eq!(answer.answers, []);

    let route = Route::Vpn {
        rule: RULE,
        upstream: Some(server.upstream()),
        has_ipv6: true,
    };
    let policy = FakePolicy::new(route);
    let log = policy.log();
    let answer = ask(&Responder::new(policy), "a.example.com", RecordType::AAAA).await;
    assert_eq!(ips(&answer), [v6]);
    assert_eq!(log.routed().len(), 1);
}

#[tokio::test]
async fn https_and_svcb_are_empty_for_matches() {
    let server = Server::start(Zone::new()).await;
    let responder = Responder::new(FakePolicy::new(vpn(&server)));
    for kind in [RecordType::HTTPS, RecordType::SVCB] {
        let answer = ask(&responder, "a.example.com", kind).await;
        assert_eq!(answer.metadata.response_code, ResponseCode::NoError);
    }
    assert_eq!(server.queries(), 0);
}

#[tokio::test]
async fn unlisted_names_use_physical_servers() {
    let physical = Server::start(Zone::new().with("b.example.com", address([192, 0, 2, 8]))).await;
    let policy = FakePolicy::new(Route::Plain).physical(&physical);
    let log = policy.log();
    let answer = ask(&Responder::new(policy), "b.example.com", RecordType::A).await;
    assert_eq!(ips(&answer), [IpAddr::from([192, 0, 2, 8])]);
    assert_eq!(log.routed(), []);
}

#[tokio::test]
async fn vpn_server_timeout_falls_back() {
    let silent = Server::silent().await;
    let physical =
        Server::start(Zone::new().with("a.example.com", address([203, 0, 113, 1]))).await;
    let policy = FakePolicy::new(vpn(&silent)).physical(&physical);
    let log = policy.log();
    let start = Instant::now();
    let answer = ask(&Responder::new(policy), "a.example.com", RecordType::A).await;
    assert!(
        (1900..3500).contains(&start.elapsed().as_millis()),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(ips(&answer).len(), 1);
    // The rule still applies, whoever resolved the name.
    assert_eq!(log.routed().len(), 1);
}

#[tokio::test]
async fn refusing_server_is_skipped() {
    let refusing = Server::start(Zone::refusing()).await;
    let physical =
        Server::start(Zone::new().with("a.example.com", address([203, 0, 113, 1]))).await;
    let policy = FakePolicy::new(vpn(&refusing)).physical(&physical);
    let answer = ask(&Responder::new(policy), "a.example.com", RecordType::A).await;
    assert_eq!(ips(&answer).len(), 1);

    let policy = FakePolicy::new(vpn(&refusing));
    let answer = ask(&Responder::new(policy), "a.example.com", RecordType::A).await;
    assert_eq!(answer.metadata.response_code, ResponseCode::Refused);
}

#[tokio::test]
async fn missing_name_is_reported_as_such() {
    let server = Server::start(Zone::new()).await;
    let other = Server::start(Zone::new().with("a.example.com", address([192, 0, 2, 1]))).await;
    let policy = FakePolicy::new(vpn(&server)).physical(&other);
    let answer = ask(&Responder::new(policy), "a.example.com", RecordType::A).await;
    assert_eq!(answer.metadata.response_code, ResponseCode::NXDomain);
}

#[tokio::test]
async fn truncated_upstream_answer_is_fetched_over_tcp() {
    let server = Server::start(Zone::new().with("big.example.com", txt(3000))).await;
    let responder = Responder::new(FakePolicy::new(Route::Plain).physical(&server));
    let answer = ask_via(
        &responder,
        "big.example.com",
        RecordType::TXT,
        Transport::Tcp,
    )
    .await;
    assert!(!answer.metadata.truncation);
    assert_eq!(answer.answers.len(), 1);
    assert_eq!(server.tcp_queries(), 1);
}

#[tokio::test]
async fn large_answer_is_truncated_for_udp_and_whole_for_tcp() {
    let server = Server::start(Zone::new().with("big.example.com", txt(3000))).await;
    let responder = Responder::new(FakePolicy::new(Route::Plain).physical(&server));
    let query = query("big.example.com", RecordType::TXT).to_vec().unwrap();
    let udp = responder.answer(&query, Transport::Udp).await.unwrap();
    assert!(
        udp.len() <= 512,
        "a query without EDNS allows 512 bytes, got {}",
        udp.len()
    );
    assert!(Message::from_vec(&udp).unwrap().metadata.truncation);
    let tcp = responder.answer(&query, Transport::Tcp).await.unwrap();
    assert!(tcp.len() > 3000);
}

#[tokio::test]
async fn no_upstream_gives_servfail() {
    for route in [
        Route::Plain,
        Route::Vpn {
            rule: RULE,
            upstream: None,
            has_ipv6: false,
        },
    ] {
        let answer = ask(
            &Responder::new(FakePolicy::new(route)),
            "a.example.com",
            RecordType::A,
        )
        .await;
        assert_eq!(answer.metadata.response_code, ResponseCode::ServFail);
    }
}

#[tokio::test]
async fn malformed_query_is_dropped() {
    let responder = Responder::new(FakePolicy::new(Route::Plain));
    let valid = query("a.example.com", RecordType::A).to_vec().unwrap();
    let mut response = valid.clone();
    response[2] |= 0x80;
    for bytes in [&[][..], &[0; 5], &valid[..valid.len() - 3], &response] {
        assert_eq!(responder.answer(bytes, Transport::Udp).await, None);
    }
}

#[tokio::test]
async fn mismatched_reply_is_ignored() {
    let zone = Zone::new()
        .with("a.example.com", address([203, 0, 113, 1]))
        .sending_forgeries_first();
    let server = Server::start(zone).await;
    let responder = Responder::new(FakePolicy::new(vpn(&server)));
    let answer = ask(&responder, "a.example.com", RecordType::A).await;
    assert_eq!(ips(&answer), [IpAddr::from([203, 0, 113, 1])]);
}

#[tokio::test]
async fn probe_tells_a_live_server_from_a_silent_one() {
    assert!(probe(&Server::start(Zone::new()).await.upstream()).await);
    assert!(probe(&Server::start(Zone::refusing()).await.upstream()).await);
    assert!(!probe(&Server::silent().await.upstream()).await);
}

#[tokio::test]
async fn lookup_resolves_and_routes() {
    let server = Server::start(Zone::new().with("a.example.com", address([203, 0, 113, 1]))).await;
    let policy = FakePolicy::new(vpn(&server));
    let log = policy.log();
    let found = Responder::new(policy)
        .lookup(&"a.example.com".parse().unwrap())
        .await;
    assert_eq!(found, [IpAddr::from([203, 0, 113, 1])]);
    assert_eq!(log.routed().len(), 1);
}

#[tokio::test]
async fn with_all_traffic_every_name_uses_the_vpn_and_none_is_learned() {
    let server = Server::start(Zone::new().with("b.example.com", address([192, 0, 2, 8]))).await;
    let physical = Server::start(Zone::new()).await;
    let route = Route::All {
        upstream: Some(server.upstream()),
        has_ipv6: false,
    };
    let policy = FakePolicy::new(route).physical(&physical);
    let log = policy.log();
    let responder = Responder::new(policy);
    let answer = ask(&responder, "b.example.com", RecordType::A).await;
    assert_eq!(ips(&answer), [IpAddr::from([192, 0, 2, 8])]);
    // IPv6 would go around a VPN without it.
    for kind in [RecordType::AAAA, RecordType::HTTPS] {
        assert_eq!(ask(&responder, "b.example.com", kind).await.answers, []);
    }
    assert_eq!((server.queries(), physical.queries()), (1, 0));
    assert_eq!(log.routed(), []);
}

#[tokio::test]
async fn unlisted_names_keep_their_ipv6() {
    let v6: IpAddr = "2001:db8::1".parse().unwrap();
    let physical = Server::start(Zone::new().with("b.example.com", v6.into())).await;
    let responder = Responder::new(FakePolicy::new(Route::Plain).physical(&physical));
    assert_eq!(
        ips(&ask(&responder, "b.example.com", RecordType::AAAA).await),
        [v6]
    );
}

#[tokio::test]
async fn a_question_for_a_tailscale_name_asks_for_tailscale_and_waits() {
    let physical = Server::start(Zone::new().with("a.example.com", address([100, 64, 0, 9]))).await;
    let route = Route::Tailscale {
        rule: RULE,
        upstream: None,
    };
    let policy = FakePolicy::new(route)
        .physical(&physical)
        .routing_takes(Duration::from_millis(700));
    let log = policy.log();
    let responder = Responder::new(policy);
    let start = Instant::now();
    let answer = ask(&responder, "a.example.com", RecordType::A).await;
    // Longer than a VPN gets: Tailscale may have to start.
    assert!(
        start.elapsed() >= Duration::from_millis(1400),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(ips(&answer), [IpAddr::from([100, 64, 0, 9])]);
    assert_eq!(log.routed().len(), 1);
    assert_eq!(log.wanted(), [RULE]);
}

#[tokio::test]
async fn looking_a_name_up_by_itself_never_asks_for_tailscale() {
    let physical = Server::start(Zone::new().with("a.example.com", address([100, 64, 0, 9]))).await;
    let route = Route::Tailscale {
        rule: RULE,
        upstream: None,
    };
    let policy = FakePolicy::new(route).physical(&physical);
    let log = policy.log();
    let found = Responder::new(policy)
        .lookup(&"a.example.com".parse().unwrap())
        .await;
    assert_eq!(found, [IpAddr::from([100, 64, 0, 9])]);
    assert_eq!(log.wanted(), []);
}

#[tokio::test]
async fn a_stuck_tailscale_does_not_keep_the_answer() {
    let physical = Server::start(Zone::new().with("a.example.com", address([100, 64, 0, 9]))).await;
    let route = Route::Tailscale {
        rule: RULE,
        upstream: None,
    };
    let policy = FakePolicy::new(route)
        .physical(&physical)
        .routing_takes(Duration::from_mins(1));
    let start = Instant::now();
    let answer = ask(&Responder::new(policy), "a.example.com", RecordType::A).await;
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(ips(&answer).len(), 1);
}
