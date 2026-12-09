//! Remote operation: `--serve` runs the engine without a window and serves the web UI, the
//! host API (`POST /api/call`), and streamed window frames (`GET /window/stream`, or
//! `GET /window/frames` one reply at a time) over
//! loopback HTTP; `--connect` opens an unprivileged Tauri 3 +
//! CEF window on a served engine, whose UI then calls that API over HTTP.
//!
//! ```text
//! superposition --serve [--bind 127.0.0.1:PORT] [--name NAME] [--web DIR]
//! superposition --connect HOST[:PORT]
//! ```

use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use sp_session::SessionController;

use crate::{
    ProductRuntime, default_application_support, default_session_root,
    host::{self, FRAMES_WAIT, FrameResponse, HostHandle, WindowStream, parse_watched},
};

/// Default HTTP port for `--serve` and `--connect`.
pub(crate) const DEFAULT_PORT: u16 = 48_220;

const MAX_CONCURRENT_HTTP_CLIENTS: usize = 32;
/// How often `--serve` checks whether a signal asked it to stop.
const STOP_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Whether these arguments select a remote mode.
pub(crate) fn is_remote(arguments: &[String]) -> bool {
    matches!(
        arguments.first().map(String::as_str),
        Some("--serve" | "--connect")
    )
}

/// Runs `--serve` or `--connect`.
pub(crate) fn run(arguments: &[String]) -> Result<(), String> {
    match arguments.first().map(String::as_str) {
        Some("--serve") => serve(&arguments[1..]),
        Some("--connect") => connect(&arguments[1..]),
        _ => Err("expected --serve or --connect".to_owned()),
    }
}

fn host_name() -> String {
    fs::read_to_string("/etc/hostname")
        .ok()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Superposition".to_owned())
}

struct ServeOptions {
    bind: SocketAddr,
    name: String,
    web_dir: Option<PathBuf>,
}

impl ServeOptions {
    fn parse(arguments: &[String]) -> Result<Self, String> {
        let mut bind = SocketAddr::from(([127, 0, 0, 1], DEFAULT_PORT));
        let mut name = host_name();
        let mut web_dir = None;
        let mut arguments = arguments.iter();
        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "--bind" => {
                    bind = arguments
                        .next()
                        .ok_or("--bind needs an address")?
                        .parse()
                        .map_err(|error| format!("invalid --bind address: {error}"))?;
                }
                "--name" => {
                    name.clone_from(arguments.next().ok_or("--name needs a value")?);
                }
                "--web" => {
                    web_dir = Some(PathBuf::from(
                        arguments.next().ok_or("--web needs a directory path")?,
                    ));
                }
                "--pair" => {
                    return Err(
                        "--pair is unavailable until TLS and pairing authentication are restored \
                         for the web transport; bind loopback and tunnel over SSH or TLS"
                            .to_owned(),
                    );
                }
                other => return Err(format!("unknown --serve option `{other}`")),
            }
        }
        if !bind.ip().is_loopback() {
            return Err(format!(
                "refusing to bind unauthenticated HTTP on non-loopback address {bind}; \
                 bind a loopback address (e.g. 127.0.0.1:{DEFAULT_PORT}) and forward over SSH or a TLS reverse proxy"
            ));
        }
        Ok(Self {
            bind,
            name,
            web_dir,
        })
    }
}

fn resolve_web_dir(explicit: Option<&Path>) -> Result<PathBuf, String> {
    let mut candidates = Vec::new();
    if let Some(dir) = explicit {
        candidates.push(dir.to_path_buf());
    } else {
        if let Some(env_dir) = std::env::var_os("SUPERPOSITION_WEB_DIR") {
            candidates.push(PathBuf::from(env_dir));
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(exe_dir) = exe.parent()
        {
            candidates.push(exe_dir.join("web"));
            candidates.push(exe_dir.join("../Resources/web"));
            candidates.push(exe_dir.join("../share/superposition/web"));
        }
        if let Ok(cwd) = std::env::current_dir() {
            candidates.push(cwd.join("web/dist"));
        }
    }
    for candidate in &candidates {
        if candidate.join("index.html").is_file() {
            return Ok(candidate.clone());
        }
    }
    let searched = candidates
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "cannot find built web UI (index.html); pass `--web DIR` or set SUPERPOSITION_WEB_DIR (searched: {searched})"
    ))
}

