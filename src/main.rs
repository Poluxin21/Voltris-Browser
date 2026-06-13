#![cfg_attr(windows, windows_subsystem = "windows")]

use std::sync::{Arc, Mutex};
use tao::{
    dpi::{PhysicalPosition, PhysicalSize},
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::WindowBuilder,
};
use wry::{NewWindowResponse, PageLoadEvent, Rect, WebViewBuilder};

/// Height (in physical pixels) reserved at the top of the window for the
/// browser chrome (tab bar + toolbar). The page content webview lives below it.
const UI_HEIGHT: u32 = 92;

/// A modern desktop Chrome user agent. Several large sites (YouTube, X/Twitter,
/// etc.) serve a broken or blank page to the default WebView user agent, so we
/// present ourselves as a mainstream browser to get the full experience.
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Messages sent from the various webview callbacks (which run before the
/// other webview exists) back into the event loop, where both webviews are in
/// scope and can be driven safely.
#[derive(Debug)]
enum UserEvent {
    /// Load a URL in the content webview (e.g. a link that wanted a new window).
    Navigate(String),
    /// The content webview started loading the given URL.
    LoadStarted(String),
    /// The content webview finished loading the given URL.
    LoadFinished(String),
    /// The content webview's document title changed.
    TitleChanged(String),
}

/// Encode a string as a JavaScript string literal (quotes included) so it can
/// be safely interpolated into an `evaluate_script` call.
fn js_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '<' => out.push_str("\\u003c"), // avoid breaking out of any context
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Compute the bounds of the chrome (UI) and content webviews for a given
/// window size.
fn layout(width: u32, height: u32) -> (Rect, Rect) {
    let ui_bounds = Rect {
        position: PhysicalPosition::new(0, 0).into(),
        size: PhysicalSize::new(width, UI_HEIGHT).into(),
    };
    let content_bounds = Rect {
        position: PhysicalPosition::new(0, UI_HEIGHT as i32).into(),
        size: PhysicalSize::new(width, height.saturating_sub(UI_HEIGHT)).into(),
    };
    (ui_bounds, content_bounds)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();

    let window = WindowBuilder::new()
        .with_title("Voltris")
        .with_inner_size(PhysicalSize::new(1280, 800))
        .build(&event_loop)?;

    let size = window.inner_size();
    let (ui_bounds, content_bounds) = layout(size.width, size.height);

    // --- content webview: the actual web page ---
    let p_load = event_loop.create_proxy();
    let p_title = event_loop.create_proxy();
    let p_window = event_loop.create_proxy();

    let webview_content = WebViewBuilder::new()
        .with_url("https://www.google.com")
        .with_user_agent(USER_AGENT)
        .with_bounds(content_bounds)
        .with_on_page_load_handler(move |event, url| {
            let _ = match event {
                PageLoadEvent::Started => p_load.send_event(UserEvent::LoadStarted(url)),
                PageLoadEvent::Finished => p_load.send_event(UserEvent::LoadFinished(url)),
            };
        })
        .with_document_title_changed_handler(move |title| {
            let _ = p_title.send_event(UserEvent::TitleChanged(title));
        })
        .with_new_window_req_handler(move |url, _features| {
            // Links/JS asking for a new window are redirected into the same
            // content view instead, so nothing silently fails to open.
            let _ = p_window.send_event(UserEvent::Navigate(url));
            NewWindowResponse::Deny
        })
        .build_as_child(&window)?;

    let webview_content = Arc::new(Mutex::new(webview_content));

    // --- UI webview: the browser chrome, embedded directly in the binary ---
    // No external dev server is required: the chrome ships inside the
    // executable and starts instantly. Customize it by editing `src/ui.html`.
    let content_for_ipc = Arc::clone(&webview_content);
    let webview_ui = WebViewBuilder::new()
        .with_html(include_str!("ui.html"))
        .with_bounds(ui_bounds)
        .with_devtools(false)
        .with_ipc_handler(move |req: wry::http::Request<String>| {
            let msg = req.body().as_str();
            if let Some(url) = msg.strip_prefix("navigate:") {
                if let Ok(wv) = content_for_ipc.lock() {
                    if let Err(e) = wv.load_url(url) {
                        eprintln!("Voltris: erro ao carregar URL: {e}");
                    }
                }
            } else if msg == "reload" {
                if let Ok(wv) = content_for_ipc.lock() {
                    let _ = wv.evaluate_script("location.reload()");
                }
            }
        })
        .build_as_child(&window)?;

    let webview_ui = Arc::new(Mutex::new(webview_ui));

    // Some platforms only apply child-webview bounds after a resize event, so
    // nudge the window once to guarantee a correct first layout.
    window.set_inner_size(PhysicalSize::new(size.width + 1, size.height));

    let content_for_loop = Arc::clone(&webview_content);
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *control_flow = ControlFlow::Exit,

            Event::WindowEvent {
                event: WindowEvent::Resized(new_size),
                ..
            } => {
                let (ui_b, content_b) = layout(new_size.width, new_size.height);
                if let Ok(wv) = webview_ui.lock() {
                    let _ = wv.set_bounds(ui_b);
                }
                if let Ok(wv) = content_for_loop.lock() {
                    let _ = wv.set_bounds(content_b);
                }
            }

            Event::UserEvent(ue) => match ue {
                UserEvent::Navigate(url) => {
                    if let Ok(wv) = content_for_loop.lock() {
                        let _ = wv.load_url(&url);
                    }
                }
                UserEvent::LoadStarted(url) => {
                    if let Ok(wv) = webview_ui.lock() {
                        let _ = wv.evaluate_script(&format!(
                            "window.__voltris&&window.__voltris.onLoad(true,{});",
                            js_string(&url)
                        ));
                    }
                }
                UserEvent::LoadFinished(url) => {
                    if let Ok(wv) = webview_ui.lock() {
                        let _ = wv.evaluate_script(&format!(
                            "window.__voltris&&window.__voltris.onLoad(false,{});",
                            js_string(&url)
                        ));
                    }
                }
                UserEvent::TitleChanged(title) => {
                    if let Ok(wv) = webview_ui.lock() {
                        let _ = wv.evaluate_script(&format!(
                            "window.__voltris&&window.__voltris.onTitle({});",
                            js_string(&title)
                        ));
                    }
                }
            },

            _ => (),
        }
    });
}
