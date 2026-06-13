#![cfg_attr(windows, windows_subsystem = "windows")]

use std::path::PathBuf;
use tao::{
    dpi::{PhysicalPosition, PhysicalSize},
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    window::{CursorIcon, ResizeDirection, WindowBuilder},
};
use wry::{NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder};

/// Height (in physical pixels) reserved at the top of the window for the
/// browser chrome (tab bar + toolbar). The page content lives below it.
const UI_HEIGHT: u32 = 84;

/// Distance from a window edge (logical px) that counts as a resize handle.
const RESIZE_INSET: f64 = 6.0;

/// A modern desktop Chrome user agent. Several large sites (YouTube, X/Twitter,
/// etc.) serve a broken page to the default WebView user agent, so we present
/// ourselves as a mainstream browser.
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Injected into every page of every content tab. It only emits an IPC message
/// when the cursor is near a window edge (left/right/bottom — the top belongs to
/// the chrome), so there is no per-pixel IPC traffic in the middle of a page.
const CONTENT_RESIZE_JS: &str = r#"
(function () {
  if (window.__voltrisResize) return;
  window.__voltrisResize = true;
  var INSET = 6, onEdge = false;
  function near(e) {
    var x = e.clientX, y = e.clientY, w = window.innerWidth, h = window.innerHeight;
    return x < INSET || x > w - INSET || y > h - INSET;
  }
  document.addEventListener('mousemove', function (e) {
    var n = near(e);
    if (n) { window.ipc && window.ipc.postMessage('cmove:' + e.clientX + ',' + e.clientY); onEdge = true; }
    else if (onEdge) { window.ipc && window.ipc.postMessage('cmove:-1,-1'); onEdge = false; }
  }, true);
  document.addEventListener('mousedown', function (e) {
    if (e.button === 0 && near(e)) { window.ipc && window.ipc.postMessage('cdown:' + e.clientX + ',' + e.clientY); }
  }, true);
})();
"#;

/// A single browser tab: an id shared with the UI plus its own content webview.
struct Tab {
    id: usize,
    webview: WebView,
}

/// Messages sent from the webview callbacks (which can't touch the other
/// webviews directly) into the event loop, where all state lives.
#[derive(Debug)]
enum UserEvent {
    // Window management (borderless window controls + resize)
    Minimize,
    ToggleMaximize,
    DragWindow,
    CloseWindow,
    EdgeMove(i32, i32),  // cursor position in window coords (-1,-1 = leave)
    EdgeDown(i32, i32),  // mouse down in window coords -> start resize

    // Tab lifecycle (the UI owns ids and order; Rust owns the webviews)
    NewTab(usize, String),
    ActivateTab(usize),
    CloseTab(usize),

    // Navigation, always acting on the active tab unless a tab id is given
    Navigate(String),
    NavigateTab(usize, String),
    Back,
    Forward,
    Reload,

    // Reported from a content webview back to the UI
    TabLoadStarted(usize, String),
    TabLoadFinished(usize, String),
    TabTitle(usize, String),
}

