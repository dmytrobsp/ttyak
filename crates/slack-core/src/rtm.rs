//! Real-time events over a websocket: Slack's own gateway, as the web client opens it, else
//! `rtm.connect`'s ([`Client::socket_url`]). Reconnects with backoff, and stops for good once the
//! session has ended.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{Message as WsMessage, client::IntoClientRequest, http::HeaderValue};

use crate::api::{Client, Socket};
use crate::session::USER_AGENT;

#[derive(Debug, Clone)]
pub enum RtmEvent {
    /// Connected (Slack said hello), on this kind of websocket.
    Connected(Socket),
    Disconnected(String),
    /// The session has ended (Slack said so): the loop has stopped and does not reconnect.
    SignedOut,
    /// A raw event (`{"type": "message", ...}`).
    Event(Value),
}

#[derive(Debug, Clone)]
pub enum RtmCommand {
    /// We are typing in `channel`, or in the thread under `thread_ts`.
    Typing { channel: String, thread_ts: Option<String> },
    /// Any frame (for research); the id is added.
    Raw(Value),
    /// Subscribe to presence changes of these users.
    PresenceSub { users: Vec<String> },
    /// Ask for `user_change` events of these users (at most [`USER_CHANGE_SUB_MAX`]), as the
    /// web client does for the people it shows: Slack sends them only for people asked for.
    UserChangeSub { users: Vec<String> },
    /// One tickle now, whatever the loop knows of a manual away (after `/active`).
    Tickle,
    /// The user set (or cleared) a manual away themselves (`/away`, `/active`): no tickles while it holds.
    ManualAway(bool),
}

/// How often the loop tells Slack the user is active (its `tickle` frame): Slack marks a user away after a while
/// without activity (its docs say 10 minutes; seen live: longer than 26 minutes on a test user, auto-away within
/// 145 on a real account), and only a connect or a tickle counts, never a ping. The web client does not tickle while
/// the user is away by choice.
pub const TICKLE_EVERY: Duration = Duration::from_secs(60);

/// The most users one `user_change` subscription names (the web client's limit).
pub const USER_CHANGE_SUB_MAX: usize = 100;

/// The websocket frame for a command, with request id `id`.
fn frame(cmd: RtmCommand, id: u64) -> Value {
    match cmd {
        RtmCommand::Typing { channel, thread_ts: None } => json!({"id": id, "type": "typing", "channel": channel}),
        // RTM's `typing` drops `thread_ts`; the web client's `user_typing` keeps it.
        RtmCommand::Typing { channel, thread_ts: Some(ts) } => json!({"id": id, "type": "user_typing", "channel": channel, "thread_ts": ts}),
        RtmCommand::Raw(mut v) => {
            v["id"] = json!(id);
            v
        }
        RtmCommand::PresenceSub { users } => json!({"id": id, "type": "presence_sub", "ids": users}),
        RtmCommand::UserChangeSub { users } => json!({"id": id, "type": "subscription_update", "subtype": "user_change_subscribe_request", "ids": users}),
        RtmCommand::Tickle => json!({"id": id, "type": "tickle", "reason": "polling"}),
        // (Not a frame: `run_once` keeps it and never passes it here; a ping, should it come, is harmless.)
        RtmCommand::ManualAway(_) => json!({"id": id, "type": "ping"}),
    }
}

/// When the loop sends a tickle: right after Slack's hello once it is known whether the user is away by choice, then
/// every [`TICKLE_EVERY`], never while they are. A loop that is not `enabled` (`ctl`: a script must not change
/// anyone's presence) never does. The manual-away flag outlives a connection (a look-up that fails keeps what was
/// known), nothing else does: [`Tickler::down`] clears the timer, so nothing goes out before the next hello.
#[derive(Debug)]
struct Tickler {
    enabled: bool,
    manual_away: bool,
    next: Option<tokio::time::Instant>,
    /// The hello tickle is owed, waiting for the look-up of the manual away.
    awaiting: bool,
    /// The flag was set by an event since the hello: newer than the look-up's answer.
    fresh: bool,
}