fn content_type(name: &str) -> Option<&'static str> {
    Some(match name.rsplit_once('.')?.1 {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "ttf" => "font/ttf",
        "woff2" => "font/woff2",
        _ => return None,
    })
}

fn load_web_files(dir: &Path) -> Result<HashMap<String, (&'static str, Vec<u8>)>, String> {
    fn walk(
        dir: &Path,
        prefix: &str,
        out: &mut HashMap<String, (&'static str, Vec<u8>)>,
    ) -> Result<(), String> {
        let entries = fs::read_dir(dir)
            .map_err(|error| format!("cannot read web dir {}: {error}", dir.display()))?;
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if name.starts_with('.') || name.contains('/') || name.contains('\\') || name == ".." {
                continue;
            }
            let ft = entry.file_type().map_err(|error| error.to_string())?;
            if ft.is_symlink() {
                continue;
            }
            let rel = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            if ft.is_dir() {
                walk(&entry.path(), &rel, out)?;
            } else if ft.is_file()
                && let Some(kind) = content_type(&rel)
            {
                let bytes = fs::read(entry.path()).map_err(|error| error.to_string())?;
                out.insert(rel, (kind, bytes));
            }
        }
        Ok(())
    }

    let mut out = HashMap::new();
    walk(dir, "", &mut out)?;
    if !out.contains_key("index.html") {
        return Err(format!("{} has no index.html", dir.display()));
    }
    Ok(out)
}

/// Largest accepted request head and body.
const MAX_HEAD_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 1024 * 1024;

struct HttpRequest {
    method: String,
    path: String,
    query: Option<String>,
    /// Lower-case names.
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(candidate, _)| candidate == name)
            .map(|(_, value)| value.as_str())
    }
}

fn read_request(stream: &mut TcpStream) -> Option<HttpRequest> {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 4096];
    let head_end = loop {
        if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break end;
        }
        if buffer.len() > MAX_HEAD_BYTES {
            return None;
        }
        let read = stream.read(&mut chunk).ok().filter(|read| *read > 0)?;
        buffer.extend_from_slice(&chunk[..read]);
    };
    let head = std::str::from_utf8(&buffer[..head_end]).ok()?;
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next()?.split_whitespace();
    let method = request_line.next()?.to_owned();
    let target = request_line.next()?;
    let (path, query) = target
        .split_once('?')
        .map_or((target, None), |(path, query)| (path, Some(query)));
    let (path, query) = (path.to_owned(), query.map(str::to_owned));
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    let length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .map_or(Some(0), |(_, value)| value.parse::<usize>().ok())
        .filter(|length| *length <= MAX_BODY_BYTES)?;
    let mut body = buffer.split_off(head_end + 4);
    while body.len() < length {
        let read = stream.read(&mut chunk).ok().filter(|read| *read > 0)?;
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(length);
    Some(HttpRequest {
        method,
        path,
        query,
        headers,
        body,
    })
}

fn respond(stream: &mut TcpStream, status: &str, kind: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
}

const JSON: &str = "application/json; charset=utf-8";
const TEXT: &str = "text/plain; charset=utf-8";

/// Whether the request names a loopback `Host`, so DNS rebinding cannot reach the host API or
/// window pixels. A TLS reverse proxy must forward with a loopback `Host`.
fn loopback_host(request: &HttpRequest) -> bool {
    let host = request.header("host").unwrap_or_default();
    let host_name = if host.starts_with('[') {
        host.split_once(']').map_or(host, |(name, _)| name)
    } else {
        host.rsplit_once(':').map_or(host, |(name, _)| name)
    };
    is_loopback_host_str(host_name)
}

