use std::{
    net::SocketAddr,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        State,
    },
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use axum_server::tls_rustls::RustlsConfig;

use crate::{auth::Auth, protocol::*, tls::TlsMaterial};

const VIEWER_HTML: &str = include_str!("viewer/index.html");
/// The viewer pings every second; silence this long means a dead (half-open) connection.
const IDLE_TIMEOUT: Duration = Duration::from_secs(10);
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_MSG: usize = 1 << 20;

#[derive(Clone)]
struct AppState {
    auth: Arc<Auth>,
    ca_pem: Option<Arc<String>>,
    busy: Arc<AtomicBool>, // single controller at a time
}

/// Owns the listener so it can be paused, resumed and moved to another port while the app runs.
pub struct Controller {
    rt: tokio::runtime::Handle,
    /// Shared with every listener; reloading it swaps the certificate for new connections.
    tls_config: RustlsConfig,
    ca_pem: Option<Arc<String>>,
    auth: Arc<Auth>,
    inner: Mutex<Inner>,
}

struct Inner {
    /// `Some` while listening.
    running: Option<(axum_server::Handle<SocketAddr>, SocketAddr)>,
    /// Set when the listener ended on its own (not because we stopped it).
    error: Option<String>,
    addr: SocketAddr,
    /// Bumped on every start so a finished listener can tell whether it is still the current one.
    generation: u64,
}

impl Controller {
    pub fn new(rt: tokio::runtime::Handle, addr: SocketAddr, tls: TlsMaterial, auth: Arc<Auth>) -> anyhow::Result<Arc<Self>> {
        let tls_config = rt.block_on(RustlsConfig::from_pem(tls.cert_pem.clone().into(), tls.key_pem.clone().into()))?;
        let ca_pem = tls.ca_pem.map(Arc::new);
        Ok(Arc::new(Self { rt, tls_config, ca_pem, auth, inner: Mutex::new(Inner { running: None, error: None, addr, generation: 0 }) }))
    }

    /// Swap the served certificate (e.g. after ACME issuance or renewal) without dropping the listener.
    pub async fn reload_tls(&self, cert_pem: String, key_pem: String) -> anyhow::Result<()> {
        self.tls_config.reload_from_pem(cert_pem.into(), key_pem.into()).await?;
        Ok(())
    }

    /// Port we are listening on, or `None` while paused or stopped.
    pub fn listening_port(&self) -> Option<u16> {
        self.inner.lock().unwrap().running.as_ref().map(|(_, a)| a.port())
    }

    pub fn error(&self) -> Option<String> {
        self.inner.lock().unwrap().error.clone()
    }

    /// Start listening on the configured address. Fails (and stays stopped) if it cannot bind.
    pub fn resume(self: &Arc<Self>) -> anyhow::Result<()> {
        let addr = self.inner.lock().unwrap().addr;
        self.switch(addr)
    }

    /// Stop listening and drop all connections, including any active session.
    pub fn pause(&self) {
        let mut i = self.inner.lock().unwrap();
        if let Some((h, _)) = i.running.take() {
            h.shutdown();
        }
    }

    /// Move to another port. The new port is bound first, so on failure the old listener keeps running.
    pub fn set_port(self: &Arc<Self>, port: u16) -> anyhow::Result<()> {
        let mut addr = self.inner.lock().unwrap().addr;
        addr.set_port(port);
        self.switch(addr)
    }

    fn switch(self: &Arc<Self>, addr: SocketAddr) -> anyhow::Result<()> {
        use anyhow::Context;
        let mut i = self.inner.lock().unwrap();
        // Releasing our own old listener first lets "resume" and "same port" work; for a different
        // port we keep the old one until the new one is bound.
        let same_port = i.running.as_ref().is_some_and(|(_, a)| a.port() == addr.port());
        if same_port {
            return Ok(());
        }
        let listener = std::net::TcpListener::bind(addr).with_context(|| format!("cannot listen on port {}", addr.port()))?;
        listener.set_nonblocking(true)?;
        let config = self.tls_config.clone();
        let _guard = self.rt.enter(); // registering the socket needs a reactor
        let server = axum_server::from_tcp_rustls(listener, config)?;
        if let Some((h, _)) = i.running.take() {
            h.shutdown();
        }
        let state = AppState {
            auth: self.auth.clone(),
            ca_pem: self.ca_pem.clone(),
            busy: Arc::new(AtomicBool::new(false)),
        };
        let app = Router::new()
            .route("/", get(index))
            .route("/ca.pem", get(ca))
            .route("/ws", get(ws))
            .with_state(state);
        let handle = axum_server::Handle::new();
        i.running = Some((handle.clone(), addr));
        i.addr = addr;
        i.error = None;
        i.generation += 1;
        let generation = i.generation;
        tracing::info!("listening on https://{addr}");
        let this = self.clone();
        self.rt.spawn(async move {
            let r = server.handle(handle.clone()).serve(app.into_make_service()).await;
            let mut i = this.inner.lock().unwrap();
            // Only report if this listener is still the current one (not replaced or paused).
            if i.generation == generation && i.running.is_some() {
                i.running = None;
                i.error = Some(match r {
                    Ok(()) => "listener ended".into(),
                    Err(e) => e.to_string(),
                });
            }
        });
        Ok(())
    }
}

