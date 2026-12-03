//! Remote operation: `--serve` serves the Superposition web UI and engine status
//! over loopback HTTP without opening a local window; `--connect` opens the
//! Tauri 3 + CEF window pointed at a served engine.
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
use tauri::Manager as _;

use crate::{ProductRuntime, default_application_support, default_session_root};

/// Default HTTP port for `--serve` and `--connect`.
pub(crate) const DEFAULT_PORT: u16 = 48_220;

const MAX_CONCURRENT_HTTP_CLIENTS: usize = 32;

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

fn handle_http(
    mut stream: TcpStream,
    files: &HashMap<String, (&'static str, Vec<u8>)>,
    status_json: &[u8],
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let mut buf = [0_u8; 4096];
    let Ok(read) = stream.read(&mut buf) else {
        return;
    };
    let head = String::from_utf8_lossy(&buf[..read]);
    let mut parts = head.lines().next().unwrap_or_default().split_whitespace();
    let method = parts.next().unwrap_or_default();
    let raw_path = parts.next().unwrap_or("/");
    let path = raw_path.split('?').next().unwrap_or("/");

    let (status, kind, body): (&str, &str, &[u8]) = if method != "GET" {
        (
            "405 Method Not Allowed",
            "text/plain; charset=utf-8",
            b"GET only\n",
        )
    } else if path == "/api/status" {
        ("200 OK", "application/json; charset=utf-8", status_json)
    } else {
        let key = path.strip_prefix('/').unwrap_or("");
        let key = if key.is_empty() { "index.html" } else { key };
        if let Some((kind, body)) = files.get(key) {
            ("200 OK", kind, body)
        } else {
            ("404 Not Found", "text/plain; charset=utf-8", b"not found\n")
        }
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-cache\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.write_all(body);
}

fn serve(arguments: &[String]) -> Result<(), String> {
    let ServeOptions {
        bind,
        name,
        web_dir,
    } = ServeOptions::parse(arguments)?;
    let controller = SessionController::open(default_session_root())
        .map_err(|error| format!("cannot open the session: {error}"))?;
    let mut runtime = ProductRuntime::open(default_application_support());
    #[cfg(target_os = "macos")]
    if let Ok(product) = runtime.as_mut() {
        product.stream_editors();
    }
    let resolved_web_dir = resolve_web_dir(web_dir.as_deref())?;
    let files = Arc::new(load_web_files(&resolved_web_dir)?);
    let listener = TcpListener::bind(bind)
        .map_err(|error| format!("cannot bind remote server on {bind}: {error}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|error| format!("cannot configure remote socket: {error}"))?;
    let addr = listener
        .local_addr()
        .map_err(|error| format!("cannot inspect bound address: {error}"))?;
    println!("Superposition `{name}` serving web UI on http://{addr}/");

    let status_json = Arc::new(
        serde_json::to_vec(&serde_json::json!({
            "name": name,
            "racks": controller.document().model.racks.len(),
            "dirty": controller.is_dirty(),
        }))
        .unwrap_or_else(|_| b"{}".to_vec()),
    );

    let stop = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        signal_hook::flag::register(signal, Arc::clone(&stop))
            .map_err(|error| format!("cannot handle signals: {error}"))?;
    }

    let active_clients = Arc::new(AtomicUsize::new(0));
    while !stop.load(Ordering::Relaxed) {
        if let Ok(product) = runtime.as_mut() {
            product.poll();
        }
        match listener.accept() {
            Ok((stream, _)) => {
                if active_clients.fetch_add(1, Ordering::Relaxed) >= MAX_CONCURRENT_HTTP_CLIENTS {
                    active_clients.fetch_sub(1, Ordering::Relaxed);
                    drop(stream);
                    continue;
                }
                let files = Arc::clone(&files);
                let status_json = Arc::clone(&status_json);
                let active = Arc::clone(&active_clients);
                let _ = std::thread::Builder::new()
                    .name("sp-http-client".to_owned())
                    .spawn(move || {
                        handle_http(stream, &files, &status_json);
                        active.fetch_sub(1, Ordering::Relaxed);
                    });
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(16));
            }
            Err(error) => return Err(format!("remote accept failed: {error}")),
        }
    }
    Ok(())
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
            if let Some(main_window) = app.get_webview_window("main") {
                main_window.set_title(&title)?;
                main_window.navigate(parsed)?;
            } else {
                tauri::WebviewWindowBuilder::new(
                    app,
                    "remote",
                    tauri::WebviewUrl::External(parsed),
                )
                .title(title)
                .inner_size(1280.0, 800.0)
                .min_inner_size(960.0, 640.0)
                .build()?;
            }
            Ok(())
        })
        .run(crate::desktop::tauri_context())
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_PORT, ServeOptions, parse_connect_url};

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