/// Whether a call may operate the host: a JSON body, so a cross-site page cannot send it
/// without a CORS preflight (which this server never grants), and a [`loopback_host`].
fn call_allowed(request: &HttpRequest) -> bool {
    request
        .header("content-type")
        .is_some_and(|kind| kind.starts_with("application/json"))
        && loopback_host(request)
}

/// `GET /window/frames?have=…`: see [`WindowStream::frames`]; it may wait for a frame. Without
/// CORS headers, only same-origin pages can read the pixels.
fn window_frames(windows: Option<&WindowStream>, request: &HttpRequest) -> (&'static str, Vec<u8>) {
    let response = windows.map_or(FrameResponse::NotFound, |windows| {
        windows.frames(&request.path, request.query.as_deref(), FRAMES_WAIT)
    });
    match response {
        FrameResponse::Pixels(body) => ("200 OK", body),
        FrameResponse::Unchanged => ("204 No Content", Vec::new()),
        FrameResponse::NotFound => ("404 Not Found", Vec::new()),
    }
}

/// `GET /window/stream?have=…`: see [`WindowStream::stream_frames`]. The body has no length; it
/// ends when the connection closes. `extra_headers` (each ending in CRLF) go in the head.
fn window_stream(
    mut stream: TcpStream,
    windows: Option<&WindowStream>,
    request: &HttpRequest,
    extra_headers: &str,
) {
    let (Some(windows), Some(have)) = (windows, parse_watched(request.query.as_deref())) else {
        respond(&mut stream, "404 Not Found", TEXT, b"not found\n");
        return;
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nCache-Control: no-cache\r\nX-Content-Type-Options: nosniff\r\n{extra_headers}Connection: close\r\n\r\n"
    );
    if stream.write_all(head.as_bytes()).is_ok() {
        windows.stream_frames(have, |message| stream.write_all(message));
    }
}

/// Serves `GET /window/stream` to the desktop window on a loopback port, since its `spwin`
/// scheme cannot stream. Only requests carrying the secret token in the returned URL are
/// answered, so another local process cannot read the pixels without it.
pub(crate) fn serve_desktop_window_stream(windows: WindowStream) -> Result<String, String> {
    let mut secret = [0_u8; 16];
    fs::File::open("/dev/urandom")
        .and_then(|mut random| random.read_exact(&mut secret))
        .map_err(|error| format!("cannot make a window stream token: {error}"))?;
    let token = format!("{:032x}", u128::from_le_bytes(secret));
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .map_err(|error| format!("cannot open the window stream port: {error}"))?;
    let port = listener
        .local_addr()
        .map_err(|error| format!("cannot read the window stream port: {error}"))?
        .port();
    let url = format!("http://127.0.0.1:{port}/window/stream?token={token}");
    let active_clients = Arc::new(AtomicUsize::new(0));
    std::thread::Builder::new()
        .name("sp-window-stream-http".to_owned())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                if active_clients.fetch_add(1, Ordering::Relaxed) >= MAX_CONCURRENT_HTTP_CLIENTS {
                    active_clients.fetch_sub(1, Ordering::Relaxed);
                    continue;
                }
                let (windows, token, active) =
                    (windows.clone(), token.clone(), Arc::clone(&active_clients));
                let spawned = std::thread::Builder::new()
                    .name("sp-window-stream-client".to_owned())
                    .spawn(move || {
                        desktop_window_stream(stream, &windows, &token);
                        active.fetch_sub(1, Ordering::Relaxed);
                    });
                if spawned.is_err() {
                    active_clients.fetch_sub(1, Ordering::Relaxed);
                }
            }
        })
        .map_err(|error| format!("cannot start the window stream server: {error}"))?;
    Ok(url)
}