async fn index() -> Response {
    let mut r = VIEWER_HTML.into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; \
             connect-src 'self'; img-src 'self' data:; frame-ancestors 'none'",
        ),
    );
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

async fn ca(State(s): State<AppState>) -> Response {
    match &s.ca_pem {
        Some(pem) => (
            [
                (header::CONTENT_TYPE, "application/x-pem-file"),
                (header::CONTENT_DISPOSITION, "attachment; filename=\"lanview-ca.pem\""),
            ],
            pem.as_str().to_owned(),
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "no local CA in use").into_response(),
    }
}

async fn ws(State(s): State<AppState>, up: WebSocketUpgrade) -> Response {
    up.max_message_size(MAX_MSG).max_frame_size(MAX_MSG).on_upgrade(move |sock| session(sock, s))
}

async fn send_error(sock: &mut WebSocket, msg: &str) {
    let _ = sock.send(Message::Binary(frame(MSG_ERROR, msg.as_bytes()).into())).await;
    let _ = sock.send(Message::Close(None)).await;
}

async fn session(mut sock: WebSocket, s: AppState) {
    // 1. Hello must arrive promptly and be valid.
    let first = tokio::time::timeout(HELLO_TIMEOUT, sock.recv()).await;
    let Ok(Some(Ok(Message::Binary(b)))) = first else {
        return;
    };
    let hello: Option<Hello> = (b.first() == Some(&MSG_HELLO))
        .then(|| serde_json::from_slice(&b[1..]).ok())
        .flatten();
    let Some(hello) = hello else {
        return send_error(&mut sock, "bad hello").await;
    };
    if hello.version != PROTOCOL_VERSION {
        return send_error(&mut sock, "unsupported protocol version").await;
    }
    let token = match s.auth.authenticate(hello.pin.as_deref(), hello.token.as_deref()) {
        Ok(t) => t,
        Err(_) => {
            // Uniform delay slows any guessing and hides timing differences.
            tokio::time::sleep(Duration::from_millis(500)).await;
            let (pin, rotated) = s.auth.current_pin();
            if rotated {
                println!("PIN burned after failed attempts. New pairing PIN: {pin}");
            }
            return send_error(&mut sock, "authentication failed").await;
        }
    };
    // Pairing burned the PIN; show the next one in the log so the operator isn't stuck.
    let (next, rotated) = s.auth.current_pin();
    if rotated {
        println!("Paired. Next pairing PIN: {next}");
    }

    // 2. One controller at a time.
    if s.busy.swap(true, Ordering::SeqCst) {
        return send_error(&mut sock, "another viewer is already connected").await;
    }
    struct Guard(Arc<AtomicBool>);
    impl Drop for Guard {
        fn drop(&mut self) {
            self.0.store(false, Ordering::SeqCst);
        }
    }
    let _guard = Guard(s.busy.clone());

    let w = serde_json::to_vec(&Welcome { version: PROTOCOL_VERSION, token: &token }).unwrap();
    if sock.send(Message::Binary(frame(MSG_WELCOME, &w).into())).await.is_err() {
        return;
    }
    tracing::info!("viewer authenticated");

    // 3. Start capture for the lifetime of this viewer and pump frames out.
    let (ftx, mut frx) = tokio::sync::mpsc::channel(8);
    let (atx, mut arx) = tokio::sync::mpsc::channel::<crate::audio::AudioPacket>(32);
    let cap = match tokio::task::spawn_blocking(move || crate::capture::start(ftx, atx)).await {
        Ok(Ok(c)) => c,
        Ok(Err(e)) => {
            tracing::error!("capture: {e:#}");
            return send_error(&mut sock, &format!("capture failed: {e}")).await;
        }
        Err(_) => return,
    };
    // Input injection needs the Accessibility permission; without it events are dropped silently.
    let mut injector = if crate::input::accessibility_trusted() {
        crate::input::Injector::new()
    } else {
        tracing::warn!("Accessibility permission missing: remote input disabled");
        let note = "Remote input disabled: grant Accessibility permission to the host app (System Settings > Privacy & Security > Accessibility), then reconnect.";
        let _ = sock.send(Message::Binary(frame(MSG_NOTICE, note.as_bytes()).into())).await;
        None
    };
    let mut last_codec = String::new();
    let mut audio_open = true;
    let mut clip = crate::clipboard::Clipboard::new();
    let mut clip_tick = tokio::time::interval(std::time::Duration::from_millis(250));
    clip_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut audio_cfg_sent = false;
    let idle = tokio::time::sleep(IDLE_TIMEOUT);
    tokio::pin!(idle);
    loop {
        tokio::select! {
            _ = &mut idle => { tracing::info!("viewer timed out"); break; }
            f = frx.recv() => {
                let Some(f) = f else { break };
                if let Some(c) = &f.codec {
                    if *c != last_codec {
                        let cfg = serde_json::to_vec(&VideoConfig { codec: c, width: cap.width, height: cap.height }).unwrap();
                        if sock.send(Message::Binary(frame(MSG_VIDEO_CONFIG, &cfg).into())).await.is_err() { break; }
                        last_codec = c.clone();
                    }
                }
                // Never send deltas before the viewer has a config + keyframe.
                if last_codec.is_empty() { continue; }
                let mut m = Vec::with_capacity(10 + f.data.len());
                m.push(MSG_VIDEO_FRAME);
                m.push(f.key as u8);
                m.extend_from_slice(&f.pts_us.to_be_bytes());
                m.extend_from_slice(&f.data);
                if sock.send(Message::Binary(m.into())).await.is_err() { break; }
            }
            _ = clip_tick.tick() => {
                if let Some(t) = clip.poll() {
                    if sock.send(Message::Binary(frame(MSG_CLIPBOARD, t.as_bytes()).into())).await.is_err() { break; }
                }
            }
            a = arx.recv(), if audio_open => {
                let Some(a) = a else { audio_open = false; continue };
                if !audio_cfg_sent {
                    let cfg = serde_json::json!({
                        "codec": "mp4a.40.2",
                        "sampleRate": crate::audio::SAMPLE_RATE,
                        "channels": crate::audio::CHANNELS,
                        "description": crate::audio::AUDIO_SPECIFIC_CONFIG.iter().map(|b| format!("{b:02x}")).collect::<String>(),
                    });
                    if sock.send(Message::Binary(frame(MSG_AUDIO_CONFIG, cfg.to_string().as_bytes()).into())).await.is_err() { break; }
                    audio_cfg_sent = true;
                }
                let mut m = Vec::with_capacity(9 + a.data.len());
                m.push(MSG_AUDIO_FRAME);
                m.extend_from_slice(&a.pts_us.to_be_bytes());
                m.extend_from_slice(&a.data);
                if sock.send(Message::Binary(m.into())).await.is_err() { break; }
            }
            msg = sock.recv() => {
                idle.as_mut().reset(tokio::time::Instant::now() + IDLE_TIMEOUT);
                match msg {
                    Some(Ok(Message::Binary(b))) => match b.first() {
                        Some(&MSG_PING) => { if sock.send(Message::Binary(b)).await.is_err() { break; } }
                        Some(&MSG_KEYFRAME_REQ) => cap.encoder.request_keyframe(),
                        Some(&MSG_CLIPBOARD) => {
                            if let Ok(t) = std::str::from_utf8(&b[1..]) { clip.set(t); }
                        }
                        _ => {
                            if let (Some(inj), Some(ev)) = (injector.as_mut(), parse_input(&b)) {
                                inj.handle(ev);
                            }
                        }
                    },
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }
    s.auth.touch(&token); // reconnect window starts at disconnect
    drop(injector); // releases held keys/buttons
    drop(cap);
    tracing::info!("viewer disconnected");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctl(port: u16) -> (tokio::runtime::Runtime, Arc<Controller>) {
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        let tls = crate::tls::local_ca(&std::env::temp_dir().join(format!("lanview-test-{}", std::process::id())), &[]).unwrap();
        let c = Controller::new(rt.handle().clone(), ([127, 0, 0, 1], port).into(), tls, Arc::new(Auth::new(Duration::from_secs(60)))).unwrap();
        (rt, c)
    }

    #[test]
    fn pause_resume_and_port_change() {
        let (_rt, c) = ctl(19443);
        assert!(c.listening_port().is_none());
        c.resume().unwrap();
        assert_eq!(c.listening_port(), Some(19443));
        assert!(std::net::TcpStream::connect(("127.0.0.1", 19443)).is_ok());
        // Busy target port: old listener must keep running.
        let _blocker = std::net::TcpListener::bind(("127.0.0.1", 19444)).unwrap();
        assert!(c.set_port(19444).is_err());
        assert_eq!(c.listening_port(), Some(19443));
        c.set_port(19445).unwrap();
        assert_eq!(c.listening_port(), Some(19445));
        c.pause();
        assert!(c.listening_port().is_none());
        std::thread::sleep(Duration::from_millis(300));
        assert!(std::net::TcpStream::connect(("127.0.0.1", 19445)).is_err());
        c.resume().unwrap();
        assert_eq!(c.listening_port(), Some(19445));
        assert!(c.error().is_none());
    }
}
