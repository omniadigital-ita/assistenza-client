//! Prototype of the OmniaRemote "automatic technician".
//!
//! Connects to one phone through our server exactly as the technician client does (rendezvous
//! key exchange, API token, relay, peer handshake), asks to log in without a password so the
//! phone shows «Accetta», waits for the customer's tap, counts the screen frames that arrive,
//! sends a fixed click and a fixed text, and disconnects. It never stores or forwards frames.
//!
//! It asks for the phone's guided demonstration with the code that page shows (ID-CODE): the
//! phone refuses the connection unless that page is open with that code, and once the user taps
//! Accept the session can only ask the page to press its button and fill its field (no
//! coordinates, no text from here).
//!
//! Configuration (environment): DEMO_CODE ("<id>-<code>" as shown on the phone), OMNIA_BOT_TOKEN,
//! RS_HOST (default remote.omniadigital.it), RS_KEY (server public key), BOT_NAME, TIMEOUT_SECS.

use anyhow::{anyhow, bail, Context, Result};
use base::message_proto::*;
use hbb_common::{
    protobuf::Message as _,
    rendezvous_proto::*,
    socket_client::connect_tcp,
    sodiumoxide::crypto::{box_, secretbox, sign},
    tcp::KxTranscript,
    timeout,
    tokio,
    Stream,
};
use std::time::{Duration, Instant};

const RENDEZVOUS_PORT: u16 = 21116;
const RELAY_PORT: u16 = 21117;
const CONNECT_TIMEOUT: u64 = 18_000;
const READ_TIMEOUT: u64 = 18_000;
const VERSION: &str = "1.5.3";

fn env(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_owned())
}

fn get_pk(pk: &[u8]) -> Option<[u8; 32]> {
    pk.try_into().ok()
}

fn get_rs_pk(key: &str) -> Option<sign::PublicKey> {
    hbb_common::base64::decode(key).ok().and_then(|pk| get_pk(&pk)).map(sign::PublicKey)
}

fn create_symmetric_key_msg(their_pk_b: [u8; 32]) -> (hbb_common::bytes::Bytes, hbb_common::bytes::Bytes, secretbox::Key) {
    let their_pk_b = box_::PublicKey(their_pk_b);
    let (our_pk_b, out_sk_b) = box_::gen_keypair();
    let key = secretbox::gen_key();
    let nonce = box_::Nonce([0u8; box_::NONCEBYTES]);
    let sealed_key = box_::seal(&key.0, &nonce, &their_pk_b, &out_sk_b);
    (Vec::from(our_pk_b.0).into(), sealed_key.into(), key)
}

/// The server's key exchange; unlike the client's tolerant path, anything else is an error, so
/// the token never travels in the clear.
async fn secure_tcp_required(conn: &mut Stream, key: &str) -> Result<()> {
    let rs_pk = get_rs_pk(key).ok_or_else(|| anyhow!("invalid server key"))?;
    let bytes = timeout(READ_TIMEOUT, conn.next())
        .await?
        .ok_or_else(|| anyhow!("server closed before the key exchange"))??;
    let msg_in = RendezvousMessage::parse_from_bytes(&bytes)?;
    let Some(rendezvous_message::Union::KeyExchange(ex)) = msg_in.union else {
        bail!("the rendezvous server did not start the key exchange");
    };
    if ex.keys.len() != 1 {
        bail!("invalid key exchange message");
    }
    let their_pk_b = sign::verify(&ex.keys[0], &rs_pk).map_err(|_| anyhow!("key exchange signature mismatch"))?;
    let their_pk_b = get_pk(&their_pk_b).context("wrong public key length in key exchange")?;
    if their_pk_b[31] & 0x80 != 0 || !ex.signed_params.is_empty() {
        let params = sign::verify(&ex.signed_params, &rs_pk)
            .ok()
            .and_then(|signed| {
                let params = signed.strip_prefix(hbb_common::tcp::KX_PARAMS_DOMAIN)?;
                KxParams::parse_from_bytes(params).ok()
            })
            .ok_or_else(|| anyhow!("missing or invalid signed key exchange parameters"))?;
        if params.pk[..] != their_pk_b[..] || params.version != ex.version {
            bail!("key exchange version or public key does not match its signature");
        }
    }
    let (asymmetric_value, symmetric_value, sym) = create_symmetric_key_msg(their_pk_b);
    let picked = hbb_common::tcp::kx_version_for(ex.version);
    let mut msg_out = RendezvousMessage::new();
    msg_out.set_key_exchange(KeyExchange {
        keys: vec![asymmetric_value.clone(), symmetric_value],
        version: picked,
        ..Default::default()
    });
    timeout(CONNECT_TIMEOUT, conn.send(&msg_out)).await??;
    conn.set_negotiated_key(
        sym,
        true,
        &KxTranscript { initiator_pk: &asymmetric_value, responder_pk: &their_pk_b, advertised: ex.version, picked },
    )?;
    Ok(())
}

