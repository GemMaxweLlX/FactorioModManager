//! Локальный HTTP-сервер для интерфейса: тот же API (/api/...), что у Python-версии, поэтому index.html не меняется.
use crate::config::{self, cfg_mut, cfg_str, default_data_dir, mods_dir, public_config, save_config, FACTORIO_LOCALE, PORTAL};
use crate::portal::{self, Error};
use crate::util::*;
use crate::{detect, installs, jobs, mods, packs};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, OnceLock};

static INDEX_HTML: &[u8] = include_bytes!("../../index.html");
static I18N: &[(&str, &str)] = &[
    ("en", include_str!("../../i18n/en.json")),
    ("uk", include_str!("../../i18n/uk.json")),
    ("de", include_str!("../../i18n/de.json")),
    ("pl", include_str!("../../i18n/pl.json")),
    ("es", include_str!("../../i18n/es.json")),
];

/// Что сделать по /api/shutdown (в окне — закрыть программу).
pub static ON_SHUTDOWN: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

struct Resp {
    code: u16,
    body: Vec<u8>,
    ctype: &'static str,
    cache: Option<&'static str>,
}

fn ok(v: Value) -> Result<Resp, Error> {
    Ok(jresp(200, v))
}

fn jresp(code: u16, v: Value) -> Resp {
    Resp { code, body: serde_json::to_vec(&v).unwrap_or_default(), ctype: "application/json; charset=utf-8", cache: None }
}

fn bytes(body: Vec<u8>, ctype: &'static str, cache: Option<&'static str>) -> Result<Resp, Error> {
    Ok(Resp { code: 200, body, ctype, cache })
}

fn not_found(msg: &str) -> Result<Resp, Error> {
    Ok(jresp(404, json!({ "error": msg })))
}

pub fn free_port(preferred: u16) -> u16 {
    for p in preferred..preferred + 40 {
        if std::net::TcpListener::bind(("127.0.0.1", p)).is_ok() {
            return p;
        }
    }
    0
}

/// Запустить сервер в фоне; вернуть адрес.
pub fn start(port: u16) -> Result<String, String> {
    let server = tiny_http::Server::http(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    let addr = server.server_addr().to_ip().map(|a| a.port()).unwrap_or(port);
    let server = std::sync::Arc::new(server);
    std::thread::spawn(move || {
        for req in server.incoming_requests() {
            std::thread::spawn(move || handle(req));
        }
    });
    Ok(format!("http://127.0.0.1:{addr}/"))
}

fn header<'a>(req: &'a tiny_http::Request, name: &str) -> Option<&'a str> {
    req.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name)).map(|h| h.value.as_str())
}

/// Защита от запросов со сторонних сайтов.
fn origin_ok(req: &tiny_http::Request) -> bool {
    let host = header(req, "Host").unwrap_or("");
    if let Some(origin) = header(req, "Origin") {
        let netloc = url::Url::parse(origin)
            .ok()
            .map(|u| match u.port() {
                Some(p) => format!("{}:{p}", u.host_str().unwrap_or("")),
                None => u.host_str().unwrap_or("").to_string(),
            })
            .unwrap_or_default();
        if netloc != host {
            return false;
        }
    }
    matches!(host.split(':').next(), Some("127.0.0.1" | "localhost"))
}