impl Tickler {
    fn new(enabled: bool) -> Tickler {
        Tickler { enabled, manual_away: false, next: None, awaiting: false, fresh: false }
    }

    /// The connection ended (or a new one is starting): no timer until its hello.
    fn down(&mut self) {
        self.next = None;
        self.awaiting = false;
    }

    /// Slack said hello at `now`: true if the manual away is to be looked up now ([`Tickler::answered`] follows).
    fn hello(&mut self, now: tokio::time::Instant) -> bool {
        if !self.enabled {
            return false;
        }
        self.next = Some(now + TICKLE_EVERY);
        self.awaiting = true;
        self.fresh = false;
        true
    }

    /// The look-up's answer (None: it failed): true if the hello tickle goes out now.
    fn answered(&mut self, away: Option<bool>) -> bool {
        match away {
            Some(a) if !self.fresh => self.manual_away = a,
            _ => {}
        }
        std::mem::take(&mut self.awaiting) && !self.manual_away
    }

    /// True (once) when a tickle is due at `now`; the next is a full period later.
    fn due(&mut self, now: tokio::time::Instant) -> bool {
        match self.next {
            Some(t) if now >= t => {
                self.next = Some(now + TICKLE_EVERY);
                !self.manual_away
            }
            _ => false,
        }
    }

    fn next(&self) -> Option<tokio::time::Instant> {
        self.next
    }

    fn set_manual_away(&mut self, away: bool) {
        self.manual_away = away;
        self.fresh = true;
    }
}

/// `Some(away)` for the event that says the user set their own presence (`manual_presence_change`); an automatic
/// change (`presence_change`, which comes for anyone) is not one.
fn manual_presence_of(v: &Value) -> Option<bool> {
    match (v["type"].as_str(), v["presence"].as_str()) {
        (Some("manual_presence_change"), Some(p)) => Some(p == "away"),
        _ => None,
    }
}

pub struct Rtm {
    pub events: mpsc::UnboundedReceiver<RtmEvent>,
    pub commands: mpsc::UnboundedSender<RtmCommand>,
}

/// What the loop does after a connection ended.
#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// The session has ended: no reconnecting.
    Stop,
    /// Connect again after this many seconds.
    Retry(u64),
}

/// After a connection ended with `error` (None: it closed cleanly), `backoff` being the current
/// wait: stop when Slack answered that the session has ended or the client knows it has
/// (`signed_out`), else try again — at once after a clean end, else after the wait.
fn next_step(error: Option<&anyhow::Error>, signed_out: bool, backoff: u64) -> Step {
    match error {
        _ if signed_out => Step::Stop,
        Some(e) if crate::api::is_signed_out(e) => Step::Stop,
        Some(_) => Step::Retry(backoff),
        None => Step::Retry(1),
    }
}

/// The wait after `wait`: twice as long, a minute at most.
fn next_backoff(wait: u64) -> u64 {
    (wait * 2).min(60)
}

/// What a frame from Slack is to the loop.
#[derive(Debug, PartialEq, Eq)]
enum Incoming {
    Hello,
    Goodbye,
    /// Not passed on: `pong`, and the gateway's `reconnect_url` (a fast-reconnect address with the token in it,
    /// which ttyak does not use).
    Skip,
    Event,
}

fn incoming(v: &Value) -> Incoming {
    match v["type"].as_str() {
        Some("hello") => Incoming::Hello,
        Some("goodbye") => Incoming::Goodbye,
        Some("pong" | "reconnect_url") => Incoming::Skip,
        _ => Incoming::Event,
    }
}

/// After this many connects to the gateway in a row that Slack did not say hello on, `rtm.connect` is used.
const GATEWAY_FAILURES: u32 = 2;
/// How long `rtm.connect` is used then before the gateway is tried again (at the next reconnect).
const GATEWAY_RETRY: Duration = Duration::from_secs(600);