async fn next_rendezvous(conn: &mut Stream, ms: u64) -> Option<RendezvousMessage> {
    for _ in 0..2 {
        let Some(Ok(bytes)) = conn.next_timeout(ms).await else { break };
        let Ok(msg) = RendezvousMessage::parse_from_bytes(&bytes) else { break };
        if matches!(msg.union, Some(rendezvous_message::Union::KeyExchange(_))) {
            continue;
        }
        return Some(msg);
    }
    None
}

fn with_port(host: &str, port: u16) -> String {
    if host.contains(':') { host.to_owned() } else { format!("{host}:{port}") }
}

/// Asks hbbs for the peer, always through the relay. Returns the relay stream and the peer's
/// identity blob signed by the server.
async fn reach_peer(rs: &str, key: &str, token: &str, peer: &str) -> Result<(Stream, Vec<u8>)> {
    let mut socket = connect_tcp(&*with_port(rs, RENDEZVOUS_PORT), CONNECT_TIMEOUT).await?;
    secure_tcp_required(&mut socket, key).await?;
    let mut msg_out = RendezvousMessage::new();
    msg_out.set_punch_hole_request(PunchHoleRequest {
        id: peer.to_owned(),
        token: token.to_owned(),
        nat_type: NatType::SYMMETRIC.into(),
        licence_key: key.to_owned(),
        conn_type: ConnType::DEFAULT_CONN.into(),
        version: VERSION.to_owned(),
        force_relay: true,
        ..Default::default()
    });
    for attempt in 1..=3u64 {
        socket.send(&msg_out).await?;
        let deadline = Instant::now() + Duration::from_millis(attempt * 3000);
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            let Some(msg) = next_rendezvous(&mut socket, left.as_millis().max(1) as u64).await else { break };
            match msg.union {
                Some(rendezvous_message::Union::PunchHoleResponse(ph)) => {
                    if ph.socket_addr.is_empty() {
                        if !ph.other_failure.is_empty() {
                            bail!("refused by the server: {}", ph.other_failure);
                        }
                        bail!("punch failure: {:?}", ph.failure);
                    }
                    let relay = if ph.relay_server.is_empty() { rs.to_owned() } else { ph.relay_server.clone() };
                    let pk = ph.pk.to_vec();
                    let conn = request_relay(rs, key, token, peer, &relay, !pk.is_empty()).await?;
                    return Ok((conn, pk));
                }
                Some(rendezvous_message::Union::RelayResponse(rr)) => {
                    if !rr.refuse_reason.is_empty() {
                        bail!("refused by the server: {}", rr.refuse_reason);
                    }
                    let pk = rr.pk().to_vec();
                    let relay = if rr.relay_server.is_empty() { rs.to_owned() } else { rr.relay_server.clone() };
                    let conn = create_relay(&relay, key, peer, rr.uuid).await?;
                    return Ok((conn, pk));
                }
                _ => {}
            }
        }
    }
    bail!("no answer from the server for {peer}")
}

async fn request_relay(rs: &str, key: &str, token: &str, peer: &str, relay: &str, secure: bool) -> Result<Stream> {
    let mut socket = connect_tcp(&*with_port(rs, RENDEZVOUS_PORT), CONNECT_TIMEOUT).await?;
    secure_tcp_required(&mut socket, key).await?;
    let uuid = uuid::Uuid::new_v4().to_string();
    let mut msg_out = RendezvousMessage::new();
    msg_out.set_request_relay(RequestRelay {
        id: peer.to_owned(),
        token: token.to_owned(),
        uuid: uuid.clone(),
        relay_server: relay.to_owned(),
        secure,
        ..Default::default()
    });
    socket.send(&msg_out).await?;
    match next_rendezvous(&mut socket, CONNECT_TIMEOUT).await.and_then(|m| m.union) {
        Some(rendezvous_message::Union::RelayResponse(rs)) if rs.refuse_reason.is_empty() => {}
        Some(rendezvous_message::Union::RelayResponse(rs)) => bail!("relay refused: {}", rs.refuse_reason),
        _ => bail!("no relay response"),
    }
    create_relay(relay, key, peer, uuid).await
}