/// One request to [`serve_desktop_window_stream`]'s port.
fn desktop_window_stream(mut stream: TcpStream, windows: &WindowStream, token: &str) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let Some(request) = read_request(&mut stream) else {
        return;
    };
    let given = request
        .query
        .iter()
        .flat_map(|query| query.split('&'))
        .find_map(|pair| pair.strip_prefix("token="))
        .unwrap_or_default();
    // Compares every byte, so the time taken does not tell how much of a guess was right.
    let token_matches = given.len() == token.len()
        && given
            .bytes()
            .zip(token.bytes())
            .fold(0, |differ, (a, b)| differ | (a ^ b))
            == 0;
    if request.method == "GET"
        && request.path == "/window/stream"
        && token_matches
        && loopback_host(&request)
    {
        // The desktop page's origin is the app's scheme, not this port; the token is the guard.
        window_stream(
            stream,
            Some(windows),
            &request,
            "Access-Control-Allow-Origin: *\r\n",
        );
    } else {
        respond(&mut stream, "404 Not Found", TEXT, b"not found\n");
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CallRequest {
    method: String,
    #[serde(default)]
    params: serde_json::Value,
}

/// Runs `POST /api/call`: `{method, params}` in, the result JSON out, or `{error}` with 422.
fn api_call(host: &HostHandle, request: &HttpRequest) -> (&'static str, Vec<u8>) {
    let result = serde_json::from_slice::<CallRequest>(&request.body)
        .map_err(|error| format!("invalid call: {error}"))
        .and_then(|call| host.call(&call.method, call.params));
    let (status, value) = match result {
        Ok(value) => ("200 OK", value),
        Err(error) => (
            "422 Unprocessable Content",
            serde_json::json!({ "error": error }),
        ),
    };
    (status, serde_json::to_vec(&value).unwrap_or_default())
}

/// `/api/status`: who is serving and the session's headline state.
fn status_json(name: &str, host: &HostHandle) -> Vec<u8> {
    let snapshot = host
        .call("snapshot", serde_json::Value::Null)
        .unwrap_or_default();
    serde_json::to_vec(&serde_json::json!({
        "name": name,
        "racks": snapshot["racks"].as_array().map_or(0, Vec::len),
        "dirty": snapshot["session"]["dirty"],
        "engine": snapshot["engine"]["state"],
    }))
    .unwrap_or_default()
}

fn handle_http(
    mut stream: TcpStream,
    files: &HashMap<String, (&'static str, Vec<u8>)>,
    name: &str,
    host: &HostHandle,
    windows: Option<&WindowStream>,
) {
    let _ = stream.set_nonblocking(false);
    // `respond` writes the head and the body separately; without this the body waits for the
    // head's ACK, which a waiting `/window/frames` reply would add to every frame.
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let Some(request) = read_request(&mut stream) else {
        respond(&mut stream, "400 Bad Request", TEXT, b"bad request\n");
        return;
    };
    match (request.method.as_str(), request.path.as_str()) {
        ("POST", "/api/call") if call_allowed(&request) => {
            let (status, body) = api_call(host, &request);
            respond(&mut stream, status, JSON, &body);
        }
        ("POST", "/api/call") => respond(&mut stream, "403 Forbidden", TEXT, b"forbidden\n"),
        ("GET", "/window/stream") if loopback_host(&request) => {
            window_stream(stream, windows, &request, "");
        }
        ("GET", path) if path.starts_with("/window/") => {
            if loopback_host(&request) {
                let (status, body) = window_frames(windows, &request);
                respond(&mut stream, status, "application/octet-stream", &body);
            } else {
                respond(&mut stream, "403 Forbidden", TEXT, b"forbidden\n");
            }
        }
        ("GET", "/api/status") => {
            respond(&mut stream, "200 OK", JSON, &status_json(name, host));
        }
        ("GET", path) => {
            let key = path.strip_prefix('/').unwrap_or("");
            let key = if key.is_empty() { "index.html" } else { key };
            match files.get(key) {
                Some((kind, body)) => respond(&mut stream, "200 OK", kind, body),
                None => respond(&mut stream, "404 Not Found", TEXT, b"not found\n"),
            }
        }
        _ => respond(
            &mut stream,
            "405 Method Not Allowed",
            TEXT,
            b"GET, or POST /api/call\n",
        ),
    }
}

fn serve(arguments: &[String]) -> Result<(), String> {
    let ServeOptions {
        bind,
        name,
        web_dir,
    } = ServeOptions::parse(arguments)?;
    let controller = SessionController::open(default_session_root())
        .map_err(|error| format!("cannot open the session: {error}"))?;
    let resolved_web_dir = resolve_web_dir(web_dir.as_deref())?;
    let files = Arc::new(load_web_files(&resolved_web_dir)?);
    let listener = TcpListener::bind(bind)
        .map_err(|error| format!("cannot bind remote server on {bind}: {error}"))?;
    let addr = listener
        .local_addr()
        .map_err(|error| format!("cannot inspect bound address: {error}"))?;

    let stop = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        signal_hook::flag::register(signal, Arc::clone(&stop))
            .map_err(|error| format!("cannot handle signals: {error}"))?;
    }
    // `accept` blocks, so every request is taken at once; signals do not interrupt it, so this
    // thread connects once a stop is requested to wake it.
    {
        let stop = Arc::clone(&stop);
        std::thread::Builder::new()
            .name("sp-http-stop".to_owned())
            .spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(STOP_POLL_INTERVAL);
                }
                let _ = TcpStream::connect(addr);
            })
            .map_err(|error| format!("cannot start the stop watcher: {error}"))?;
    }
    let host_thread = host::spawn(
        controller,
        ProductRuntime::open(default_application_support()),
    )?;
    let host = host_thread.handle();
    let windows = host_thread.windows();
    let name: Arc<str> = name.into();
    println!("Superposition `{name}` serving web UI on http://{addr}/");

    let active_clients = Arc::new(AtomicUsize::new(0));
    let result = loop {
        if stop.load(Ordering::Relaxed) {
            break Ok(());
        }
        match listener.accept() {
            Ok((stream, _)) => {
                if active_clients.fetch_add(1, Ordering::Relaxed) >= MAX_CONCURRENT_HTTP_CLIENTS {
                    active_clients.fetch_sub(1, Ordering::Relaxed);
                    drop(stream);
                    continue;
                }
                let files = Arc::clone(&files);
                let name = Arc::clone(&name);
                let host = host.clone();
                let windows = windows.clone();
                let active = Arc::clone(&active_clients);
                let spawn_result = std::thread::Builder::new()
                    .name("sp-http-client".to_owned())
                    .spawn(move || {
                        handle_http(stream, &files, &name, &host, windows.as_ref());
                        active.fetch_sub(1, Ordering::Relaxed);
                    });
                if spawn_result.is_err() {
                    active_clients.fetch_sub(1, Ordering::Relaxed);
                }
            }
            Err(error) => break Err(format!("remote accept failed: {error}")),
        }
    };
    host_thread.shutdown();
    result
}