fn handle(mut req: tiny_http::Request) {
    let method = req.method().clone();
    let raw = req.url().to_string();
    let (path, query) = raw.split_once('?').unwrap_or((&raw, ""));
    let path = path.to_string();
    let qs: HashMap<String, String> = url::form_urlencoded::parse(query.as_bytes()).into_owned().collect();
    let resp = if !origin_ok(&req) {
        jresp(403, json!({"error": "forbidden"}))
    } else {
        let res = if method == tiny_http::Method::Post {
            let mut buf = String::new();
            let _ = req.as_reader().read_to_string(&mut buf);
            let b: Value = if buf.trim().is_empty() { json!({}) } else { serde_json::from_str(&buf).unwrap_or(json!({})) };
            std::panic::catch_unwind(|| post(&path, &b))
        } else {
            std::panic::catch_unwind(|| get(&path, &qs))
        };
        match res {
            Ok(Ok(r)) => r,
            Ok(Err(Error::Status(c, r))) => jresp(502, json!({"error": format!("Портал: {c} {r}")})),
            Ok(Err(e)) => {
                eprintln!("[http] {path}: {e}");
                jresp(500, json!({"error": e.to_string()}))
            }
            Err(_) => jresp(500, json!({"error": "внутренняя ошибка"})),
        }
    };
    let mut r = tiny_http::Response::from_data(resp.body).with_status_code(resp.code);
    let h = |k: &str, v: &str| tiny_http::Header::from_bytes(k.as_bytes(), v.as_bytes()).unwrap();
    r.add_header(h("Content-Type", resp.ctype));
    r.add_header(h("Cache-Control", resp.cache.unwrap_or("no-store")));
    let _ = req.respond(r);
}

fn q<'a>(qs: &'a HashMap<String, String>, k: &str) -> &'a str {
    qs.get(k).map(String::as_str).unwrap_or("")
}

fn list(qs: &HashMap<String, String>, k: &str) -> Vec<String> {
    q(qs, k).split(',').filter(|x| !x.is_empty()).map(str::to_string).collect()
}

static GAME_ASSET: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^(core|base)/(graphics|sound)/[A-Za-z0-9_\-/]+\.(png|jpg|ogg)$").unwrap());
static FONT: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"^(Lilittium|TitilliumWeb)-(Regular|Bold|SemiBold)\.ttf$").unwrap());

fn game_data() -> PathBuf {
    Path::new(&config::game_dir()).join("data")
}