async fn create_relay(relay: &str, key: &str, peer: &str, uuid: String) -> Result<Stream> {
    if uuid.is_empty() || uuid.len() > 128 || !uuid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        bail!("invalid relay uuid");
    }
    let mut conn = connect_tcp(&*with_port(relay, RELAY_PORT), CONNECT_TIMEOUT).await.context("relay connect")?;
    let mut msg_out = RendezvousMessage::new();
    msg_out.set_request_relay(RequestRelay {
        licence_key: key.to_owned(),
        id: peer.to_owned(),
        uuid,
        conn_type: ConnType::DEFAULT_CONN.into(),
        ..Default::default()
    });
    conn.send(&msg_out).await?;
    Ok(conn)
}

/// End-to-end key with the phone. Unlike the technician client this refuses to go on without a
/// verified identity: the bot never runs a session in the clear.
async fn secure_connection(peer: &str, signed_id_pk: &[u8], key: &str, conn: &mut Stream) -> Result<()> {
    let rs_pk = get_rs_pk(key).ok_or_else(|| anyhow!("invalid server key"))?;
    let signed = sign::verify(signed_id_pk, &rs_pk).map_err(|_| anyhow!("peer identity not signed by our server"))?;
    let idpk = IdPk::parse_from_bytes(&signed)?;
    if idpk.id != peer {
        bail!("peer identity is for another id");
    }
    let sign_pk = sign::PublicKey(get_pk(&idpk.pk).context("peer key length")?);
    let bytes = timeout(READ_TIMEOUT, conn.next()).await?.ok_or_else(|| anyhow!("reset by the peer"))??;
    let msg_in = Message::parse_from_bytes(&bytes)?;
    let Some(message::Union::SignedId(si)) = msg_in.union else { bail!("handshake: unexpected message") };
    let inner = IdPk::parse_from_bytes(&sign::verify(&si.id, &sign_pk).map_err(|_| anyhow!("handshake signature mismatch"))?)?;
    if inner.id != peer {
        bail!("handshake id mismatch");
    }
    let their_pk_b = get_pk(&inner.pk).context("handshake key length")?;
    let (asymmetric_value, symmetric_value, sym) = create_symmetric_key_msg(their_pk_b);
    let picked = hbb_common::tcp::kx_version_for(inner.kx_version);
    let mut msg_out = Message::new();
    msg_out.set_public_key(PublicKey {
        asymmetric_value: asymmetric_value.clone(),
        symmetric_value,
        kx_version: picked,
        ..Default::default()
    });
    timeout(CONNECT_TIMEOUT, conn.send(&msg_out)).await??;
    conn.set_negotiated_key(
        sym,
        true,
        &KxTranscript { initiator_pk: &asymmetric_value, responder_pk: &their_pk_b, advertised: inner.kx_version, picked },
    )?;
    Ok(())
}

fn demo_action(action: &str) -> Message {
    let mut m = Message::new();
    m.set_omnia_demo(OmniaDemo { action: action.to_owned(), ..Default::default() });
    m
}

/// Why a run failed, as the API's REASONS list names it: all the website ever shows.
#[derive(Debug)]
struct Failure(&'static str, String);

fn fail<T>(reason: &'static str, e: impl std::fmt::Display) -> std::result::Result<T, Failure> {
    Err(Failure(reason, e.to_string()))
}

struct Run<'a> {
    rs: &'a str,
    key: &'a str,
    name: &'a str,
    limit: Duration,
}

