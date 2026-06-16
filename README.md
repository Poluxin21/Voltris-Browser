# 🌐 Voltris Browser

Voltris is an experimental, **lightweight** web browser built with **Rust**,
using **Tao** for the window/event loop and **Wry** for the system WebView
(WebView2 on Windows, WebKitGTK on Linux, WKWebView on macOS).

It deliberately reuses the operating system's WebView instead of bundling a
full Chromium, so it stays close to the memory footprint of the system engine
while remaining fully up to date and able to open any site.

The browser chrome (tabs, toolbar, window controls) is a single
HTML/CSS/JS file (`src/ui.html`) **embedded into the executable** — no Node.js
and no dev server at runtime. Customize it in plain JavaScript.

---

## ✨ What works

- **Frameless, Chrome-style window** — tabs sit at the very top with custom
  minimize/maximize/close buttons; the window is draggable and resizable from
  its edges. No wasted titlebar band.
- **Real multi-tab** — each tab is its own WebView. Switching tabs is instant
  and preserves page state (scroll, forms, video) instead of reloading.
- **Persistent profile** — cookies, logins, cache and localStorage are stored
  on disk and shared across tabs, so you stay logged in between runs.
- **Compatible** — a modern Chrome user agent so sites like YouTube and X load
  normally; `target=_blank` / `window.open` links open in the same tab.
- **Address bar** with search fallback, real back/forward/reload history.

---

## 🏗️ Architecture

One frameless window hosts two kinds of child webview:

- **chrome** (top `UI_HEIGHT` px) — loads `src/ui.html`
- **content** — one per tab; only the active one is visible

State lives entirely in the Tao event loop. The UI owns tab ids/order; Rust
owns the actual webviews, keyed by id. They talk over Wry IPC:

```
UI  -> core   window.ipc.postMessage(...)
  win:min | win:max | win:drag | win:close      window controls
  hmove:x,y | hdown:x,y                          edge resize (chrome)
  newtab:<id>:<url> | activate:<id> | closetab:<id>
  navigate:<url> | back | forward | reload

core -> UI    window.__voltris.*
  onLoad(tabId, loading, url)                    load start/finish + final url
  onTitle(tabId, title)                          document title changed
```

Content tabs also inject a tiny edge-detection script so the window can be
resized from the page area too (only fires IPC near an edge — no per-pixel
traffic).

---

## 📦 Requirements

* **Rust** (edition 2024 — Rust 1.85+)
* **Windows**: the MSVC toolchain (`stable-x86_64-pc-windows-msvc`) + WebView2
  Runtime (preinstalled on Win 10/11). The GNU toolchain is **not** supported
  (it fails with `dlltool.exe not found`).
* **Linux**: `libwebkit2gtk-4.1-dev` (X11; child webviews need X11, not Wayland)
* **macOS**: nothing extra

> Node.js is **not** required to run Voltris.

---

## ▶️ Run

```bash
git clone https://github.com/Poluxin21/Voltris-Browser
cd Voltris-Browser
cargo run --release
```

The profile is stored at:

| OS      | Path                                         |
| ------- | -------------------------------------------- |
| Windows | `%LOCALAPPDATA%\Voltris`                     |
| macOS   | `~/Library/Application Support/Voltris`      |
| Linux   | `$XDG_DATA_HOME/Voltris` or `~/.local/share` |

---

## 🎨 Customizing the UI

Everything you see is `src/ui.html`. Edit it with plain HTML/CSS/JS and run
`cargo run` again — it is embedded at compile time via `include_str!`.

---

## 🗺️ Roadmap

A browser is more than an address bar. Planned, in rough priority order:

1. **History** page/UI backed by a small on-disk store.
2. **Settings** page (home page, search engine, clear-data button — Wry already
   exposes `clear_all_browsing_data`).
3. **Password manager / autofill** (WebView2 form & password autosave; a
   cross-platform fallback later).
4. **Downloads** UI (`with_download_started_handler`).
5. **Memory**: discard/suspend background tabs after inactivity to claw back
   the per-tab WebView cost.

---

## 🗂️ Project structure

```
Voltris-Browser/
├─ src/
│  ├─ main.rs      # Rust core: window, event loop, tabs, IPC
│  └─ ui.html      # embedded browser chrome (edit me!)
├─ ui/             # OPTIONAL legacy React/Vite UI (not used at runtime)
├─ Cargo.toml
└─ README.md
```

---

## 📜 License

MIT