fn get(p: &str, qs: &HashMap<String, String>) -> Result<Resp, Error> {
    if p == "/" || p == "/index.html" {
        return bytes(INDEX_HTML.to_vec(), "text/html; charset=utf-8", None);
    }
    if let Some(name) = p.strip_prefix("/i18n/") {
        return match I18N.iter().find(|(k, _)| format!("{k}.json") == name) {
            Some((_, text)) => bytes(text.as_bytes().to_vec(), "application/json; charset=utf-8", None),
            None => not_found("no such language"),
        };
    }
    if let Some(rel) = p.strip_prefix("/game/") {
        // звуки и спрайты из установленной игры (только чтение, только graphics/sound)
        let rel = percent_encoding::percent_decode_str(rel).decode_utf8_lossy().into_owned();
        if !GAME_ASSET.is_match(&rel) || rel.contains("..") {
            return not_found("not found");
        }
        let fp = rel.split('/').fold(game_data(), |acc, part| acc.join(part));
        let ct = match rel.rsplit('.').next() {
            Some("png") => "image/png",
            Some("jpg") => "image/jpeg",
            _ => "audio/ogg",
        };
        return match std::fs::read(&fp) {
            Ok(b) => bytes(b, ct, Some("max-age=86400")),
            Err(_) => not_found("no game asset"),
        };
    }
    if p.starts_with("/gui/") {
        // спрайты и шрифты интерфейса прямо из установленной игры пользователя
        let core = game_data().join("core");
        let (fp, ct) = if p == "/gui/atlas.png" {
            (core.join("graphics").join("gui-new.png"), "image/png")
        } else if p == "/gui/background.jpg" {
            (core.join("graphics").join("background-image.jpg"), "image/jpeg") // картинка главного меню игры
        } else {
            let name = p.rsplit('/').next().unwrap_or("");
            if !FONT.is_match(name) {
                return not_found("not found");
            }
            (core.join("fonts").join(name), "font/ttf")
        };
        return match std::fs::read(&fp) {
            Ok(b) => bytes(b, ct, None),
            Err(_) => not_found("no game asset"),
        };
    }
    match p {
        "/api/state" => ok(json!({
            "config": public_config(), "mods": mods::scan_mods(),
            "mods_dir_exists": mods_dir().is_dir(), "factorio_running": detect::factorio_running(),
        })),
        "/api/jobs" => ok(jobs::snapshot()),
        "/api/installs" => ok(installs::list()),
        "/api/packs" => ok(packs::list()),
        "/api/packs/thumb" => match packs::thumb(q(qs, "key")) {
            Some(b) => bytes(b, "image/png", None),
            None => not_found("no thumb"),
        },
        "/api/packs/suggest_name" => ok(json!({"name": packs::suggest_name(q(qs, "title"))})),
        "/api/portal/info" => ok(portal::mod_info(q(qs, "name"))?),
        "/api/portal/gsearch" => {
            let a = portal::GameSearch {
                q: q(qs, "q").into(),
                page: q(qs, "page").parse().unwrap_or(1),
                sort: Some(q(qs, "sort")).filter(|x| !x.is_empty()).unwrap_or("relevancy").into(),
                version: q(qs, "fv").into(),
                lists: vec![
                    ("category", list(qs, "cin")), ("exclude_category", list(qs, "cout")),
                    ("tag", list(qs, "tin")), ("exclude_tag", list(qs, "tout")),
                    ("expansion", list(qs, "ein")), ("exclude_expansion", list(qs, "eout")),
                ],
                bookmarks: q(qs, "bm") == "1",
                deprecated: q(qs, "dep") == "1",
            };
            match portal::game_search(a) {
                Ok(v) => ok(v),
                Err(Error::Msg(m)) if m == "no-token" => Ok(jresp(409, json!({"error": m}))),
                Err(Error::Status(c, r)) => Err(Error::Status(c, r)),
                Err(e) => Ok(jresp(502, json!({"error": e.to_string()}))),
            }
        }
        "/api/deps_tree" => ok(portal::dependency_tree(q(qs, "name"), Some(q(qs, "version")).filter(|v| !v.is_empty()))),
        "/api/changelog" => ok(json!({"changelog": portal::changelog(q(qs, "name"))})),
        "/api/thumb" => match mods::thumb_bytes(q(qs, "name")) {
            Some(b) => bytes(b, "image/png", None),
            None => not_found("no thumb"),
        },
        "/api/portal/search" => ok(portal::search_portal(portal::SearchArgs {
            q: q(qs, "q").into(),
            version: q(qs, "fv").into(),
            sort: Some(q(qs, "sort")).filter(|x| !x.is_empty()).unwrap_or("downloads").into(),
            page: q(qs, "page").parse().unwrap_or(1),
            cats_in: list(qs, "cin"),
            cats_out: list(qs, "cout"),
            hide_installed: q(qs, "hide") == "1",
        })?),
        "/api/portal/mod" => ok(portal::mod_full_view(q(qs, "name"), !q(qs, "nochangelog").is_empty())?),
        _ => not_found("not found"),
    }
}

fn strs(v: &Value, k: &str) -> Vec<String> {
    arr(v, k).iter().filter_map(|x| x.as_str().map(str::to_string)).collect()
}