/// Which websocket the next connect opens: the gateway, unless it failed [`GATEWAY_FAILURES`] times in a row
/// (refused with an HTTP error, closed by the server before Slack's hello; not a network drop) — then `rtm.connect`'s for [`GATEWAY_RETRY`].
#[derive(Debug, Default)]
struct Route {
    failures: u32,
    rtm_until: Option<std::time::Instant>,
}

/// How a connection ended, for [`Route`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// Slack said hello on it.
    Hello,
    /// No hello, and the server is to blame: the handshake got an HTTP error status, or the server
    /// closed the connection (or said goodbye) before its hello.
    Refused,
    /// No hello because the network went (an IO error, a timeout, a stall): not the gateway's failure.
    Lost,
}

/// How a websocket handshake that failed with `e` ended.
fn handshake_outcome(e: &tokio_tungstenite::tungstenite::Error) -> Outcome {
    match e {
        tokio_tungstenite::tungstenite::Error::Http(_) => Outcome::Refused,
        _ => Outcome::Lost,
    }
}

impl Route {
    fn gateway(&self, now: std::time::Instant) -> bool {
        self.rtm_until.is_none_or(|until| now >= until)
    }

    /// A connection on `socket` ended so.
    fn ended(&mut self, socket: Socket, outcome: Outcome, now: std::time::Instant) {
        match (socket, outcome) {
            (Socket::Gateway, Outcome::Hello) => *self = Route::default(),
            (Socket::Gateway, Outcome::Refused) => {
                self.rtm_until = None;
                self.failures += 1;
                if self.failures >= GATEWAY_FAILURES {
                    tracing::warn!("rtm: the gateway failed {} times; using rtm.connect for a while", self.failures);
                    *self = Route { failures: 0, rtm_until: Some(now + GATEWAY_RETRY) };
                }
            }
            // (A network drop says nothing about the gateway: the count stays as it was.)
            (Socket::Gateway, Outcome::Lost) | (Socket::Rtm, _) => {}
        }
    }
}

/// Start the RTM loop on the current tokio runtime.
pub fn spawn(client: Client) -> Rtm {
    spawn_with(client, true)
}

/// Like [`spawn`], but the connection never tickles: for a script (`ctl`), which must not keep anyone active.
pub fn spawn_quiet(client: Client) -> Rtm {
    spawn_with(client, false)
}

fn spawn_with(client: Client, tickles: bool) -> Rtm {
    let (ev_tx, ev_rx) = mpsc::unbounded_channel();
    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<RtmCommand>();
    tokio::spawn(async move {
        let mut backoff = 1u64;
        let mut route = Route::default();
        let mut tickler = Tickler::new(tickles);
        loop {
            // (Which socket it was and how it ended; none when no address was had.)
            let mut opened = None;
            let result = run_once(&client, &ev_tx, &mut cmd_rx, route.gateway(std::time::Instant::now()), &mut opened, &mut tickler).await;
            if let Some((socket, outcome)) = opened {
                route.ended(socket, outcome, std::time::Instant::now());
            }
            let step = next_step(result.as_ref().err(), client.signed_out(), backoff);
            if let Err(e) = &result {
                if step != Step::Stop && ev_tx.send(RtmEvent::Disconnected(e.to_string())).is_err() {
                    return; // UI gone
                }
            }
            let wait = match step {
                Step::Stop => {
                    tracing::warn!("rtm: the session of {} has ended; not reconnecting", client.session.team_name);
                    let _ = ev_tx.send(RtmEvent::SignedOut);
                    return;
                }
                Step::Retry(wait) => wait,
            };
            if ev_tx.is_closed() {
                return;
            }
            tokio::time::sleep(Duration::from_secs(wait)).await;
            backoff = next_backoff(wait);
        }
    });
    Rtm { events: ev_rx, commands: cmd_tx }
}

