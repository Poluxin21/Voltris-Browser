#![cfg_attr(windows, windows_subsystem = "windows")]

mod pages;
mod store;

use store::Config;
use tao::{
    dpi::{PhysicalPosition, PhysicalSize},
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    window::{CursorIcon, ResizeDirection, WindowBuilder},
};
use wry::{
    BackgroundThrottlingPolicy, NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView,
    WebViewBuilder,
};

/// Height (physical px) of the browser chrome (tab bar + toolbar) at the top.
const UI_HEIGHT: u32 = 84;

/// Distance from a window edge (logical px) that counts as a resize handle.
const RESIZE_INSET: f64 = 6.0;

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Injected into every page: emits IPC only near a window edge (left/right/
/// bottom — the top belongs to the chrome) so the window can be resized from
/// the page area without per-pixel traffic.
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

#[derive(Debug, Clone, Copy)]
enum InternalPage {
    Settings,
    History,
    Logs,
}

/// A single browser tab: shared id, its content webview and last known state.
struct Tab {
    id: usize,
    webview: WebView,
    url: String,
    title: String,
}

#[derive(Debug)]
enum UserEvent {
    // Window management (borderless controls + edge resize)
    Minimize,
    ToggleMaximize,
    DragWindow,
    CloseWindow,
    EdgeMove(i32, i32),
    EdgeDown(i32, i32),

    // Startup handshake / tab lifecycle (UI owns ids and order)
    Ready,
    NewTab(usize, String),
    ActivateTab(usize),
    CloseTab(usize),

    // Navigation (acts on the active tab unless a tab id is given)
    Navigate(String),
    NavigateTab(usize, String),
    Back,
    Forward,
    Reload,

    // Internal pages + settings actions
    OpenInternal(InternalPage),
    SetConfig(String, bool),
    ClearCache,
    ClearHistory,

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

/// Parse a `cfg:*` message (without the `cfg:` prefix) from an internal page.
fn parse_cfg(rest: &str) -> Option<UserEvent> {
    match rest {
        "clearcache" => return Some(UserEvent::ClearCache),
        "clearhistory" => return Some(UserEvent::ClearHistory),
        _ => {}
    }
    let (sub, arg) = rest.split_once(':')?;
    match sub {
        "open" => match arg {
            "settings" => Some(UserEvent::OpenInternal(InternalPage::Settings)),
            "history" => Some(UserEvent::OpenInternal(InternalPage::History)),
            "logs" => Some(UserEvent::OpenInternal(InternalPage::Logs)),
            _ => None,
        },
        "set" => {
            let (key, value) = arg.split_once(':')?;
            Some(UserEvent::SetConfig(key.to_string(), value == "true"))
        }
        _ => None,
    }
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
            "menu" => match rest {
                "settings" => Some(UserEvent::OpenInternal(InternalPage::Settings)),
                "history" => Some(UserEvent::OpenInternal(InternalPage::History)),
                "logs" => Some(UserEvent::OpenInternal(InternalPage::Logs)),
                _ => None,
            },
            _ => None,
        }
    } else {
        match msg {
            "ready" => Some(UserEvent::Ready),
            "back" => Some(UserEvent::Back),
            "forward" => Some(UserEvent::Forward),
            "reload" => Some(UserEvent::Reload),
            _ => None,
        }
    }
}

/// URLs of the open tabs, in order, skipping internal/blank pages.
fn session_urls(tabs: &[Tab]) -> Vec<String> {
    tabs.iter()
        .map(|t| t.url.clone())
        .filter(|u| !u.is_empty() && !u.starts_with("about:") && !u.starts_with("data:"))
        .collect()
}

/// Show only the active tab's webview (sized to the content area), hide the
/// rest. Hidden webviews stay alive, so switching back is instant.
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

#[cfg(windows)]
fn windows_browser_args(cfg: &Config) -> String {
    // Reproduce wry's defaults (we override the whole arg string) and append ours.
    let mut a = String::from("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection");
    if cfg.autoplay {
        a.push_str(" --autoplay-policy=no-user-gesture-required");
    }
    if !cfg.hardware_acceleration {
        a.push_str(" --disable-gpu --disable-gpu-compositing");
    }
    a
}