/// Encode a string as a JavaScript string literal (quotes included).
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
            '<' => out.push_str("\\u003c"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Bounds of the chrome (top strip) and the content area for a window size.
fn layout(width: u32, height: u32) -> (Rect, Rect) {
    let ui = Rect {
        position: PhysicalPosition::new(0, 0).into(),
        size: PhysicalSize::new(width, UI_HEIGHT).into(),
    };
    let content = Rect {
        position: PhysicalPosition::new(0, UI_HEIGHT as i32).into(),
        size: PhysicalSize::new(width, height.saturating_sub(UI_HEIGHT)).into(),
    };
    (ui, content)
}

/// Which resize direction (if any) a point near the window border maps to.
fn hit_test(size: PhysicalSize<u32>, x: i32, y: i32, scale: f64) -> Option<ResizeDirection> {
    let inset = (RESIZE_INSET * scale) as i32;
    let w = size.width as i32;
    let h = size.height as i32;
    let left = x < inset;
    let right = x >= w - inset;
    let top = y < inset;
    let bottom = y >= h - inset;
    use ResizeDirection::*;
    Some(match (top, bottom, left, right) {
        (true, _, true, _) => NorthWest,
        (true, _, _, true) => NorthEast,
        (_, true, true, _) => SouthWest,
        (_, true, _, true) => SouthEast,
        (true, ..) => North,
        (_, true, ..) => South,
        (_, _, true, _) => West,
        (_, _, _, true) => East,
        _ => return None,
    })
}

fn cursor_for(dir: ResizeDirection) -> CursorIcon {
    use ResizeDirection::*;
    match dir {
        West => CursorIcon::WResize,
        East => CursorIcon::EResize,
        North => CursorIcon::NResize,
        South => CursorIcon::SResize,
        NorthWest => CursorIcon::NwResize,
        NorthEast => CursorIcon::NeResize,
        SouthWest => CursorIcon::SwResize,
        SouthEast => CursorIcon::SeResize,
    }
}

fn parse_xy(s: &str) -> Option<(i32, i32)> {
    let (a, b) = s.split_once(',')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

/// Translate a message coming from the chrome webview into a [`UserEvent`].
fn parse_chrome_msg(msg: &str) -> Option<UserEvent> {
    if let Some((cmd, rest)) = msg.split_once(':') {
        match cmd {
            "win" => match rest {
                "min" => Some(UserEvent::Minimize),
                "max" => Some(UserEvent::ToggleMaximize),
                "drag" => Some(UserEvent::DragWindow),
                "close" => Some(UserEvent::CloseWindow),
                _ => None,
            },
            "hmove" => parse_xy(rest).map(|(x, y)| UserEvent::EdgeMove(x, y)),
            "hdown" => parse_xy(rest).map(|(x, y)| UserEvent::EdgeDown(x, y)),
            "navigate" => Some(UserEvent::Navigate(rest.to_string())),
            "activate" => rest.parse().ok().map(UserEvent::ActivateTab),
            "closetab" => rest.parse().ok().map(UserEvent::CloseTab),
            "newtab" => {
                let (id, url) = rest.split_once(':')?;
                Some(UserEvent::NewTab(id.parse().ok()?, url.to_string()))
            }
            _ => None,
        }
    } else {
        match msg {
            "back" => Some(UserEvent::Back),
            "forward" => Some(UserEvent::Forward),
            "reload" => Some(UserEvent::Reload),
            _ => None,
        }
    }
}

/// Persistent profile directory so cookies, logins, cache and localStorage
/// survive restarts (shared by every tab, like a normal browser profile).
fn profile_dir() -> PathBuf {
    let base: Option<PathBuf> = {
        #[cfg(target_os = "windows")]
        {
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        }
        #[cfg(target_os = "macos")]
        {
            std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        }
    };
    base.unwrap_or_else(std::env::temp_dir).join("Voltris")
}

/// Show only the active tab's webview (sized to the content area) and hide the
/// rest. Hidden webviews keep running, so switching back is instant.
fn set_active(tabs: &[Tab], active: Option<usize>, content: Rect) {
    for tab in tabs {
        let visible = Some(tab.id) == active;
        let _ = tab.webview.set_visible(visible);
        if visible {
            let _ = tab.webview.set_bounds(content);
            let _ = tab.webview.focus();
        }
    }
}

fn build_tab<'a>(
    id: usize,
    url: &str,
    bounds: Rect,
    web_context: &'a mut WebContext,
    proxy: &EventLoopProxy<UserEvent>,
    window: &'a tao::window::Window,
) -> wry::Result<WebView> {
    let p_load = proxy.clone();
    let p_title = proxy.clone();
    let p_win = proxy.clone();
    let p_ipc = proxy.clone();

    WebViewBuilder::new_with_web_context(web_context)
        .with_url(url)
        .with_user_agent(USER_AGENT)
        .with_bounds(bounds)
        .with_initialization_script(CONTENT_RESIZE_JS)
        .with_on_page_load_handler(move |event, url| {
            let _ = match event {
                PageLoadEvent::Started => p_load.send_event(UserEvent::TabLoadStarted(id, url)),
                PageLoadEvent::Finished => p_load.send_event(UserEvent::TabLoadFinished(id, url)),
            };
        })
        .with_document_title_changed_handler(move |title| {
            let _ = p_title.send_event(UserEvent::TabTitle(id, title));
        })
        .with_new_window_req_handler(move |url, _| {
            // Open new-window/target=_blank requests in the same tab.
            let _ = p_win.send_event(UserEvent::NavigateTab(id, url));
            NewWindowResponse::Deny
        })
        .with_ipc_handler(move |req: wry::http::Request<String>| {
            if let Some((cmd, rest)) = req.body().as_str().split_once(':') {
                if let Some((x, y)) = parse_xy(rest) {
                    let _ = match cmd {
                        "cmove" => p_ipc.send_event(UserEvent::EdgeMove(x, y + UI_HEIGHT as i32)),
                        "cdown" => p_ipc.send_event(UserEvent::EdgeDown(x, y + UI_HEIGHT as i32)),
                        _ => Ok(()),
                    };
                }
            }
        })
        .build_as_child(window)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();

    let window = WindowBuilder::new()
        .with_title("Voltris")
        .with_decorations(false)
        .with_resizable(true)
        .with_inner_size(PhysicalSize::new(1280, 800))
        .build(&event_loop)?;

    let data_dir = profile_dir();
    let _ = std::fs::create_dir_all(&data_dir);
    let mut web_context = WebContext::new(Some(data_dir));

    let size = window.inner_size();
    let (ui_bounds, mut content_bounds) = layout(size.width, size.height);

    // The chrome: tabs + toolbar + window controls, embedded in the binary.
    let p_chrome = event_loop.create_proxy();
    let chrome = WebViewBuilder::new()
        .with_html(include_str!("ui.html"))
        .with_bounds(ui_bounds)
        .with_devtools(false)
        .with_accept_first_mouse(true)
        .with_ipc_handler(move |req: wry::http::Request<String>| {
            if let Some(ev) = parse_chrome_msg(req.body().as_str()) {
                let _ = p_chrome.send_event(ev);
            }
        })
        .build_as_child(&window)?;

    // Nudge a resize so the child webviews lay out correctly on first paint.
    window.set_inner_size(PhysicalSize::new(size.width + 1, size.height));

    let proxy = event_loop.create_proxy();
    let mut tabs: Vec<Tab> = Vec::new();
    let mut active_id: Option<usize> = None;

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
                let (ui, content) = layout(new_size.width, new_size.height);
                content_bounds = content;
                let _ = chrome.set_bounds(ui);
                set_active(&tabs, active_id, content_bounds);
            }

            Event::UserEvent(ue) => match ue {
                UserEvent::Minimize => window.set_minimized(true),
                UserEvent::ToggleMaximize => window.set_maximized(!window.is_maximized()),
                UserEvent::DragWindow => {
                    let _ = window.drag_window();
                }
                UserEvent::CloseWindow => *control_flow = ControlFlow::Exit,

                UserEvent::EdgeMove(x, y) => {
                    let icon = if x < 0 {
                        CursorIcon::Default
                    } else {
                        hit_test(window.inner_size(), x, y, window.scale_factor())
                            .map(cursor_for)
                            .unwrap_or(CursorIcon::Default)
                    };
                    window.set_cursor_icon(icon);
                }
                UserEvent::EdgeDown(x, y) => {
                    if let Some(dir) = hit_test(window.inner_size(), x, y, window.scale_factor()) {
                        let _ = window.drag_resize_window(dir);
                    }
                }

                UserEvent::NewTab(id, url) => {
                    match build_tab(id, &url, content_bounds, &mut web_context, &proxy, &window) {
                        Ok(webview) => {
                            tabs.push(Tab { id, webview });
                            active_id = Some(id);
                            set_active(&tabs, active_id, content_bounds);
                        }
                        Err(e) => eprintln!("Voltris: erro ao criar aba: {e}"),
                    }
                }
                UserEvent::ActivateTab(id) => {
                    active_id = Some(id);
                    set_active(&tabs, active_id, content_bounds);
                }
                UserEvent::CloseTab(id) => {
                    if let Some(pos) = tabs.iter().position(|t| t.id == id) {
                        tabs.remove(pos); // dropping the WebView destroys it
                        if active_id == Some(id) {
                            active_id = None; // the UI will activate the next tab
                        }
                    }
                }

                UserEvent::Navigate(url) => {
                    if let Some(tab) = tabs.iter().find(|t| Some(t.id) == active_id) {
                        let _ = tab.webview.load_url(&url);
                    }
                }
                UserEvent::NavigateTab(id, url) => {
                    if let Some(tab) = tabs.iter().find(|t| t.id == id) {
                        let _ = tab.webview.load_url(&url);
                    }
                }
                UserEvent::Back => {
                    if let Some(tab) = tabs.iter().find(|t| Some(t.id) == active_id) {
                        let _ = tab.webview.evaluate_script("history.back()");
                    }
                }
                UserEvent::Forward => {
                    if let Some(tab) = tabs.iter().find(|t| Some(t.id) == active_id) {
                        let _ = tab.webview.evaluate_script("history.forward()");
                    }
                }
                UserEvent::Reload => {
                    if let Some(tab) = tabs.iter().find(|t| Some(t.id) == active_id) {
                        let _ = tab.webview.reload();
                    }
                }

                UserEvent::TabLoadStarted(id, url) => {
                    let _ = chrome.evaluate_script(&format!(
                        "window.__voltris&&window.__voltris.onLoad({id},true,{});",
                        js_string(&url)
                    ));
                }
                UserEvent::TabLoadFinished(id, url) => {
                    let _ = chrome.evaluate_script(&format!(
                        "window.__voltris&&window.__voltris.onLoad({id},false,{});",
                        js_string(&url)
                    ));
                }
                UserEvent::TabTitle(id, title) => {
                    let _ = chrome.evaluate_script(&format!(
                        "window.__voltris&&window.__voltris.onTitle({id},{});",
                        js_string(&title)
                    ));
                }
            },

            _ => (),
        }
    });
}