impl Run<'_> {
    /// One guided demonstration: `demo` is "<id>-<code>" as the phone shows it.
    async fn demo(&self, demo: &str, token: &str, report: &(dyn Fn(&str) + Sync)) -> std::result::Result<(), Failure> {
        let demo = demo.replace([' ', '\u{a0}'], "");
        let Some((peer, code)) = demo.split_once('-') else { return fail("error", "bad code") };
        if !peer.chars().all(|c| c.is_ascii_digit()) || code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
            return fail("error", "bad code");
        }
        let started = Instant::now();
        let (mut conn, signed_id_pk) = match reach_peer(self.rs, self.key, token, peer).await {
            Ok(v) => v,
            Err(e) => {
                let s = e.to_string();
                let reason = if s.contains("offline") || s.contains("does not exist") || s.contains("ID_NOT_EXIST") || s.contains("OFFLINE") {
                    "offline"
                } else if s.contains("refused") {
                    "refused"
                } else {
                    "error"
                };
                return fail(reason, s);
            }
        };
        log::info!("step: relay connected");
        if let Err(e) = secure_connection(peer, &signed_id_pk, self.key, &mut conn).await {
            return fail("error", e);
        }
        log::info!("step: end-to-end encrypted");

        let mut login_sent = false;
        let mut frames = 0u64;
        // 0 waiting for frames, 1 tap sent, 2 type sent
        let mut step = 0;
        // Shown under the name in the phone's request.
        let my_id = "prova-automatica".to_owned();
        loop {
            if started.elapsed() > self.limit {
                return fail("timeout", format!("time limit (step {step}, frames {frames})"));
            }
            // next_timeout() answers None both on timeout and when the phone closed the
            // connection: tell them apart, so a closed connection ends the run at once.
            let res = match tokio::time::timeout(Duration::from_secs(5), conn.next()).await {
                Err(_) => continue,
                Ok(Some(res)) => res,
                Ok(None) => {
                    let reason = if login_sent && step == 0 && frames == 0 { "declined" } else { "error" };
                    return fail(reason, "connection closed by the phone");
                }
            };
            let bytes = match res {
                Ok(b) => b,
                Err(e) => return fail(if login_sent && step == 0 && frames == 0 { "declined" } else { "error" }, format!("connection lost: {e}")),
            };
            let Ok(msg) = Message::parse_from_bytes(&bytes) else { continue };
            match msg.union {
                Some(message::Union::Hash(h)) if !login_sent => {
                    // No login (so no request on screen) unless the phone has the demo page open.
                    if !h.omnia_demo_open {
                        return fail("not_open", "the phone has no guided demonstration page open");
                    }
                    let mut out = Message::new();
                    out.set_login_request(LoginRequest {
                        username: peer.to_owned(),
                        my_id: my_id.clone(),
                        my_name: self.name.to_owned(),
                        my_platform: "Linux".to_owned(),
                        version: VERSION.to_owned(),
                        session_id: rand_session(),
                        omnia_demo: code.to_owned(),
                        ..Default::default()
                    });
                    if let Err(e) = conn.send(&out).await {
                        return fail("error", e);
                    }
                    login_sent = true;
                }
                Some(message::Union::LoginResponse(lr)) => match lr.union {
                    Some(login_response::Union::Error(e)) if e == "No Password Access" => {
                        log::info!("step: the phone is asking the user");
                        report("waiting_accept");
                    }
                    Some(login_response::Union::Error(e)) if e.contains("prova guidata") => return fail("not_open", e),
                    Some(login_response::Union::Error(e)) => return fail("declined", e),
                    Some(login_response::Union::PeerInfo(pi)) => {
                        log::info!("step: accepted ({} {})", pi.platform, pi.version);
                        report("accepted");
                    }
                    _ => {}
                },
                Some(message::Union::VideoFrame(_)) => {
                    frames += 1;
                    if frames == 1 {
                        log::info!("step: first screen frame received");
                    }
                    if frames == 30 && step == 0 {
                        if let Err(e) = conn.send(&demo_action("tap")).await {
                            return fail("error", e);
                        }
                        step = 1;
                    }
                }
                Some(message::Union::OmniaDemo(d)) => {
                    if d.result != "ok" {
                        // Only "the page is not there" means not_open: anything else that goes wrong
                        // while acting on the page is a plain error, not the reviewer's mistake.
                        let r = d.result.as_str();
                        let reason = if r.contains("control permission") {
                            "no_control"
                        } else if r == "demo page not in front" || r == "demo control not found" || r == "no active window" {
                            "not_open"
                        } else {
                            "error"
                        };
                        return fail(reason, format!("{:?}: {}", d.action, d.result));
                    }
                    match (step, d.action.as_str()) {
                        (1, "tap") => {
                            log::info!("step: demo button pressed");
                            report("button");
                            if let Err(e) = conn.send(&demo_action("type")).await {
                                return fail("error", e);
                            }
                            step = 2;
                        }
                        (2, "type") => {
                            log::info!("step: demo field filled, {frames} frames received, disconnecting");
                            report("field");
                            let mut out = Message::new();
                            let mut misc = Misc::new();
                            misc.set_close_reason("Prova guidata completata".to_owned());
                            out.set_misc(misc);
                            let _ = conn.send(&out).await;
                            return Ok(());
                        }
                        _ => {}
                    }
                }
                Some(message::Union::Misc(m)) => {
                    if let Some(misc::Union::CloseReason(r)) = m.union {
                        return fail(if step == 0 && frames == 0 { "declined" } else { "error" }, format!("closed by the phone: {r}"));
                    }
                }
                Some(message::Union::TestDelay(t)) => {
                    let mut out = Message::new();
                    out.set_test_delay(t);
                    let _ = conn.send(&out).await;
                }
                _ => {}
            }
        }
    }
}