fn build_tab<'a>(
    id: usize,
    url: &str,
    bounds: Rect,
    cfg: &Config,
    web_context: &'a mut WebContext,
    proxy: &EventLoopProxy<UserEvent>,
    window: &'a tao::window::Window,
) -> wry::Result<WebView> {
    let p_load = proxy.clone();
    let p_title = proxy.clone();
    let p_win = proxy.clone();
    let p_ipc = proxy.clone();

    let throttling = if cfg.suspend_background {
        BackgroundThrottlingPolicy::Suspend
    } else {
        BackgroundThrottlingPolicy::Throttle
    };

    #[allow(unused_mut)]
    let mut builder = WebViewBuilder::new_with_web_context(web_context)
        .with_url(url)
        .with_user_agent(USER_AGENT)
        .with_bounds(bounds)
        .with_autoplay(cfg.autoplay)
        .with_background_throttling(throttling)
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
            let _ = p_win.send_event(UserEvent::NavigateTab(id, url));
            NewWindowResponse::Deny
        })
        .with_ipc_handler(move |req: wry::http::Request<String>| {
            let body = req.body().as_str();
            if let Some((cmd, rest)) = body.split_once(':') {
                match cmd {
                    "cmove" => {
                        if let Some((x, y)) = parse_xy(rest) {
                            let _ = p_ipc.send_event(UserEvent::EdgeMove(x, y + UI_HEIGHT as i32));
                        }
                    }
                    "cdown" => {
                        if let Some((x, y)) = parse_xy(rest) {
                            let _ = p_ipc.send_event(UserEvent::EdgeDown(x, y + UI_HEIGHT as i32));
                        }
                    }
                    "cfg" => {
                        if let Some(ev) = parse_cfg(rest) {
                            let _ = p_ipc.send_event(ev);
                        }
                    }
                    _ => {}
                }
            }
        });

    #[cfg(windows)]
    {
        use wry::WebViewBuilderExtWindows;
        builder = builder.with_additional_browser_args(windows_browser_args(cfg));
    }

    builder.build_as_child(window)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = store::profile_dir();
    let mut config = store::load_config(&dir);
    // Webview/environment settings are fixed for the session (WebView2 shares
    // one environment per data dir), so new tabs always use the startup config;
    // changes to those settings take effect on the next launch.
    let startup_config = config.clone();
    store::log(&dir, "INFO", "starting Voltris");

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();

    let window = WindowBuilder::new()
        .with_title("Voltris")
        .with_decorations(false)
        .with_resizable(true)
        .with_inner_size(PhysicalSize::new(1280, 800))
        .build(&event_loop)?;

    let mut web_context = WebContext::new(Some(dir.clone()));

    let size = window.inner_size();
    let (ui_bounds, mut content_bounds) = layout(size.width, size.height);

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
            } => {
                store::write_session(&dir, &session_urls(&tabs));
                *control_flow = ControlFlow::Exit;
            }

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
                UserEvent::CloseWindow => {
                    store::write_session(&dir, &session_urls(&tabs));
                    *control_flow = ControlFlow::Exit;
                }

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

                UserEvent::Ready => {
                    let urls = if config.restore_session {
                        store::read_session(&dir)
                    } else {
                        Vec::new()
                    };
                    let _ = chrome.evaluate_script(&format!(
                        "window.__voltris&&window.__voltris.startup({});",
                        js_string(&urls.join("\n"))
                    ));
                    store::log(&dir, "INFO", "ready");
                }

                UserEvent::NewTab(id, url) => {
                    match build_tab(id, &url, content_bounds, &startup_config, &mut web_context, &proxy, &window) {
                        Ok(webview) => {
                            let _ = webview.set_visible(false); // shown on activate
                            tabs.push(Tab { id, webview, url: url.clone(), title: String::new() });
                            store::write_session(&dir, &session_urls(&tabs));
                            store::log(&dir, "INFO", &format!("tab {id} opened: {url}"));
                        }
                        Err(e) => {
                            eprintln!("Voltris: erro ao criar aba: {e}");
                            store::log(&dir, "ERROR", &format!("create tab: {e}"));
                        }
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
                        store::write_session(&dir, &session_urls(&tabs));
                        store::log(&dir, "INFO", &format!("tab {id} closed"));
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

                UserEvent::OpenInternal(page) => {
                    if let Some(tab) = tabs.iter().find(|t| Some(t.id) == active_id) {
                        let html = match page {
                            InternalPage::Settings => pages::settings_html(&config),
                            InternalPage::History => pages::history_html(&store::read_history(&dir, 500)),
                            InternalPage::Logs => pages::logs_html(&store::read_log(&dir, 400)),
                        };
                        let _ = tab.webview.load_html(&html);
                    }
                }
                UserEvent::SetConfig(key, value) => {
                    config.set(&key, value);
                    store::save_config(&dir, &config);
                    store::log(&dir, "INFO", &format!("set {key}={value}"));
                }
                UserEvent::ClearCache => {
                    for tab in &tabs {
                        let _ = tab.webview.clear_all_browsing_data();
                    }
                    store::log(&dir, "INFO", "cleared browsing data");
                }
                UserEvent::ClearHistory => {
                    store::clear_history(&dir);
                    store::log(&dir, "INFO", "cleared history");
                }

                UserEvent::TabLoadStarted(id, url) => {
                    if let Some(t) = tabs.iter_mut().find(|t| t.id == id) {
                        t.url = url.clone();
                    }
                    let _ = chrome.evaluate_script(&format!(
                        "window.__voltris&&window.__voltris.onLoad({id},true,{});",
                        js_string(&url)
                    ));
                }
                UserEvent::TabLoadFinished(id, url) => {
                    let mut title = String::new();
                    if let Some(t) = tabs.iter_mut().find(|t| t.id == id) {
                        t.url = url.clone();
                        title = t.title.clone();
                    }
                    if !url.is_empty() && !url.starts_with("about:") && !url.starts_with("data:") {
                        store::append_history(&dir, &url, &title);
                    }
                    store::write_session(&dir, &session_urls(&tabs));
                    let _ = chrome.evaluate_script(&format!(
                        "window.__voltris&&window.__voltris.onLoad({id},false,{});",
                        js_string(&url)
                    ));
                }
                UserEvent::TabTitle(id, title) => {
                    if let Some(t) = tabs.iter_mut().find(|t| t.id == id) {
                        t.title = title.clone();
                    }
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
