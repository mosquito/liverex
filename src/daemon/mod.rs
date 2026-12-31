mod archive;
mod control;
mod download;
mod export;
mod platform;
mod trash;
mod zip;
use anyhow::{Context, Result, bail, ensure};
use axum::{
    Router,
    body::Bytes,
    extract::{
        DefaultBodyLimit, State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode as Code, Uri, header},
    response::{IntoResponse, Response},
    routing::get,
};
use axum::{
    extract::{ConnectInfo, Request},
    middleware::Next,
    serve::ListenerExt,
};
use hmac::{Hmac, Mac};
use serde_json::{Value as V, json};
use std::net::SocketAddr;
use std::time::Instant;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::broadcast;

type Signer = Hmac<sha2::Sha256>;
type Events = broadcast::Sender<Message>;
struct Server {
    key: Signer,
    password: Option<String>,
    origin: Option<String>,
    events: Events,
    exports: PathBuf,
    recordings: PathBuf,
    sending: download::Sending,
    control: Mutex<control::Recorder>,
}
fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
fn header_value<'a>(h: &'a HeaderMap, key: &str) -> &'a str {
    h.get(key).and_then(|v| v.to_str().ok()).unwrap_or_default()
}
impl Server {
    fn origin_ok(&self, h: &HeaderMap) -> bool {
        let host = header_value(h, "host");
        let origin = header_value(h, "origin");
        let Ok(authority) = host.parse::<axum::http::uri::Authority>() else {
            return false;
        };
        let local = matches!(authority.host(), "localhost" | "127.0.0.1" | "[::1]");
        if self.origin.as_deref() == Some(origin) && origin == format!("https://{host}") {
            return true;
        }
        origin == format!("http://{host}")
            && (local
                || (self.password.is_some() && self.origin.as_ref().is_none_or(|s| s == origin)))
    }
    fn mac(&self, value: &[u8]) -> Signer {
        let mut m = self.key.clone();
        m.update(value);
        m
    }
    fn authenticated(&self, h: &HeaderMap) -> bool {
        self.password.is_none()
            || header_value(h, "cookie").split(';').any(|entry| {
                let Some((token, sig)) = entry
                    .trim()
                    .strip_prefix("liverex_session=")
                    .and_then(|v| v.rsplit_once('.'))
                else {
                    return false;
                };
                let Some((expires, _)) = token.split_once('.') else {
                    return false;
                };
                expires.parse::<i64>().is_ok_and(|t| t > now())
                    && hex::decode(sig)
                        .is_ok_and(|s| self.mac(token.as_bytes()).verify_slice(&s).is_ok())
            })
    }
}
async fn session(State(s): State<Arc<Server>>, h: HeaderMap) -> Code {
    if s.authenticated(&h) {
        Code::NO_CONTENT
    } else {
        Code::UNAUTHORIZED
    }
}
async fn login(State(s): State<Arc<Server>>, h: HeaderMap, body: Bytes) -> Response {
    let Some(pass) = &s.password else {
        return Code::FORBIDDEN.into_response();
    };
    if !s.origin_ok(&h) {
        return Code::FORBIDDEN.into_response();
    }
    if s.mac(&body)
        .verify_slice(&s.mac(pass.as_bytes()).finalize().into_bytes())
        .is_err()
    {
        return Code::UNAUTHORIZED.into_response();
    }
    let mut nonce = [0; 16];
    let Ok(()) = getrandom::fill(&mut nonce) else {
        return Code::INTERNAL_SERVER_ERROR.into_response();
    };
    let token = format!("{}.{}", now() + 86400000, hex::encode(nonce));
    let sig = hex::encode(s.mac(token.as_bytes()).finalize().into_bytes());
    let secure = if header_value(&h, "origin").starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    let cookie = format!(
        "liverex_session={token}.{sig}; Path=/; Max-Age=86400; HttpOnly; SameSite=Strict{secure}"
    );
    (Code::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response()
}
async fn files(uri: Uri) -> Response {
    let content = match uri.path() {
        "/" => include_str!("../../web/index.html"),
        "/app.js" => include_str!("../../web/app.js"),
        "/gate.mjs" => include_str!("../../web/gate.mjs"),
        "/palette.mjs" => include_str!("../../web/palette.mjs"),
        "/instruments.mjs" => include_str!("../../web/instruments.mjs"),
        "/projects.mjs" => include_str!("../../web/projects.mjs"),
        "/recording.mjs" => include_str!("../../web/recording.mjs"),
        "/style.css" => include_str!("../../web/style.css"),
        _ => return Code::NOT_FOUND.into_response(),
    };
    let mime = match uri.path() {
        "/" => "text/html; charset=utf-8",
        "/style.css" => "text/css",
        _ => "text/javascript",
    };
    ([(header::CONTENT_TYPE, mime)], content).into_response()
}
async fn request_log(
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: Request,
    next: Next,
) -> Response {
    let path = match request.uri().path() {
        "/session" => "session",
        "/ws" => "ws",
        "/" => "page",
        _ => return next.run(request).await,
    };
    let start = Instant::now();
    let method = request.method().to_string();
    let headers = request.headers();
    let origin = header_value(headers, "origin")
        .chars()
        .take(128)
        .collect::<String>();
    let host = header_value(headers, "host")
        .chars()
        .take(128)
        .collect::<String>();
    let agent = header_value(headers, "user-agent")
        .chars()
        .take(180)
        .collect::<String>();
    let response = next.run(request).await;
    eprintln!(
        "{}",
        json!({
            "event":path, "method":method, "peer":peer, "host":host, "origin":origin,
            "status":response.status().as_u16(), "ms":start.elapsed().as_millis(), "agent":agent
        })
    );
    response
}
async fn upgrade(
    State(s): State<Arc<Server>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    h: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let origin = s.origin_ok(&h);
    let auth = s.authenticated(&h);
    if !origin || !auth {
        eprintln!(
            "{}",
            json!({"event":"ws.reject","peer":peer,"origin_ok":origin,"session_ok":auth})
        );
        return Code::FORBIDDEN.into_response();
    }
    ws.max_message_size(4096)
        .max_frame_size(4096)
        .on_failed_upgrade(move |error: axum::Error| {
            eprintln!(
                "{}",
                json!({"event":"ws.upgrade_error","peer":peer,"error":error.to_string()})
            )
        })
        .on_upgrade(move |client| connection(client, s, peer))
}
fn text(v: V) -> Message {
    Message::Text(v.to_string().into())
}
fn notify(events: &Events, method: &str, params: &V) {
    let _ = events.send(text(
        json!({"jsonrpc":"2.0","method":method,"params":params}),
    ));
}
async fn connection(mut ws: WebSocket, s: Arc<Server>, peer: SocketAddr) {
    let start = Instant::now();
    eprintln!("{}", json!({"event":"ws.open","peer":peer}));
    let mut events = s.events.subscribe();
    let mut ready = false;
    let reason = loop {
        let out = tokio::select! {
            msg = ws.recv() => match msg {
                Some(Ok(Message::Text(data))) => {
                    if !ready {
                        eprintln!("{}",json!({"event":"ws.first_request","peer":peer,"ms":start.elapsed().as_millis()}));
                    }
                    let server = s.clone();
                    let Ok((reply, next)) = tokio::task::spawn_blocking(move || {
                        let mut recorder = server.control.lock().unwrap();
                        let reply = recorder.rpc(peer, &data);
                        (reply, server.events.subscribe())
                    }).await else { break "control task failed".to_owned() };
                    ready = true;
                    let Some(reply) = reply else { continue };
                    // The snapshot includes all previous changes.
                    if reply.get("result").is_some() {
                        events = next;
                    }
                    text(reply)
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                Some(Ok(Message::Close(frame))) => break format!("peer close {:?}",frame.map(|f| f.code)),
                Some(Ok(Message::Binary(_))) => break "unexpected binary request".to_owned(),
                Some(Err(e)) => break e.to_string(),
                None => break "end of stream".to_owned(),
            },
            event = events.recv(), if ready => match event {
                Ok(v) => v,
                Err(e) => break e.to_string(),
            }
        };
        match tokio::time::timeout(Duration::from_secs(5), ws.send(out)).await {
            Ok(Ok(())) => (),
            Ok(Err(e)) => break e.to_string(),
            Err(_) => break "send timeout".to_owned(),
        }
    };
    let _ = tokio::task::spawn_blocking(move || s.control.lock().unwrap().disconnect(peer)).await;
    eprintln!(
        "{}",
        json!({"event":"ws.close","peer":peer,"ready":ready,"ms":start.elapsed().as_millis(),"reason":reason})
    );
}
async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).unwrap();
        tokio::select! {_=term.recv()=>{},_=tokio::signal::ctrl_c()=>{}}
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}
#[tokio::main]
pub async fn run() -> Result<()> {
    let addr = env::var("HOST").unwrap_or("127.0.0.1".into());
    let port = env::var("PORT").unwrap_or("8790".into()).parse::<u16>()?;
    let listener = tokio::net::TcpListener::bind((addr.as_str(), port)).await?;
    let password = env::var("LIVEREX_PASSWORD").ok().filter(|v| !v.is_empty());
    let origin = env::var("LIVEREX_ORIGIN").ok();
    ensure!(
        password.is_some()
            || (listener.local_addr()?.ip().is_loopback()
                && !origin.as_ref().is_some_and(|s| s.starts_with("http://"))),
        "Set LIVEREX_PASSWORD"
    );
    let mut key = [0; 32];
    getrandom::fill(&mut key).map_err(|e| anyhow::anyhow!("{e}"))?;
    // Every process that starts from here uses what is found now.
    eprintln!("Sound: {}", crate::backend::name());
    let events = broadcast::channel(128).0;
    let control = control::Recorder::new(events.clone())?;
    let server = Arc::new(Server {
        key: Signer::new_from_slice(&key)?,
        password,
        origin,
        events,
        exports: control.exports().to_owned(),
        recordings: control.recordings().to_owned(),
        sending: control.sending(),
        control: Mutex::new(control),
    });
    let app = Router::new()
        .route("/session", get(session).post(login))
        .route("/ws", get(upgrade))
        .route("/exports/{file}", get(download::send_export))
        .route("/projects/{file}", get(download::send_project))
        .fallback(get(files))
        .layer(DefaultBodyLimit::max(1024))
        .layer(axum::middleware::map_response(
            |mut r: Response| async move {
                r.headers_mut()
                    .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
                r
            },
        ))
        .layer(axum::middleware::from_fn(request_log))
        .with_state(server.clone());
    let clock = server.clone();
    tokio::spawn(async move {
        loop {
            // The answer is not worth any risk to a recording.
            if !clock.control.lock().unwrap().capturing() {
                // The recorder may be carried to another time zone.
                let look = || (platform::zone(), platform::ntp());
                let Ok((zone, ntp)) = tokio::task::spawn_blocking(look).await else {
                    break;
                };
                clock.control.lock().unwrap().set_clock(zone, ntp);
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    });
    let monitor = server.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let s = monitor.clone();
            if tokio::task::spawn_blocking(move || s.control.lock().unwrap().poll())
                .await
                .is_err()
            {
                break;
            }
        }
    });
    println!("http://{}", listener.local_addr()?);
    let listener = listener.tap_io(|stream| {
        if env::var_os("LIVEREX_TRACE_TCP").is_some()
            && let Ok(peer) = stream.peer_addr()
        {
            eprintln!("{}", json!({"event":"tcp.accept","peer":peer}));
        }
    });
    let serve = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown());
    // A download that takes an hour must not keep the recording from closing.
    let late = async {
        shutdown().await;
        tokio::time::sleep(Duration::from_secs(2)).await;
    };
    tokio::select! {
        done = serve => done?,
        () = late => (),
    }
    server.control.lock().unwrap().shutdown();
    Ok(())
}
/// For threads that work for a long time. They would inherit the priority of the
/// recorder and compete with it. On Linux this counts for one thread and the
/// processes it starts.
fn give_way() {
    #[cfg(target_os = "linux")]
    let _ = rustix::process::setpriority_process(None, 19);
}
fn command(bin: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = Command::new(bin);
    cmd.env_remove("LIVEREX_PASSWORD");
    crate::backend::pass_on(&mut cmd);
    cmd
}
fn array(v: &V) -> &[V] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn num(v: &V) -> u64 {
    v.as_u64().unwrap_or_default()
}
fn string(v: &V) -> Result<&str> {
    v.as_str().context("Expected text")
}
fn signature(s: &str) -> Result<(u64, u64)> {
    let (a, b) = s.split_once('/').context("Invalid signature")?;
    Ok((a.parse()?, b.parse()?))
}
fn icons() -> &'static V {
    static ICONS: std::sync::OnceLock<V> = std::sync::OnceLock::new();
    ICONS.get_or_init(|| {
        serde_json::from_str(
            include_str!("../../web/instruments.mjs")
                .strip_prefix("export const icons = ")
                .unwrap()
                .split_once(";\n")
                .unwrap()
                .0,
        )
        .unwrap()
    })
}
