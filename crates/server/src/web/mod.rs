//! What a phone gets of Casterm: a page, and WebSockets that carry what the daemon's own socket does, and each agent's
//! conversation besides.
//!
//! Whoever has the key can type into every terminal, so the key is long and every connection has to bring it. It comes in
//! the link's fragment, which browsers do not send, and the page gives it once, for a cookie: what a page keeps itself
//! Safari deletes when nobody opens it for a week, and does not take along to the home screen.

mod assets;
mod glances;
mod talk;

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use axum::Router;
use axum::extract::ws::{CloseFrame, Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use casterm_proto::event::Envelope;
use casterm_proto::request::SnapshotFormat;
use casterm_proto::stream::Frame;
use casterm_proto::terminal::Size;
use casterm_proto::{Event, Over, PaneId, Reply, Request};
use flume::Sender;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::unbounded_channel;
use tokio::sync::watch;
use tokio::task::block_in_place;
use tokio::time::{Interval, MissedTickBehavior, interval, timeout};

use self::glances::Glances;
use crate::conversation::{self, At, Picture, file_of};
use crate::core::{Core, Message};
use crate::network;
use crate::socket::{Client, View};

/// Where the page asks for everything but itself. Browsers show a cookie to every server of a computer, whatever its
/// port, but only where the path is the cookie's.
const PATH: &str = "/casterm";
/// Tells the page that this device is not let in, or no longer, so it does not try again.
const NOT_LET_IN: u16 = 4001;
/// As long as browsers keep any cookie. The page has it made anew whenever it is opened.
const PAIRED_FOR: Duration = Duration::from_secs(400 * 24 * 60 * 60);
/// For the last word to a device before its connection ends, however slow it is.
const FAREWELL: Duration = Duration::from_secs(1);
/// A phone that sleeps, or is out of the network, does not say so. One that answers nothing for this long is gone.
const GONE_AFTER: Duration = Duration::from_secs(30);
const ASK_EVERY: Duration = Duration::from_secs(10);

/// The page at a socket, for as long as this is there.
pub(crate) struct Serving {
    devices: Arc<AtomicUsize>,
    _on: watch::Sender<()>,
}

impl Serving {
    /// How many devices have the page open now.
    pub fn devices(&self) -> usize {
        self.devices.load(Ordering::Relaxed)
    }
}

#[derive(Clone)]
struct Shared {
    core: Sender<Message>,
    key: Arc<str>,
    /// The cookie's name, which has the port in it: another Casterm on this computer has one of its own.
    cookie: Arc<str>,
    devices: Arc<AtomicUsize>,
    on: watch::Receiver<()>,
}

pub(crate) fn serve(listener: TcpListener, over: Over, key: &str, core: Sender<Message>) -> Result<Serving> {
    let (on, still_on) = watch::channel(());
    let cookie = format!("casterm-{}", listener.local_addr()?.port()).into();
    let devices = Arc::new(AtomicUsize::new(0));
    let shared = Shared { core, key: key.into(), cookie, devices: devices.clone(), on: still_on };
    let own = Router::new()
        .route("/pair", post(pair))
        .route("/control", get(control))
        .route("/pane/{id}", get(pane))
        .route("/talk/{id}", get(talk))
        .route("/picture/{id}", get(picture));
    let app = assets::routes().route(assets::LOOK, get(look)).nest(PATH, own).with_state(shared.clone());
    tokio::spawn(async move {
        let door = Door { listener, over };
        if let Err(error) = axum::serve(door, app).with_graceful_shutdown(shared.turned_off()).await {
            eprintln!("remote control ended: {error}");
        }
    });
    Ok(Serving { devices, _on: on })
}

/// The colors of the window's themes, in place of the usual ones the page has of its own. As with the page's files, anybody
/// may have them.
async fn look(State(shared): State<Shared>) -> impl IntoResponse {
    let colors = Core::then(&shared.core, |core| core.page_colors.clone()).await;
    let [dark, light] = colors.unwrap_or_default().map(|colors| {
        let named = colors.iter().map(|(name, color)| format!("--{name}: {color};"));
        format!(":root {{ {} }}", named.collect::<Vec<_>>().join(" "))
    });
    let kind = (header::CONTENT_TYPE, "text/css; charset=utf-8");
    let look = format!("{dark}\n@media (prefers-color-scheme: light) {{ {light} }}\n");
    ([kind, (header::CACHE_CONTROL, "no-cache")], look)
}

/// Lets in who may come at all: over Tailscale only its devices, as whoever is in the same Wi-Fi can send something to any
/// address this computer has.
struct Door {
    listener: TcpListener,
    over: Over,
}

impl axum::serve::Listener for Door {
    type Io = TcpStream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (TcpStream, SocketAddr) {
        loop {
            let (stream, from) = axum::serve::Listener::accept(&mut self.listener).await;
            if self.over != Over::Tailscale || network::is_tailscales(from.ip()) {
                // A key that is pressed and what it writes are small, and must not wait for more to send with them.
                let _ = stream.set_nodelay(true);
                return (stream, from);
            }
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }
}

impl Shared {
    async fn turned_off(mut self) {
        while self.on.changed().await.is_ok() {}
    }

    fn is_key(&self, given: &str) -> bool {
        // Every byte is looked at, so the time it takes says nothing about how much was right.
        given.len() == self.key.len()
            && given.bytes().zip(self.key.bytes()).fold(0, |wrong, (a, b)| wrong | (a ^ b)) == 0
    }

    fn is_paired(&self, headers: &HeaderMap) -> bool {
        let cookies = headers.get_all(header::COOKIE).iter().filter_map(|cookies| cookies.to_str().ok());
        let mut cookies =
            cookies.flat_map(|cookies| cookies.split(';')).filter_map(|cookie| cookie.trim().split_once('='));
        cookies.any(|(name, key)| *name == *self.cookie && self.is_key(key))
    }
}

/// Whether what asks is Casterm's own page. The cookie comes along with whatever a page of this computer asks for, also
/// one from another server on it.
fn is_own_page(headers: &HeaderMap) -> bool {
    let read = |name| headers.get(name).and_then(|value| value.to_str().ok());
    read(header::ORIGIN).is_none_or(|origin| origin.split_once("://").map(|(_, host)| host) == read(header::HOST))
}

/// Takes the key from a device, or the cookie it had for it, and gives it the cookie by which it is known from now on.
async fn pair(State(shared): State<Shared>, headers: HeaderMap, key: String) -> Response {
    if !shared.is_key(&key) && !shared.is_paired(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let (Shared { cookie, key, .. }, age) = (&shared, PAIRED_FOR.as_secs());
    let cookie = format!("{cookie}={key}; Path={PATH}; Max-Age={age}; HttpOnly; SameSite=Strict");
    (StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response()
}

fn accept<F: Future<Output = ()> + Send + 'static>(
    upgrade: WebSocketUpgrade,
    headers: &HeaderMap,
    shared: Shared,
    serve: impl FnOnce(Line) -> F + Send + 'static,
) -> Response {
    let lets_in = shared.is_paired(headers) && is_own_page(headers);
    upgrade.on_upgrade(move |socket| async move {
        let mut line = Line::new(socket, shared.on.clone());
        if !lets_in {
            return line.refuse().await;
        }
        tokio::select! {
            () = serve(line) => {}
            () = async { shared.turned_off().await; tokio::time::sleep(FAREWELL).await } => {}
        }
    })
}

/// A connection to a device, which ends when nobody is at its other end any more.
struct Line {
    socket: WebSocket,
    on: watch::Receiver<()>,
    asks: Interval,
    heard: Instant,
}

impl Line {
    fn new(socket: WebSocket, on: watch::Receiver<()>) -> Self {
        let mut asks = interval(ASK_EVERY);
        asks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        Self { socket, on, asks, heard: Instant::now() }
    }

    async fn refuse(&mut self) {
        self.send(WsMessage::Close(Some(CloseFrame { code: NOT_LET_IN, reason: "not let in".into() }))).await;
    }

    /// The next message, or nothing once the device is gone or remote control is no longer on here.
    async fn next(&mut self) -> Option<WsMessage> {
        loop {
            tokio::select! {
                biased;
                _ = self.on.changed() => {
                    self.refuse().await;
                    return None;
                }
                message = self.socket.recv() => {
                    self.heard = Instant::now();
                    match message?.ok()? {
                        WsMessage::Ping(_) | WsMessage::Pong(_) => {}
                        WsMessage::Close(_) => return None,
                        message => return Some(message),
                    }
                }
                _ = self.asks.tick() => {
                    if self.heard.elapsed() > GONE_AFTER || !self.send(WsMessage::Ping(Default::default())).await {
                        return None;
                    }
                }
            }
        }
    }

    /// Tells the page something, and says whether the device took it.
    async fn tell(&mut self, what: &impl Serialize) -> bool {
        let Ok(text) = serde_json::to_string(what) else { return false };
        self.send(WsMessage::Text(text.into())).await
    }

    /// Sends something, and says whether the device took it.
    async fn send(&mut self, message: WsMessage) -> bool {
        // A device that is gone takes a while of what is sent to it, and then nothing more.
        matches!(timeout(GONE_AFTER, self.socket.send(message)).await, Ok(Ok(())))
    }
}

/// A device that has the page open, for as long as this is there.
struct Present(Arc<AtomicUsize>);

impl Present {
    fn new(devices: &Arc<AtomicUsize>) -> Self {
        devices.fetch_add(1, Ordering::Relaxed);
        Self(devices.clone())
    }
}

impl Drop for Present {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

async fn control(upgrade: WebSocketUpgrade, headers: HeaderMap, State(shared): State<Shared>) -> Response {
    let (core, devices) = (shared.core.clone(), shared.devices.clone());
    accept(upgrade, &headers, shared, move |line| async move {
        let _present = Present::new(&devices);
        serve_control(line, core).await;
    })
}

/// Whether a device may ask for something. The daemon is ended or replaced, and who gets in is decided, only at its own
/// computer, and a terminal's stream has a socket of its own.
fn is_allowed(request: &Request) -> bool {
    !matches!(
        request,
        Request::Attach { .. }
            | Request::Shutdown
            | Request::Upgrade { .. }
            | Request::RemoteOn { .. }
            | Request::RemoteOff
            | Request::Remote
    )
}

async fn serve_control(mut line: Line, core: Sender<Message>) {
    // A page that is of another version of Casterm by now loads itself anew.
    if !line.tell(&json!({ "page": assets::version() })).await {
        return;
    }
    let (replies, mut to_write) = unbounded_channel::<Reply>();
    let client = Client::new(core, replies);
    let mut glances = Glances::new();
    loop {
        tokio::select! {
            reply = to_write.recv() => {
                let Some(reply) = reply else { break };
                if let Reply::Event { event } = &reply {
                    // The page knows nothing of the rest, which is much where language servers speak.
                    let Event::State(state) = &**event else { continue };
                    glances.follow(state);
                }
                if !line.tell(&reply).await {
                    break;
                }
            }
            (pane, glance) = glances.next() => {
                if !line.tell(&json!({ "pane": pane, "glance": glance })).await {
                    break;
                }
            }
            message = line.next() => {
                let Some(message) = message else { break };
                if let WsMessage::Text(text) = message
                    && let Ok(envelope) = Envelope::read(&text)
                    && is_allowed(&envelope.request)
                    && client.take(envelope).await.is_err()
                {
                    break;
                }
            }
        }
    }
}

/// The columns and rows a phone has room for, if it says so.
#[derive(Deserialize)]
struct Room {
    cols: Option<u16>,
    rows: Option<u16>,
}

async fn pane(
    upgrade: WebSocketUpgrade,
    headers: HeaderMap,
    Path(id): Path<PaneId>,
    Query(room): Query<Room>,
    State(shared): State<Shared>,
) -> Response {
    let core = shared.core.clone();
    accept(upgrade, &headers, shared, move |line| serve_pane(line, id, room, core))
}

async fn serve_pane(mut line: Line, id: PaneId, room: Room, core: Sender<Message>) {
    // What a program draws goes with the colors of the window, which it asked for as it started.
    let Ok(colors) = Core::then(&core, |core| core.colors.clone()).await else { return };
    if !line.tell(&json!({ "colors": colors })).await {
        return;
    }
    let size = room.cols.zip(room.rows).map(|(cols, rows)| Size { cols, rows, cell: (0, 0) });
    let Ok(mut view) = View::open(id, SnapshotFormat::Vt, size, core).await else { return };
    loop {
        tokio::select! {
            frame = view.frames.recv() => {
                let Some(frame) = frame else { break };
                let length = frame.len();
                if !line.send(WsMessage::Binary(frame.into())).await {
                    break;
                }
                view.taken(length);
            }
            message = line.next() => {
                let Some(message) = message else { break };
                if let WsMessage::Binary(bytes) = message
                    && let Some((header, body)) = bytes.split_first_chunk::<5>()
                    && let Ok(frame) = Frame::decode(header[0], body.to_vec())
                    && view.receive(frame).await.is_err()
                {
                    break;
                }
            }
        }
    }
}

async fn talk(
    upgrade: WebSocketUpgrade,
    headers: HeaderMap,
    Path(id): Path<PaneId>,
    State(shared): State<Shared>,
) -> Response {
    let core = shared.core.clone();
    accept(upgrade, &headers, shared, move |line| talk::serve(line, id, core))
}

/// A picture an agent looked at or was given, which stays the same for as long as its address does.
async fn picture(
    headers: HeaderMap,
    Path(id): Path<PaneId>,
    Query(at): Query<At>,
    State(shared): State<Shared>,
) -> Response {
    if !shared.is_paired(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let file = move |core: &mut Core| file_of(core.state.panes.get(&id)?.agent.as_ref()?);
    let Ok(Some(file)) = Core::then(&shared.core, file).await else { return StatusCode::NOT_FOUND.into_response() };
    match block_in_place(|| conversation::picture(&file, at)) {
        Some(Picture { kind, bytes }) => {
            let keep = [(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "private, max-age=86400, immutable")];
            // A page of another server on this computer comes with the cookie too.
            let own = [("cross-origin-resource-policy", "same-origin"), ("x-content-type-options", "nosniff")];
            (keep, own, bytes).into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(all: &[(header::HeaderName, &str)]) -> HeaderMap {
        all.iter().map(|(name, value)| (name.clone(), value.parse().unwrap())).collect()
    }

    #[test]
    fn only_the_whole_key_opens() {
        let (core, _) = flume::unbounded();
        let (_on, on) = watch::channel(());
        let shared = Shared { core, key: "abcd".into(), cookie: "casterm-7717".into(), devices: Arc::default(), on };
        let with = |cookies: &str| shared.is_paired(&headers(&[(header::COOKIE, cookies)]));
        assert!(with("casterm-7717=abcd"));
        assert!(with("theme=dark; casterm-1=abcx; casterm-7717=abcd"));
        assert!(!with("casterm-7717=abc") && !with("casterm-7717=abcx") && !with("casterm-7717=abcde"));
        assert!(!with("casterm-7717") && !with("casterm-1=abcd"));
        assert!(!shared.is_paired(&HeaderMap::new()));
    }

    #[test]
    fn a_page_of_another_server_on_this_computer_does_not_get_in_with_the_cookie() {
        let asks = |origin| is_own_page(&headers(&[(header::HOST, "100.64.0.1:7717"), (header::ORIGIN, origin)]));
        assert!(asks("http://100.64.0.1:7717"));
        assert!(!asks("http://100.64.0.1:3000") && !asks("http://100.64.0.1") && !asks("null"));
        assert!(is_own_page(&headers(&[(header::HOST, "100.64.0.1:7717")])), "no browser asks");
    }

    #[test]
    fn a_device_does_not_decide_who_gets_in() {
        let asks = |line: &str| is_allowed(&Envelope::read(line).unwrap().request);
        assert!(asks(r#"{"id":1,"method":"reply","params":{"pane":1,"answer":1}}"#));
        for method in ["remote", "remote-on", "remote-off", "shutdown", "upgrade"] {
            assert!(!asks(&format!(r#"{{"id":1,"method":"{method}"}}"#)), "{method}");
        }
    }
}