fn post(p: &str, b: &Value) -> Result<Resp, Error> {
    match p {
        "/api/check_updates" => ok(portal::check_updates()?),
        "/api/installs/switch" => {
            installs::switch(s(b, "id"))?;
            ok(json!({"config": public_config(), "installs": installs::list()}))
        }
        "/api/installs/add" => {
            let id = installs::add(s(b, "game_dir"), b.get("title").and_then(Value::as_str))?;
            ok(json!({"id": id, "installs": installs::list()}))
        }
        "/api/installs/rename" => {
            installs::rename(s(b, "id"), s(b, "title"))?;
            ok(installs::list())
        }
        "/api/installs/remove" => {
            installs::remove(s(b, "id"))?;
            ok(json!({"config": public_config(), "installs": installs::list()}))
        }
        "/api/update" => {
            for n in strs(b, "names") {
                jobs::new_job("update", &n, None, false, &[]);
            }
            ok(json!({"ok": true}))
        }
        "/api/install" => {
            let name = s(b, "name");
            let own_deps = b.get("deps").is_some(); // пользователь сам выбрал зависимости в окне установки
            let extra = if own_deps { vec![("no_deps", json!(true))] } else { vec![] };
            jobs::new_job("install", name, Some(s(b, "version")).filter(|v| !v.is_empty()), false, &extra);
            for d in arr(b, "deps") {
                jobs::new_job("install", s(d, "name"), Some(s(d, "version")).filter(|v| !v.is_empty()), true, &[
                    ("no_deps", json!(true)),
                    ("message", json!(format!("Зависимость для {name}"))),
                ]);
            }
            ok(json!({"ok": true}))
        }
        "/api/download_to" => {
            let dest = s(b, "dir").trim().to_string();
            if dest.is_empty() || !Path::new(&dest).is_absolute() {
                return Ok(jresp(400, json!({"error": "Выберите папку для скачивания"})));
            }
            if norm_key(&dest) == norm_key(&cfg_str("mods_dir")) {
                return Ok(jresp(400, json!({"error": "Это папка модов игры — для установки используйте «Установить»"})));
            }
            std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
            let list = arr(b, "mods");
            for m in list {
                jobs::new_job("download", s(m, "name"), Some(s(m, "version")).filter(|v| !v.is_empty()), false, &[
                    ("dest", json!(dest)),
                    ("message", json!("В очереди (в папку)")),
                ]);
            }
            ok(json!({"ok": true, "count": list.len()}))
        }
        "/api/enable" => {
            mods::set_enabled(&strs(b, "names"), b.get("enabled").and_then(Value::as_bool).unwrap_or(true));
            ok(json!({"ok": true}))
        }
        "/api/delete" => ok(json!({"removed": mods::delete_mod(s(b, "name"))?})),
        "/api/apply_states" => {
            if let Some(Value::Object(st)) = b.get("states") {
                mods::apply_states(st);
            }
            cfg_mut().remove("active_pack");
            ok(json!({"ok": true}))
        }
        "/api/jobs/clear" => {
            jobs::clear_finished();
            ok(json!({"ok": true}))
        }
        "/api/jobs/cancel" => {
            jobs::cancel_jobs();
            ok(json!({"ok": true}))
        }
        "/api/packs/create" => ok(packs::create(b)?),
        "/api/packs/delete" => {
            packs::delete(s(b, "key"))?;
            ok(json!({"ok": true}))
        }
        "/api/packs/apply" => ok(json!({"missing": packs::apply(s(b, "key"))?})),
        "/api/packs/launch" => {
            ok(packs::launch(s(b, "key"), b.get("download_missing").and_then(Value::as_bool).unwrap_or(true))?)
        }
        "/api/packs/import" => {
            // путь — из интерфейса, иначе системный диалог выбора файла
            let path = match Some(s(b, "path")).filter(|p| !p.is_empty()) {
                Some(p) => p.to_string(),
                None => match rfd::FileDialog::new().set_title("Модпак Factorio (zip)").add_filter("Модпак Factorio", &["zip"]).pick_file() {
                    Some(p) => p.to_string_lossy().into_owned(),
                    None => return ok(json!({"cancelled": true})),
                },
            };
            ok(packs::import(&path)?)
        }
        "/api/packs/export" => ok(packs::export(s(b, "key"))?),
        "/api/packs/migrate" => ok(packs::migrate(s(b, "key"))?),
        "/api/settings" => {
            settings(b);
            ok(public_config())
        }
        "/api/detect" => {
            let gd = Some(s(b, "game_dir")).filter(|x| !x.is_empty());
            let (mut v, mut gd) = detect::detect_game_version(gd);
            if gd.is_none() {
                (v, gd) = detect::detect_game_version(None);
            }
            let data = gd.as_deref().and_then(detect::detect_data_dir);
            ok(json!({
                "version": v, "game_dir": gd, "data_dir": data,
                "mods_dir": data.as_ref().map(|d| d.join("mods")),
                "detect_log": *detect::DETECT_LOG.lock().unwrap_or_else(|e| e.into_inner()),
            }))
        }
        "/api/browse" => ok(json!({"path": pick_folder(s(b, "initial"), s(b, "title"))})),
        "/api/portal/refresh" => ok(json!({"count": portal::portal_list(true)?.len()})),
        "/api/open" => {
            let what = s(b, "what");
            match what {
                "url" => {
                    let _ = open::that_detached(format!("{PORTAL}/mod/{}", portal::enc(s(b, "name")).replace('+', "%20")));
                }
                "ext" => {
                    let u = s(b, "url");
                    if u.starts_with("http://") || u.starts_with("https://") {
                        let _ = open::that_detached(u);
                    }
                }
                _ => {
                    let path = match what {
                        "mods" => cfg_str("mods_dir"),
                        "game" => config::game_dir(),
                        "data" => Some(cfg_str("data_dir")).filter(|d| !d.is_empty()).unwrap_or_else(|| default_data_dir().to_string_lossy().into()),
                        _ => String::new(),
                    };
                    if !path.is_empty() && Path::new(&path).exists() {
                        let _ = open::that_detached(&path);
                    }
                }
            }
            ok(json!({"ok": true}))
        }
        "/api/launch" => {
            packs::launch_game()?;
            ok(json!({"ok": true}))
        }
        "/api/shutdown" => {
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(300));
                match ON_SHUTDOWN.get() {
                    Some(f) => f(),
                    None => std::process::exit(0),
                }
            });
            ok(json!({"ok": true}))
        }
        _ => not_found("not found"),
    }
}