fn is_loopback_host_str(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let trimmed = host.trim_start_matches('[').trim_end_matches(']');
    trimmed
        .parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
}

fn is_loopback_host(url: &tauri::Url) -> bool {
    url.host_str().is_some_and(is_loopback_host_str)
}

fn parse_connect_url(target: &str) -> Result<tauri::Url, String> {
    let url = if target.starts_with("http://") || target.starts_with("https://") {
        target.to_owned()
    } else {
        let (host_part, has_port) = if let Some(rest) = target.strip_prefix('[') {
            match rest.split_once(']') {
                Some((ip, after)) => (ip, after.starts_with(':')),
                None => (target, false),
            }
        } else if target.matches(':').count() == 1 {
            let (host, _) = target.split_once(':').unwrap_or((target, ""));
            (host, true)
        } else {
            (target, false)
        };
        let scheme = if is_loopback_host_str(host_part) {
            "http"
        } else {
            "https"
        };
        if has_port {
            format!("{scheme}://{target}/")
        } else if host_part.contains(':') && !target.starts_with('[') {
            format!("{scheme}://[{target}]:{DEFAULT_PORT}/")
        } else {
            format!("{scheme}://{target}:{DEFAULT_PORT}/")
        }
    };
    let parsed: tauri::Url = url
        .parse()
        .map_err(|error| format!("invalid remote URL `{url}`: {error}"))?;
    if parsed.scheme() == "http" && !is_loopback_host(&parsed) {
        return Err(format!(
            "refusing plaintext http:// connection to non-loopback host `{parsed}`; use https:// or tunnel via localhost"
        ));
    }
    Ok(parsed)
}