/// One connection, to the gateway if `gateway`; `opened` says which socket it tried and how it ended.
async fn run_once(
    client: &Client,
    ev_tx: &mpsc::UnboundedSender<RtmEvent>,
    cmd_rx: &mut mpsc::UnboundedReceiver<RtmCommand>,
    gateway: bool,
    opened: &mut Option<(Socket, Outcome)>,
    tickler: &mut Tickler,
) -> anyhow::Result<()> {
    let (url, socket) = client.socket_url(gateway).await?;
    // (Until Slack's hello, or the server is seen refusing or closing: a network drop.)
    *opened = Some((socket, Outcome::Lost));
    // The gateway's address carries the token: errors naming it lose it.
    let connect = async {
        let mut req = url.as_str().into_client_request()?;
        let headers = req.headers_mut();
        headers.insert("Cookie", HeaderValue::from_str(&client.session.cookie_header())?);
        headers.insert("User-Agent", HeaderValue::from_static(USER_AGENT));
        headers.insert("Origin", HeaderValue::from_static("https://app.slack.com"));
        anyhow::Ok(tokio_tungstenite::connect_async(req).await?)
    };
    let (ws, _) = connect.await.map_err(|e| {
        if let Some(e) = e.downcast_ref::<tokio_tungstenite::tungstenite::Error>() {
            *opened = Some((socket, handshake_outcome(e)));
        }
        anyhow::anyhow!("websocket: {}", crate::api::scrub(&e, &url, &client.session.token))
    })?;
    drop(url);
    let (mut sink, mut stream) = ws.split();
    tickler.down();
    // The answers of the manual-away look-up, made beside the loop (the Web API may be slow while the socket is not).
    let (away_tx, mut away_rx) = mpsc::unbounded_channel::<Option<bool>>();
    let mut next_id = 1u64;
    let mut ping = tokio::time::interval(Duration::from_secs(20));
    let mut last_seen = tokio::time::Instant::now();
    loop {
        tokio::select! {
            msg = stream.next() => {
                let Some(msg) = msg else {
                    closed_before_hello(opened);
                    anyhow::bail!("websocket closed")
                };
                // Another call of the client found the session ended.
                if client.signed_out() {
                    anyhow::bail!("signed out");
                }
                last_seen = tokio::time::Instant::now();
                match msg? {
                    WsMessage::Text(text) => {
                        let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
                        match incoming(&v) {
                            Incoming::Hello => {
                                *opened = Some((socket, Outcome::Hello));
                                let _ = ev_tx.send(RtmEvent::Connected(socket));
                                // (A manual away may have been set or cleared while the connection was down.)
                                if tickler.hello(tokio::time::Instant::now()) {
                                    let (client, tx) = (client.clone(), away_tx.clone());
                                    drop(tokio::spawn(async move {
                                        let r = tokio::time::timeout(Duration::from_secs(10), client.manual_away()).await;
                                        if !matches!(r, Ok(Ok(_))) {
                                            tracing::debug!("rtm: users.getPresence: {r:?}");
                                        }
                                        let _ = tx.send(r.ok().and_then(Result::ok));
                                    }));
                                }
                            }
                            Incoming::Skip => {}
                            Incoming::Goodbye => {
                                closed_before_hello(opened);
                                anyhow::bail!("server said goodbye")
                            }
                            Incoming::Event => {
                                if let Some(away) = manual_presence_of(&v) {
                                    tickler.set_manual_away(away);
                                }
                                if ev_tx.send(RtmEvent::Event(v)).is_err() {
                                    return Ok(());
                                }
                            }
                        }
                    }
                    WsMessage::Ping(p) => sink.send(WsMessage::Pong(p)).await?,
                    WsMessage::Close(c) => {
                        closed_before_hello(opened);
                        anyhow::bail!("websocket closed: {c:?}")
                    }
                    _ => {}
                }
            }
            _ = ping.tick() => {
                if client.signed_out() {
                    anyhow::bail!("signed out");
                }
                if last_seen.elapsed() > Duration::from_secs(70) {
                    anyhow::bail!("websocket stalled");
                }
                next_id += 1;
                sink.send(WsMessage::Text(json!({"id": next_id, "type": "ping"}).to_string().into())).await?;
            }
            _ = async {
                match tickler.next() {
                    Some(t) => tokio::time::sleep_until(t).await,
                    None => std::future::pending().await,
                }
            } => {
                if tickler.due(tokio::time::Instant::now()) {
                    next_id += 1;
                    tracing::debug!("rtm: tickle");
                    sink.send(WsMessage::Text(frame(RtmCommand::Tickle, next_id).to_string().into())).await?;
                }
            }
            Some(away) = away_rx.recv() => {
                if tickler.answered(away) {
                    next_id += 1;
                    tracing::debug!("rtm: tickle (hello)");
                    sink.send(WsMessage::Text(frame(RtmCommand::Tickle, next_id).to_string().into())).await?;
                }
            }
            cmd = cmd_rx.recv() => {
                let Some(cmd) = cmd else { return Ok(()) };
                if let RtmCommand::ManualAway(away) = cmd {
                    tickler.set_manual_away(away);
                    continue;
                }
                // (A tickle asked for before this connection's hello: the hello's covers it.)
                if matches!(cmd, RtmCommand::Tickle) && (tickler.next().is_none() || !tickler.enabled) {
                    continue;
                }
                next_id += 1;
                sink.send(WsMessage::Text(frame(cmd, next_id).to_string().into())).await?;
            }
        }
    }
}

