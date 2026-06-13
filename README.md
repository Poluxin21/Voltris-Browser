# 🌐 Voltris Browser

Voltris is an experimental, **lightweight** web browser built with **Rust**,
using **Tao** for the window/event loop and **Wry** for WebView rendering.

The whole browser is a single native binary. The browser chrome (tabs,
toolbar, address bar) is a plain HTML/CSS/JS file (`src/ui.html`) that is
**embedded directly into the executable** — there is no Node.js process and no
dev server running at runtime. The page you visit lives in a second webview
below the chrome.

> Goal: stay close to the memory footprint of the system WebView while keeping
> the UI fully customizable in plain JavaScript.

---

## 🚀 Architecture

| Piece          | Role                                                      |
| -------------- | -------------------------------------------------------- |
| **Rust core**  | Window, event loop, two webviews, navigation glue        |
| **Tao**        | Window & event loop                                      |
| **Wry**        | WebView (system WebView2 / WebKitGTK / WKWebView)        |
| **`src/ui.html`** | The browser chrome — embedded in the binary, no build |

Two child webviews share one window:

- **chrome webview** (top, `UI_HEIGHT` px) — loads `src/ui.html`
- **content webview** (below) — loads the actual web page

They talk over Wry's IPC bridge:

- UI → core: `window.ipc.postMessage("navigate:<url>")` and `"reload"`
- core → UI: `window.__voltris.onLoad(loading, url)` / `onTitle(title)`

---

## 📦 Requirements

* **Rust** (edition 2024 — Rust 1.85+)
* Platform WebView libraries:
  * **Windows**: WebView2 Runtime (preinstalled on Windows 10/11)
  * **Linux**: `webkit2gtk-4.1` (e.g. `libwebkit2gtk-4.1-dev` on Debian/Ubuntu)
  * **macOS**: nothing extra (system WebKit)

> Node.js is **not** required to run Voltris. It is only needed if you want to
> work on the optional React UI in `ui/` (see below).

---

## ▶️ Run

```bash
git clone https://github.com/Poluxin21/Voltris-Browser
cd Voltris-Browser
cargo run --release
```

That's it — no separate terminal, no `yarn dev`.

---

## 🎨 Customizing the UI

The entire browser chrome is `src/ui.html`. Edit it with plain HTML/CSS/JS and
rebuild (`cargo run`). It is embedded at compile time via `include_str!`, so
any change ships inside the binary.

Available bridge API from your JS:

```js
// send commands to the Rust core
window.ipc.postMessage("navigate:https://example.com");
window.ipc.postMessage("reload");

// receive updates from the core (implement these)
window.__voltris = {
  onLoad(loading, url) { /* loading started/finished */ },
  onTitle(title)       { /* page title changed */ },
};
```

---

## 🗂️ Project structure

```
Voltris-Browser/
├─ src/
│  ├─ main.rs      # Rust core (Tao + Wry)
│  └─ ui.html      # embedded browser chrome (edit me!)
├─ ui/             # OPTIONAL legacy React/Vite UI (not used at runtime)
├─ Cargo.toml
└─ README.md
```

### About `ui/`

The original chrome was a React + Vite app loaded from `http://localhost:5173`.
That required a Node dev server to be running, which made startup slow and
fragile. The default chrome is now the embedded `src/ui.html`. The React app is
kept in `ui/` for reference / future use, but it is **not** part of the
shipped browser.

---

## 📜 License

MIT
