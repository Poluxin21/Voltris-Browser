//! Internal pages (settings / history / logs) rendered as self-contained HTML
//! and shown in the active tab via `WebView::load_html`. They talk back to the
//! core with `window.ipc.postMessage("cfg:...")`.

use crate::store::Config;

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

const STYLE: &str = r#"
  :root{--bg:#1a1a1a;--surface:#232323;--surface2:#2f2f2f;--primary:#ff4336;--text:#f5f5f5;--muted:#9aa0a6;}
  *{box-sizing:border-box;}
  body{margin:0;background:var(--bg);color:var(--text);font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif;font-size:14px;}
  .wrap{max-width:760px;margin:0 auto;padding:32px 24px 64px;}
  h1{font-size:22px;font-weight:600;margin:0 0 4px;}
  .sub{color:var(--muted);margin:0 0 24px;font-size:13px;}
  .nav{display:flex;gap:8px;margin-bottom:24px;}
  .nav a{color:var(--muted);text-decoration:none;padding:6px 12px;border-radius:8px;background:var(--surface);cursor:pointer;}
  .nav a.active,.nav a:hover{background:var(--surface2);color:var(--text);}
  .card{background:var(--surface);border-radius:12px;padding:4px 18px;margin-bottom:18px;}
  .row{display:flex;align-items:center;justify-content:space-between;padding:16px 0;border-bottom:1px solid rgba(255,255,255,0.06);}
  .row:last-child{border-bottom:none;}
  .row .label{font-weight:500;}
  .row .desc{color:var(--muted);font-size:12px;margin-top:3px;max-width:520px;}
  .btn{background:var(--surface2);color:var(--text);border:none;border-radius:8px;padding:8px 16px;cursor:pointer;font:inherit;}
  .btn:hover{background:#3a3a3a;}
  .btn.danger:hover{background:#e81123;color:#fff;}
  .switch{position:relative;width:44px;height:24px;flex:0 0 auto;}
  .switch input{opacity:0;width:0;height:0;}
  .slider{position:absolute;inset:0;background:#555;border-radius:24px;transition:.15s;cursor:pointer;}
  .slider:before{content:"";position:absolute;width:18px;height:18px;left:3px;top:3px;background:#fff;border-radius:50%;transition:.15s;}
  input:checked + .slider{background:var(--primary);}
  input:checked + .slider:before{transform:translateX(20px);}
  .hint{color:var(--muted);font-size:12px;margin:-6px 0 18px;}
  ul.hist{list-style:none;padding:0;margin:0;}
  ul.hist li{padding:11px 14px;border-radius:8px;}
  ul.hist li:hover{background:var(--surface);}
  ul.hist a{color:var(--text);text-decoration:none;display:block;}
  ul.hist .u{color:var(--muted);font-size:12px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;}
  ul.hist .t{font-size:11px;color:#6b7075;}
  pre{background:#000;border-radius:10px;padding:16px;overflow:auto;font-size:12px;line-height:1.5;color:#cfd2d6;white-space:pre-wrap;}
  .empty{color:var(--muted);padding:30px 0;text-align:center;}
"#;

const NAV_SCRIPT: &str = r#"
  function nav(p){ if(window.ipc) window.ipc.postMessage('cfg:open:'+p); }
  function setCfg(k,v){ if(window.ipc) window.ipc.postMessage('cfg:set:'+k+':'+(v?'true':'false')); }
  function act(a){ if(window.ipc) window.ipc.postMessage('cfg:'+a); }
"#;

fn nav(active: &str) -> String {
    let item = |id: &str, label: &str| {
        let cls = if id == active { "active" } else { "" };
        format!("<a class=\"{cls}\" onclick=\"nav('{id}')\">{label}</a>")
    };
    format!(
        "<div class=\"nav\">{}{}{}</div>",
        item("settings", "Configurações"),
        item("history", "Histórico"),
        item("logs", "Logs")
    )
}

fn toggle(key: &str, label: &str, desc: &str, on: bool, note: &str) -> String {
    let checked = if on { "checked" } else { "" };
    let note = if note.is_empty() {
        String::new()
    } else {
        format!("<div class=\"desc\">{}</div>", esc(note))
    };
    format!(
        "<div class=\"row\"><div><div class=\"label\">{label}</div><div class=\"desc\">{desc}</div>{note}</div>\
         <label class=\"switch\"><input type=\"checkbox\" {checked} onchange=\"setCfg('{key}',this.checked)\"><span class=\"slider\"></span></label></div>",
        label = esc(label),
        desc = esc(desc),
    )
}

fn shell(title: &str, active: &str, body: &str) -> String {
    format!(
        "<!doctype html><html lang=\"pt-BR\"><head><meta charset=\"UTF-8\"><title>{title}</title>\
         <style>{STYLE}</style></head><body><div class=\"wrap\">{nav}{body}</div>\
         <script>{NAV_SCRIPT}</script></body></html>",
        title = esc(title),
        nav = nav(active),
    )
}

pub fn settings_html(cfg: &Config) -> String {
    let body = format!(
        "<h1>Configurações</h1><p class=\"sub\">voltris://settings</p>\
         <div class=\"card\">{restore}{autoplay}{suspend}{hwaccel}</div>\
         <div class=\"card\">\
           <div class=\"row\"><div><div class=\"label\">Limpar cache e dados de navegação</div>\
             <div class=\"desc\">Cookies, cache e armazenamento local de todas as abas.</div></div>\
             <button class=\"btn danger\" onclick=\"act('clearcache')\">Limpar dados</button></div>\
           <div class=\"row\"><div><div class=\"label\">Limpar histórico</div>\
             <div class=\"desc\">Apaga a lista de páginas visitadas.</div></div>\
             <button class=\"btn danger\" onclick=\"act('clearhistory')\">Limpar histórico</button></div>\
         </div>",
        restore = toggle(
            "restore_session",
            "Restaurar sessão ao abrir",
            "Reabre todas as abas que estavam abertas da última vez (estilo Opera).",
            cfg.restore_session,
            ""
        ),
        autoplay = toggle(
            "autoplay",
            "Reprodução automática de mídia",
            "Desligado mantém abas em segundo plano leves (não inicia vídeos sozinho).",
            cfg.autoplay,
            "Requer reiniciar o navegador."
        ),
        suspend = toggle(
            "suspend_background",
            "Suspender abas em segundo plano",
            "Mais economia de memória/CPU; pode pausar totalmente abas ocultas.",
            cfg.suspend_background,
            "Requer reiniciar o navegador."
        ),
        hwaccel = toggle(
            "hardware_acceleration",
            "Aceleração por hardware (GPU)",
            "Usa a GPU para renderizar. Desligar economiza memória, mas piora vídeo.",
            cfg.hardware_acceleration,
            "Requer reiniciar o navegador."
        ),
    );
    shell("Configurações — Voltris", "settings", &body)
}

pub fn history_html(entries: &[(u64, String, String)]) -> String {
    let body = if entries.is_empty() {
        "<h1>Histórico</h1><p class=\"sub\">voltris://history</p><div class=\"empty\">Nenhuma página no histórico ainda.</div>".to_string()
    } else {
        let mut items = String::new();
        for (secs, url, title) in entries {
            let label = if title.is_empty() { url } else { title };
            items.push_str(&format!(
                "<li><a href=\"{url}\"><div>{label}</div><div class=\"u\">{ue}</div><div class=\"t\">{secs}</div></a></li>",
                url = esc(url),
                label = esc(label),
                ue = esc(url),
            ));
        }
        format!("<h1>Histórico</h1><p class=\"sub\">voltris://history</p><ul class=\"hist\">{items}</ul>")
    };
    shell("Histórico — Voltris", "history", &body)
}

pub fn logs_html(log: &str) -> String {
    let body = if log.trim().is_empty() {
        "<h1>Logs</h1><p class=\"sub\">voltris://logs</p><div class=\"empty\">Sem logs ainda.</div>".to_string()
    } else {
        format!("<h1>Logs</h1><p class=\"sub\">voltris://logs</p><pre>{}</pre>", esc(log))
    };
    shell("Logs — Voltris", "logs", &body)
}