/// The server closed the connection: before Slack's hello, that is the gateway refusing.
fn closed_before_hello(opened: &mut Option<(Socket, Outcome)>) {
    if let Some((_, outcome @ Outcome::Lost)) = opened {
        *outcome = Outcome::Refused;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_change_subscription_frame() {
        let f = frame(RtmCommand::UserChangeSub { users: vec!["U2".into(), "U3".into()] }, 7);
        assert_eq!(f, json!({"id": 7, "type": "subscription_update", "subtype": "user_change_subscribe_request", "ids": ["U2", "U3"]}));
        assert_eq!(frame(RtmCommand::PresenceSub { users: vec!["U2".into()] }, 8), json!({"id": 8, "type": "presence_sub", "ids": ["U2"]}));
    }

    #[test]
    fn the_tickle_frame() {
        assert_eq!(frame(RtmCommand::Tickle, 9), json!({"id": 9, "type": "tickle", "reason": "polling"}));
    }

    #[test]
    fn tickles_at_hello_and_every_minute_but_not_while_manually_away() {
        let t0 = tokio::time::Instant::now();
        let mut t = Tickler::new(true);
        assert!(t.hello(t0) && t.answered(Some(false)), "right after hello");
        assert!(!t.due(t0 + TICKLE_EVERY - Duration::from_secs(1)), "not before the minute is up");
        assert!(t.due(t0 + TICKLE_EVERY), "one per TICKLE_EVERY");
        assert!(!t.due(t0 + TICKLE_EVERY), "once");
        assert_eq!(t.next(), Some(t0 + TICKLE_EVERY * 2));
        // A manual away: no tickles, and the clock goes on.
        t.set_manual_away(true);
        assert!(!t.due(t0 + TICKLE_EVERY * 2), "manually away: none");
        // A reconnect while manually away sends none either (the flag outlives the connection).
        t.down();
        assert!(t.hello(t0 + TICKLE_EVERY * 2 + Duration::from_secs(5)) && !t.answered(None), "hello while manually away");
        // Back to automatic: the next tick sends again.
        t.set_manual_away(false);
        assert!(t.due(t0 + TICKLE_EVERY * 3 + Duration::from_secs(5)));
        // A late tick (the machine slept) is one tickle, the next a full period after it.
        let late = t0 + TICKLE_EVERY * 10;
        assert!(t.due(late));
        assert_eq!(t.next(), Some(late + TICKLE_EVERY));
    }

    #[test]
    fn a_new_connection_sends_no_tickle_before_hello_and_asks_the_manual_away_afresh() {
        let t0 = tokio::time::Instant::now();
        let mut t = Tickler::new(true);
        assert!(t.hello(t0));
        assert!(t.answered(Some(false)), "hello: asked, not away: tickle");
        // The connection drops; the reconnect comes after more than the rest of the minute.
        t.down();
        assert_eq!(t.next(), None, "nothing armed before the next hello");
        assert!(!t.due(t0 + TICKLE_EVERY * 5), "no tickle before hello");
        // An away set while disconnected: the answer at hello says so, and nothing goes out.
        let t1 = t0 + TICKLE_EVERY * 5;
        t.hello(t1);
        assert!(!t.answered(Some(true)), "away set during the outage: no hello tickle");
        assert!(!t.due(t1 + TICKLE_EVERY), "and none later");
        // An event that came while the answer was awaited is newer than the answer.
        t.down();
        t.hello(t1);
        t.set_manual_away(false);
        assert!(t.answered(Some(true)), "the newer event wins, the hello tickle goes");
        assert!(t.due(t1 + TICKLE_EVERY));
        // A failed look-up keeps what was known.
        t.set_manual_away(true);
        t.down();
        t.hello(t1);
        assert!(!t.answered(None));
    }

    #[test]
    fn a_quiet_loop_never_tickles() {
        let t0 = tokio::time::Instant::now();
        let mut t = Tickler::new(false);
        assert!(!t.hello(t0));
        assert!(!t.answered(Some(false)));
        assert_eq!(t.next(), None);
        assert!(!t.due(t0 + TICKLE_EVERY * 3));
    }

    #[test]
    fn only_a_manual_change_of_your_own_presence_sets_manual_away() {
        assert_eq!(manual_presence_of(&json!({"type": "manual_presence_change", "presence": "away"})), Some(true));
        assert_eq!(manual_presence_of(&json!({"type": "manual_presence_change", "presence": "active"})), Some(false));
        // An automatic away (for oneself or anyone) says nothing about the manual one.
        assert_eq!(manual_presence_of(&json!({"type": "presence_change", "presence": "away", "user": "U1"})), None);
        assert_eq!(manual_presence_of(&json!({"type": "message", "text": "hi"})), None);
        assert_eq!(manual_presence_of(&json!({"type": "manual_presence_change"})), None);
    }

    #[test]
    fn the_gateways_reconnect_address_is_never_passed_on() {
        // It carries the token (and ttyak does not use it): not an event for the app, ctl or logs.
        let reconnect = json!({"type": "reconnect_url", "url": "wss://wss-primary.slack.com/?frt=x&token=xoxc-SECRET"});
        assert_eq!(incoming(&reconnect), Incoming::Skip);
        assert_eq!(incoming(&json!({"type": "pong", "reply_to": 3})), Incoming::Skip);
        assert_eq!(incoming(&json!({"type": "hello"})), Incoming::Hello);
        assert_eq!(incoming(&json!({"type": "goodbye"})), Incoming::Goodbye);
        assert_eq!(incoming(&json!({"type": "message", "text": "hi"})), Incoming::Event);
    }

    #[test]
    fn two_gateway_connects_without_hello_fall_back_to_rtm_connect_for_a_while() {
        let t0 = std::time::Instant::now();
        let mut route = Route::default();
        assert!(route.gateway(t0), "the gateway first");
        route.ended(Socket::Gateway, Outcome::Refused, t0);
        assert!(route.gateway(t0), "one failed connect: the gateway again");
        route.ended(Socket::Gateway, Outcome::Refused, t0);
        assert!(!route.gateway(t0), "two: rtm.connect for the next attempt");
        route.ended(Socket::Rtm, Outcome::Hello, t0 + Duration::from_secs(60));
        assert!(!route.gateway(t0 + GATEWAY_RETRY - Duration::from_secs(1)), "rtm.connect for a while");
        assert!(route.gateway(t0 + GATEWAY_RETRY), "then the gateway again");
        route.ended(Socket::Gateway, Outcome::Refused, t0 + GATEWAY_RETRY);
        assert!(route.gateway(t0 + GATEWAY_RETRY), "counted afresh");
        // A hello in between: the failures are forgotten.
        let mut route = Route::default();
        route.ended(Socket::Gateway, Outcome::Refused, t0);
        route.ended(Socket::Gateway, Outcome::Hello, t0);
        route.ended(Socket::Gateway, Outcome::Refused, t0);
        assert!(route.gateway(t0));
    }

    #[test]
    fn a_network_drop_before_hello_is_not_the_gateways_failure() {
        let t0 = std::time::Instant::now();
        let mut route = Route::default();
        // The network gone (an IO error, a timeout): the gateway is not to blame.
        for _ in 0..4 {
            route.ended(Socket::Gateway, Outcome::Lost, t0);
        }
        assert!(route.gateway(t0), "dropped connects do not switch to rtm.connect");
        // Nor do they reset the count of real refusals.
        route.ended(Socket::Gateway, Outcome::Refused, t0);
        route.ended(Socket::Gateway, Outcome::Lost, t0);
        route.ended(Socket::Gateway, Outcome::Refused, t0);
        assert!(!route.gateway(t0), "two refusals: rtm.connect");
        // Which handshake errors are the gateway refusing.
        use tokio_tungstenite::tungstenite::{Error, http::Response};
        let status = |code: u16| Error::Http(Box::new(Response::builder().status(code).body(None).unwrap()));
        assert_eq!(handshake_outcome(&status(403)), Outcome::Refused, "an HTTP error status");
        assert_eq!(handshake_outcome(&status(502)), Outcome::Refused);
        let io = |kind: std::io::ErrorKind| Error::Io(std::io::Error::from(kind));
        for kind in [std::io::ErrorKind::ConnectionReset, std::io::ErrorKind::TimedOut, std::io::ErrorKind::ConnectionRefused, std::io::ErrorKind::UnexpectedEof] {
            assert_eq!(handshake_outcome(&io(kind)), Outcome::Lost, "{kind:?}");
        }
        assert_eq!(handshake_outcome(&Error::ConnectionClosed), Outcome::Lost);
        // The server closing (or saying goodbye) before its hello is a refusal; after it, nothing changes.
        let mut opened = Some((Socket::Gateway, Outcome::Lost));
        closed_before_hello(&mut opened);
        assert_eq!(opened, Some((Socket::Gateway, Outcome::Refused)));
        let mut opened = Some((Socket::Gateway, Outcome::Hello));
        closed_before_hello(&mut opened);
        assert_eq!(opened, Some((Socket::Gateway, Outcome::Hello)));
    }

    #[test]
    fn the_rtm_loop_stops_when_signed_out() {
        let api = |error: &str| anyhow::Error::from(crate::api::ApiError { method: "rtm.connect".into(), error: error.into() });
        // rtm.connect answering that the session has ended, or the client knowing it already.
        assert_eq!(next_step(Some(&api("invalid_auth")), false, 4), Step::Stop);
        assert_eq!(next_step(Some(&anyhow::anyhow!("websocket closed")), true, 4), Step::Stop);
        assert_eq!(next_step(None, true, 4), Step::Stop);
        // Anything else backs off as before: the wait doubles up to a minute, a clean end starts again at a second.
        assert_eq!(next_step(Some(&api("ratelimited")), false, 4), Step::Retry(4));
        assert_eq!(next_step(Some(&anyhow::anyhow!("rtm.connect: request failed")), false, 8), Step::Retry(8));
        assert_eq!(next_step(None, false, 16), Step::Retry(1));
        assert_eq!(next_backoff(4), 8);
        assert_eq!(next_backoff(60), 60);
    }
}