fn connect(arguments: &[String]) -> Result<(), String> {
    let target = arguments
        .first()
        .ok_or("--connect needs HOST or HOST:PORT")?;
    let parsed = parse_connect_url(target)?;
    let title = format!("Superposition — {target}");
    tauri::Builder::default()
        .runtime(tauri_runtime_cef::Cef::default())
        .setup(move |app| {
            tauri::WebviewWindowBuilder::new(app, "remote", tauri::WebviewUrl::External(parsed))
                // The served UI has no IPC here; it calls the host over `POST /api/call`.
                .initialization_script("window.__SUPERPOSITION_TRANSPORT__ = 'http';")
                .title(title)
                .inner_size(1280.0, 800.0)
                .min_inner_size(960.0, 640.0)
                .build()?;
            Ok(())
        })
        .run(crate::desktop::tauri_context())
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpStream,
    };

    use super::{DEFAULT_PORT, ServeOptions, parse_connect_url, serve_desktop_window_stream};
    use crate::host::WindowStream;

    /// The desktop's loopback stream answers only requests that carry its token.
    #[test]
    fn desktop_window_stream_needs_its_token() {
        let socket = std::env::temp_dir().join(format!("sp-no-streamer-{}", std::process::id()));
        let windows = WindowStream::connect(socket).expect("window stream");
        let url = serve_desktop_window_stream(windows.clone()).expect("serve");
        let (origin, token) = url
            .strip_prefix("http://")
            .and_then(|rest| rest.split_once("/window/stream?token="))
            .expect("a loopback stream URL");
        let head = |target: &str| {
            let mut stream = TcpStream::connect(origin).expect("connect");
            write!(stream, "GET {target} HTTP/1.1\r\nHost: {origin}\r\n\r\n").expect("send");
            let mut head = [0_u8; 12];
            stream.read_exact(&mut head).expect("status line");
            String::from_utf8_lossy(&head).into_owned()
        };
        assert_eq!(
            head(&format!("/window/stream?token={token}&have=")),
            "HTTP/1.1 200"
        );
        let wrong = format!("{}0", &token[1..]);
        for target in [
            "/window/stream?have=".to_owned(),
            format!("/window/stream?token={wrong}&have="),
            format!("/window/frames?token={token}&have="),
        ] {
            assert_eq!(head(&target), "HTTP/1.1 404", "{target}");
        }
        windows.stop();
    }

    #[test]
    fn serve_defaults_to_loopback_and_rejects_public_bind_and_pair() {
        let opts = ServeOptions::parse(&[]).expect("default options should parse");
        assert!(opts.bind.ip().is_loopback());
        assert_eq!(opts.bind.port(), DEFAULT_PORT);

        let public = ServeOptions::parse(&["--bind".to_owned(), "0.0.0.0:48220".to_owned()]);
        assert!(public.is_err());

        let pair = ServeOptions::parse(&["--pair".to_owned()]);
        assert!(pair.is_err());
    }

    #[test]
    fn connect_uses_http_for_loopback_and_https_for_remote_hosts() {
        let local = parse_connect_url("127.0.0.1").expect("loopback ip should parse");
        assert_eq!(local.as_str(), "http://127.0.0.1:48220/");

        let localhost = parse_connect_url("localhost:5000").expect("localhost port should parse");
        assert_eq!(localhost.as_str(), "http://localhost:5000/");

        let remote = parse_connect_url("studio.example.com").expect("remote host should parse");
        assert_eq!(remote.as_str(), "https://studio.example.com:48220/");

        let plaintext_remote = parse_connect_url("http://studio.example.com:48220/");
        assert!(plaintext_remote.is_err());
    }
}
