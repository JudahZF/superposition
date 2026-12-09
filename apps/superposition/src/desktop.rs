//! Tauri 3 + Chromium (CEF) desktop shell hosting the Superposition web UI (`web/dist`). The
//! UI reaches the host through one IPC command, `host_call`, which runs a
//! [`crate::host`] API method. It reads streamed window pixels from a token-guarded loopback
//! port ([`crate::remote::serve_desktop_window_stream`]), whose URL it finds in
//! `window.__SUPERPOSITION_FRAME_STREAM__`, or else from the `spwin` URI scheme
//! (`/window/frames`; CEF serves it as `http://spwin.localhost`).

#![allow(
    clippy::needless_pass_by_value,
    reason = "Tauri #[tauri::command] extractors require State<'_, T> and owned arguments"
)]

use sp_session::SessionController;

use tauri::http::{self, HeaderValue, StatusCode, header};

use crate::{
    ProductRuntime,
    host::{self, FRAMES_WAIT, FrameResponse, HostHandle, WindowStream},
};

/// The URI scheme that serves streamed window frames to the desktop UI.
const WINDOW_SCHEME: &str = "spwin";

/// Builds the Tauri application context once for the crate.
///
/// Keeping `tauri::generate_context!()` at a single call site avoids duplicate
/// `_EMBED_INFO_PLIST` symbols when linking the macOS binary and test target.
pub(crate) fn tauri_context() -> tauri::Context {
    tauri::generate_context!()
}

/// Runs one host API method, such as `snapshot` or `rack.add`, with JSON params. The wait runs
/// off the main thread, so a long call such as a plug-in scan never freezes the window.
#[tauri::command]
async fn host_call(
    host: tauri::State<'_, HostHandle>,
    method: String,
    params: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let host = host.inner().clone();
    tauri::async_runtime::spawn_blocking(move || host.call(&method, params))
        .await
        .map_err(|error| format!("host call did not finish: {error}"))?
}

/// Answers `GET spwin://…/window/frames?have=…` ([`WindowStream::frames`]), which may wait for
/// a frame. The scheme is a different origin from the app's own, so the response allows any
/// origin; only this window's pages reach it.
fn window_frames(
    windows: Option<&WindowStream>,
    request: &http::Request<Vec<u8>>,
) -> http::Response<Vec<u8>> {
    let response = windows.map_or(FrameResponse::NotFound, |windows| {
        windows.frames(request.uri().path(), request.uri().query(), FRAMES_WAIT)
    });
    let (status, body) = match response {
        FrameResponse::Pixels(body) => (StatusCode::OK, body),
        FrameResponse::Unchanged => (StatusCode::NO_CONTENT, Vec::new()),
        FrameResponse::NotFound => (StatusCode::NOT_FOUND, Vec::new()),
    };
    let mut response = http::Response::new(body);
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    response
}

/// Launches the Tauri 3 + Chromium (CEF) desktop window for Superposition.
pub(crate) fn run(
    controller: SessionController,
    runtime: Result<ProductRuntime, String>,
) -> Result<(), String> {
    let host_thread = host::spawn(controller, runtime)?;
    let windows = host_thread.windows();
    // Without the port the window still gets frames from `spwin`, one request each.
    let frame_stream = windows.clone().and_then(|windows| {
        crate::remote::serve_desktop_window_stream(windows)
            .inspect_err(|error| eprintln!("Superposition: {error}"))
            .ok()
    });
    let frame_stream_script = format!(
        "window.__SUPERPOSITION_FRAME_STREAM__ = {};",
        serde_json::Value::from(frame_stream)
    );
    let app = tauri::Builder::default()
        .runtime(tauri_runtime_cef::Cef::default())
        .manage(host_thread.handle())
        .register_asynchronous_uri_scheme_protocol(
            WINDOW_SCHEME,
            move |_context, request, responder| {
                // The request waits for a frame, so it must not hold the browser's thread.
                let windows = windows.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    responder.respond(window_frames(windows.as_ref(), &request));
                });
            },
        )
        .setup(|app| {
            tauri::WebviewWindowBuilder::new(
                app,
                "main",
                tauri::WebviewUrl::App("index.html".into()),
            )
            .initialization_script(frame_stream_script)
            .title("Superposition")
            .inner_size(1280.0, 800.0)
            .min_inner_size(960.0, 640.0)
            .resizable(true)
            .build()?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![host_call])
        .build(tauri_context());
    let app = match app {
        Ok(app) => app,
        Err(error) => {
            host_thread.shutdown();
            return Err(error.to_string());
        }
    };
    // `App::run` may exit the process without returning, so audio, workers, and the private
    // editor display stop here rather than after it.
    let mut host_thread = Some(host_thread);
    app.run(move |_handle, event| {
        if matches!(event, tauri::RunEvent::Exit)
            && let Some(host_thread) = host_thread.take()
        {
            host_thread.shutdown();
        }
    });
    Ok(())
}