fn api_post(url: &str, body: String) -> Option<(i32, String)> {
    let r = minreq::post(url)
        .with_header("Content-Type", "application/json")
        .with_body(body)
        .with_timeout(10)
        .send()
        .ok()?;
    Some((r.status_code, r.as_str().unwrap_or("").to_owned()))
}

fn json_str(v: &str, key: &str) -> Option<String> {
    // The API's answers are flat objects of strings; no JSON crate needed for three fields.
    let pat = format!("\"{key}\":\"");
    let start = v.find(&pat)? + pat.len();
    let end = v[start..].find('"')? + start;
    Some(v[start..end].to_owned())
}

#[tokio::main]
async fn main() -> Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let rs = env("RS_HOST", "remote.omniadigital.it");
    let key = env("RS_KEY", "jBBQauwwA+R4en8gP2AQFpqXtJY9iYvPlOFRLZQalJ8=");
    let name = env("BOT_NAME", "Omnia prova automatica");
    let limit = Duration::from_secs(env("TIMEOUT_SECS", "180").parse()?);
    let run = Run { rs: &rs, key: &key, name: &name, limit };

    let api = env("REVIEW_API", "");
    if api.is_empty() {
        // One run by hand: DEMO_CODE and OMNIA_BOT_TOKEN.
        let (demo, token) = (env("DEMO_CODE", ""), env("OMNIA_BOT_TOKEN", ""));
        if demo.is_empty() || token.is_empty() {
            bail!("set REVIEW_API for the worker, or DEMO_CODE and OMNIA_BOT_TOKEN for one run");
        }
        return run.demo(&demo, &token, &|s| log::info!("state: {s}")).await.map_err(|f| anyhow!("{}: {}", f.0, f.1));
    }

    // Worker: one run at a time, taken from the API on this host.
    log::info!("worker started, api {api}");
    loop {
        let next = { let u = format!("{api}/internal/review/next"); tokio::task::spawn_blocking(move || api_post(&u, "{}".into())).await? };
        let Some((200, body)) = next else {
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        };
        let (Some(id), Some(code), Some(token)) = (json_str(&body, "run"), json_str(&body, "code"), json_str(&body, "token")) else {
            log::warn!("unexpected answer from the API");
            tokio::time::sleep(Duration::from_secs(5)).await;
            continue;
        };
        let short = id.chars().take(6).collect::<String>();
        log::info!("run {short}: start");
        let state_url = format!("{api}/internal/review/{id}/state");
        let report = |state: &str| {
            let (u, b) = (state_url.clone(), format!("{{\"state\":\"{state}\"}}"));
            std::thread::spawn(move || api_post(&u, b));
        };
        let outcome = run.demo(&code, &token, &report).await;
        let body = match &outcome {
            Ok(()) => "{\"state\":\"done\"}".to_owned(),
            Err(f) => {
                log::warn!("run {short}: failed ({}): {}", f.0, f.1);
                format!("{{\"state\":\"failed\",\"reason\":\"{}\"}}", f.0)
            }
        };
        // Give the progress reports a moment to land before the final state.
        tokio::time::sleep(Duration::from_millis(500)).await;
        let u = state_url.clone();
        tokio::task::spawn_blocking(move || api_post(&u, body)).await?;
        log::info!("run {short}: {}", if outcome.is_ok() { "done" } else { "failed" });
    }
}

fn rand_session() -> u64 {
    uuid::Uuid::new_v4().as_u64_pair().0
}