fn settings(b: &Value) {
    let mut lang_changed = None;
    {
        let mut c = cfg_mut();
        if let Some(bg @ ("off" | "image" | "live")) = b.get("background").and_then(Value::as_str) {
            c.insert("background".into(), json!(bg));
        }
        if let Some(lang) = b.get("lang").and_then(Value::as_str) {
            let valid = lang == "auto" || FACTORIO_LOCALE.iter().any(|(k, _)| *k == lang);
            if valid && c.get("lang").and_then(Value::as_str) != Some(lang) {
                c.insert("lang".into(), json!(lang));
                lang_changed = Some(());
            }
        }
        if let Some(v) = b.get("sound") {
            c.insert("sound".into(), json!(truthy(Some(v))));
        }
        if let Some(v) = b.get("volume").and_then(Value::as_f64) {
            c.insert("volume".into(), json!((v as i64).clamp(0, 100)));
        }
        for k in ["mods_dir", "data_dir", "game_dir", "keep_old_versions", "install_optional_deps", "pack_author"] {
            if let Some(v) = b.get(k) {
                c.insert(k.into(), v.clone());
            }
        }
        if let Some(u) = b.get("username").and_then(Value::as_str) {
            if c.get("username").and_then(Value::as_str) != Some(u) {
                c.insert("username".into(), json!(u));
                c.remove("credentials_from_game");
            }
        }
        if let Some(t) = b.get("token").and_then(Value::as_str).filter(|t| !t.is_empty()) {
            c.insert("token".into(), json!(t.trim()));
            c.remove("credentials_from_game");
        }
        if truthy(b.get("clear_token")) {
            c.insert("token".into(), json!(""));
            c.remove("credentials_from_game");
        }
        if let Some(Value::Array(a)) = b.get("factorio_versions") {
            let v: Vec<String> = a.iter().filter_map(|x| x.as_str()).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
            c.insert("factorio_versions".into(), json!(v));
        }
        crate::installs::sync_active_from_root(&mut c);
        config::load_credentials(&mut c);
    }
    if lang_changed.is_some() {
        config::set_mod_language(&config::effective_lang());
    }
    save_config();
}

/// Системный диалог выбора папки.
fn pick_folder(initial: &str, title: &str) -> String {
    let mut d = rfd::FileDialog::new().set_title(if title.is_empty() { "Выберите папку" } else { title });
    if !initial.is_empty() && Path::new(initial).is_dir() {
        d = d.set_directory(initial);
    }
    d.pick_folder().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
}
