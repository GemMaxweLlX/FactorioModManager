//! mods.factorio.com: карточки модов, пакетные запросы, поиск, проверка обновлений, дерево зависимостей.
use crate::config::{cache_dir, cfg_str, factorio_versions, is_builtin, PORTAL, PORTAL_LIST_TTL, USER_AGENT};
use crate::mods;
use crate::util::*;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

#[derive(Debug)]
pub enum Error {
    /// портал ответил кодом ошибки
    Status(u16, String),
    /// логин/токен не принимаются — остальные загрузки тоже не пройдут
    Auth(String),
    Msg(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Status(c, r) => write!(f, "Портал: {c} {r}"),
            Error::Auth(m) | Error::Msg(m) => f.write_str(m),
        }
    }
}

impl From<String> for Error {
    fn from(s: String) -> Self {
        Error::Msg(s)
    }
}

impl From<&str> for Error {
    fn from(s: &str) -> Self {
        Error::Msg(s.to_string())
    }
}

pub type Res<T> = Result<T, Error>;

pub static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
    let mut b = ureq::AgentBuilder::new();
    match native_tls::TlsConnector::new() {
        Ok(tls) => b = b.tls_connector(std::sync::Arc::new(tls)),
        Err(e) => eprintln!("[http] TLS недоступен: {e}"),
    }
    b.user_agent(USER_AGENT)
        .timeout_connect(Duration::from_secs(20))
        .redirects(5)
        .build()
});

/// GET JSON с повтором: портал иногда отвечает медленно или обрывает соединение.
pub fn http_json(url: &str, timeout: u64, attempts: u32) -> Res<Value> {
    let mut last = Error::Msg("нет ответа".into());
    let mut timed_out = false;
    for i in 0..attempts {
        match AGENT.get(url).timeout(Duration::from_secs(timeout)).call() {
            Ok(r) => return r.into_json::<Value>().map_err(|e| Error::Msg(format!("Некорректный ответ портала: {e}"))),
            Err(ureq::Error::Status(code, r)) => {
                let e = Error::Status(code, r.status_text().to_string());
                if code < 500 && code != 429 {
                    return Err(e); // 404 и т. п. — повтор не поможет
                }
                last = e;
            }
            Err(e) => {
                let msg = e.to_string();
                timed_out = msg.to_lowercase().contains("timed out") || msg.to_lowercase().contains("timeout");
                last = Error::Msg(msg);
            }
        }
        if i + 1 < attempts {
            std::thread::sleep(Duration::from_millis(1500 * (i as u64 + 1)));
        }
    }
    if timed_out {
        return Err("Портал mods.factorio.com не отвечает (таймаут). Попробуйте позже.".into());
    }
    Err(last)
}

pub fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// Параллельно для каждого элемента (не больше `workers` потоков), порядок результатов сохраняется.
pub fn par_map<T: Sync, R: Send>(items: &[T], workers: usize, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = Mutex::new(0usize);
    let out: Mutex<Vec<Option<R>>> = Mutex::new((0..items.len()).map(|_| None).collect());
    std::thread::scope(|sc| {
        for _ in 0..workers.min(items.len()).max(1) {
            sc.spawn(|| loop {
                let i = {
                    let mut n = next.lock().unwrap();
                    let i = *n;
                    *n += 1;
                    i
                };
                if i >= items.len() {
                    break;
                }
                let r = f(&items[i]);
                out.lock().unwrap()[i] = Some(r);
            });
        }
    });
    out.into_inner().unwrap().into_iter().map(|r| r.expect("par_map")).collect()
}

// ---------------------------------------------------------------- карточка мода

static FULL_CACHE: LazyLock<Mutex<HashMap<String, (f64, Value)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn portal_full(name: &str) -> Res<Value> {
    if let Some((t, v)) = FULL_CACHE.lock().unwrap().get(name) {
        if now() - t < 600.0 {
            return Ok(v.clone());
        }
    }
    let data = http_json(&format!("{PORTAL}/api/mods/{}/full", enc(name)), 45, 3)?;
    let mut c = FULL_CACHE.lock().unwrap();
    c.insert(name.to_string(), (now(), data.clone()));
    if c.len() > 150 {
        // не держать в памяти сотни больших ответов
        let mut keys: Vec<(String, f64)> = c.iter().map(|(k, v)| (k.clone(), v.0)).collect();
        keys.sort_by(|a, b| a.1.total_cmp(&b.1));
        for (k, _) in keys.into_iter().take(50) {
            c.remove(&k);
        }
    }
    Ok(data)
}

pub fn safe_full(name: &str) -> (Option<Value>, Option<String>) {
    match portal_full(name) {
        Ok(v) => (Some(v), None),
        Err(Error::Status(404, _)) => (None, Some("нет на портале".into())),
        Err(Error::Status(c, _)) => (None, Some(format!("ошибка портала {c}"))),
        Err(e) => (None, Some(e.to_string())),
    }
}

fn rel_fv(r: &Value) -> &str {
    r.get("info_json").map(|i| s(i, "factorio_version")).unwrap_or("")
}

/// Релизы для выбранных версий Factorio, новые первыми.
pub fn compatible_releases(releases: &[Value]) -> Vec<Value> {
    compatible_releases_for(releases, &factorio_versions())
}

/// То же для заданных версий (у задачи в очереди — версии её установки).
pub fn compatible_releases_for(releases: &[Value], fv: &[String]) -> Vec<Value> {
    let accepted: HashSet<String> = fv.iter().cloned().collect();
    let mut rels: Vec<Value> =
        releases.iter().filter(|r| accepted.is_empty() || accepted.contains(rel_fv(r))).cloned().collect();
    rels.sort_by(|a, b| vcmp(s(b, "version"), s(a, "version")));
    rels
}

// ---------------------------------------------------------------- список всех модов (старый поиск)

static PORTAL_LIST: LazyLock<Mutex<(f64, Vec<Value>)>> = LazyLock::new(|| Mutex::new((0.0, vec![])));

fn file_age(p: &std::path::Path) -> Option<f64> {
    let m = std::fs::metadata(p).ok()?.modified().ok()?;
    Some(std::time::SystemTime::now().duration_since(m).ok()?.as_secs_f64())
}

pub fn portal_list(force: bool) -> Res<Vec<Value>> {
    let path = cache_dir().join("portal_list.json");
    {
        let pl = PORTAL_LIST.lock().unwrap();
        if !pl.1.is_empty() && !force && now() - pl.0 < PORTAL_LIST_TTL {
            return Ok(pl.1.clone());
        }
    }
    if !force && file_age(&path).map(|a| a < PORTAL_LIST_TTL).unwrap_or(false) {
        if let Some(Value::Array(items)) = read_json(&path) {
            if !items.is_empty() {
                *PORTAL_LIST.lock().unwrap() = (now() - file_age(&path).unwrap_or(0.0), items.clone());
                return Ok(items);
            }
        }
    }
    let data = http_json(&format!("{PORTAL}/api/mods?page_size=max"), 180, 3)?;
    let items: Vec<Value> = arr(&data, "results")
        .iter()
        .map(|r| {
            let lr = r.get("latest_release").cloned().unwrap_or(json!({}));
            json!({
                "name": s(r, "name"),
                "title": Some(s(r, "title")).filter(|t| !t.is_empty()).unwrap_or(s(r, "name")),
                "owner": s(r, "owner"), "summary": s(r, "summary"),
                "downloads": r.get("downloads_count").and_then(Value::as_u64).unwrap_or(0),
                "category": s(r, "category"),
                "version": s(&lr, "version"),
                "factorio_version": rel_fv(&lr),
                "released_at": s(&lr, "released_at"),
            })
        })
        .collect();
    let _ = std::fs::create_dir_all(cache_dir());
    let _ = write_json(&path, &Value::Array(items.clone()));
    *PORTAL_LIST.lock().unwrap() = (now(), items.clone());
    Ok(items)
}

static META: LazyLock<Mutex<Option<Obj>>> = LazyLock::new(|| Mutex::new(None));

/// Превью, теги и Space Age для модов страницы (кэш на диске).
fn mod_meta(names_versions: &[(String, String)]) -> HashMap<String, Value> {
    let path = cache_dir().join("meta.json");
    let need: Vec<(String, String)> = {
        let mut m = META.lock().unwrap();
        let meta = m.get_or_insert_with(|| read_obj(&path));
        names_versions
            .iter()
            .filter(|(n, v)| {
                let e = meta.get(n);
                e.map(|e| s(e, "v") != v || e.get("tags").is_none()).unwrap_or(true)
            })
            .cloned()
            .collect()
    };
    if !need.is_empty() {
        let fetched = par_map(&need, 10, |(n, v)| {
            let r = portal_full(n).ok()?;
            let mut fvs: Vec<String> = arr(&r, "releases")
                .iter()
                .map(|x| rel_fv(x).to_string())
                .filter(|x| !x.is_empty())
                .collect::<HashSet<_>>()
                .into_iter()
                .collect();
            fvs.sort_by(|a, b| vcmp(a, b));
            let range = match fvs.len() {
                0 => String::new(),
                1 => fvs[0].clone(),
                _ => format!("{} - {}", fvs[0], fvs[fvs.len() - 1]),
            };
            Some((n.clone(), json!({
                "v": v, "thumbnail": r.get("thumbnail").cloned().unwrap_or(Value::Null),
                "space_age": truthy(r.get("requires_space_age")),
                "tags": r.get("tags").cloned().unwrap_or(json!([])), "fv_range": range,
            })))
        });
        let mut m = META.lock().unwrap();
        let meta = m.get_or_insert_with(Obj::new);
        for (n, v) in fetched.into_iter().flatten() {
            meta.insert(n, v);
        }
        let _ = std::fs::create_dir_all(cache_dir());
        let _ = write_json(&path, &Value::Object(meta.clone()));
    }
    let m = META.lock().unwrap();
    names_versions
        .iter()
        .map(|(n, _)| (n.clone(), m.as_ref().and_then(|x| x.get(n)).cloned().unwrap_or(json!({}))))
        .collect()
}

pub struct SearchArgs {
    pub q: String,
    pub version: String,
    pub sort: String,
    pub page: i64,
    pub cats_in: Vec<String>,
    pub cats_out: Vec<String>,
    pub hide_installed: bool,
}

pub fn search_portal(a: SearchArgs) -> Res<Value> {
    let per_page = 20usize;
    let items = portal_list(false)?;
    let ql = a.q.trim().to_lowercase();
    let mut res: Vec<&Value> = items.iter().filter(|i| s(i, "category") != "internal").collect();
    if !a.version.is_empty() {
        res.retain(|i| s(i, "factorio_version") == a.version);
    }
    if a.hide_installed {
        let inst: HashSet<String> = mods::scan_mods().iter().map(|m| sv(m, "name")).collect();
        res.retain(|i| !inst.contains(s(i, "name")));
    }
    if !ql.is_empty() {
        let terms: Vec<&str> = ql.split_whitespace().collect();
        res.retain(|i| {
            let hay = format!("{} {} {} {}", s(i, "name"), s(i, "title"), s(i, "summary"), s(i, "owner")).to_lowercase();
            terms.iter().all(|t| hay.contains(t))
        });
    }
    let cat = |i: &Value| Some(sv(i, "category")).filter(|c| !c.is_empty()).unwrap_or_else(|| "no-category".into());
    let mut counts = Obj::new();
    for i in &res {
        let c = cat(i);
        let n = counts.get(&c).and_then(Value::as_u64).unwrap_or(0) + 1;
        counts.insert(c, json!(n));
    }
    if !a.cats_in.is_empty() {
        res.retain(|i| a.cats_in.contains(&cat(i)));
    }
    if !a.cats_out.is_empty() {
        res.retain(|i| !a.cats_out.contains(&cat(i)));
    }
    let dl = |i: &Value| i.get("downloads").and_then(Value::as_u64).unwrap_or(0);
    match a.sort.as_str() {
        "updated" => res.sort_by(|x, y| s(y, "released_at").cmp(s(x, "released_at"))),
        "name" => res.sort_by(|x, y| lower_cmp(s(x, "title"), s(y, "title"))),
        "relevance" if !ql.is_empty() => res.sort_by_key(|i| (!s(i, "title").to_lowercase().contains(&ql), std::cmp::Reverse(dl(i)))),
        _ => res.sort_by_key(|i| std::cmp::Reverse(dl(i))),
    }
    let total = res.len();
    let pages = total.div_ceil(per_page).max(1);
    let page = (a.page.max(1) as usize).min(pages);
    let start = (page - 1) * per_page;
    let mut page_items: Vec<Value> = res.iter().skip(start).take(per_page).map(|v| (*v).clone()).collect();
    let nv: Vec<(String, String)> = page_items.iter().map(|i| (sv(i, "name"), sv(i, "version"))).collect();
    let meta = mod_meta(&nv);
    for i in page_items.iter_mut() {
        if let Some(Value::Object(m)) = meta.get(s(i, "name")) {
            for (k, v) in m {
                if k != "v" {
                    i[k] = v.clone();
                }
            }
        }
    }
    Ok(json!({"total": total, "page": page, "pages": pages, "items": page_items, "categories": counts}))
}

/// Релизы сразу для многих модов: /api/mods?namelist=... (порциями по 80).
pub fn portal_batch(names: &[String]) -> Res<HashMap<String, Value>> {
    let chunks: Vec<&[String]> = names.chunks(80).collect();
    let results = par_map(&chunks, 4, |chunk| {
        let q = format!("namelist={}&page_size=max", enc(&chunk.join(",")));
        http_json(&format!("{PORTAL}/api/mods?{q}"), 60, 3)
    });
    let mut out = HashMap::new();
    for r in results {
        for m in arr(&r?, "results") {
            out.insert(sv(m, "name"), m.clone());
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- поиск как в игре

const GAME_SORTS: &[&str] = &["relevancy", "most_downloads", "last_updated_at", "trending"];

pub struct GameSearch {
    pub q: String,
    pub page: i64,
    pub sort: String,
    pub version: String,
    pub lists: Vec<(&'static str, Vec<String>)>,
    pub bookmarks: bool,
    pub deprecated: bool,
}

/// Поиск модов как в игре: POST /api/search портала (нужны логин и токен factorio.com).
pub fn game_search(a: GameSearch) -> Res<Value> {
    let (user, token) = (cfg_str("username"), cfg_str("token"));
    if user.is_empty() || token.is_empty() {
        return Err("no-token".into());
    }
    let mut body = json!({
        "username": user, "token": token, "query": a.q, "page": a.page.max(1), "page_size": 20,
        "sort_attribute": if GAME_SORTS.contains(&a.sort.as_str()) { a.sort.as_str() } else { "relevancy" },
        "show_deprecated": a.deprecated, "only_bookmarks": a.bookmarks,
    });
    if !a.version.is_empty() {
        body["version"] = json!(a.version);
    }
    for (k, v) in &a.lists {
        if !v.is_empty() {
            body[*k] = json!(v);
        }
    }
    let d: Value = match AGENT.post(&format!("{PORTAL}/api/search")).timeout(Duration::from_secs(45)).send_json(body) {
        Ok(r) => r.into_json().map_err(|e| Error::Msg(e.to_string()))?,
        Err(ureq::Error::Status(401 | 403, _)) => {
            return Err(Error::Auth("Портал отказал в доступе (403): логин или токен factorio.com недействителен.".into()))
        }
        Err(ureq::Error::Status(c, r)) => return Err(Error::Status(c, r.status_text().to_string())),
        Err(e) => return Err(Error::Msg(e.to_string())),
    };
    let pg = d.get("pagination").cloned().unwrap_or(json!({}));
    // заранее подгружаем карточки первых модов страницы — клик по ним откроется сразу
    let first: Vec<String> = arr(&d, "results").iter().take(10).map(|r| sv(r, "name")).filter(|n| !n.is_empty()).collect();
    std::thread::spawn(move || {
        for n in first {
            let _ = safe_full(&n);
        }
    });
    let items: Vec<Value> = arr(&d, "results")
        .iter()
        .map(|r| {
            let upd = s(r, "updated_at");
            let fvs: Vec<String> = arr(r, "factorio_versions").iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
            json!({
                "name": s(r, "name"), "title": Some(s(r, "title")).filter(|t| !t.is_empty()).unwrap_or(s(r, "name")),
                "owner": s(r, "owner"), "summary": s(r, "summary"),
                "downloads": r.get("downloads_count").cloned().unwrap_or(json!(0)), "category": s(r, "category"),
                "version": s(r, "latest_release_version"), "factorio_version": fvs.join(", "),
                "released_at": if !upd.is_empty() && !upd.ends_with('Z') { format!("{upd}Z") } else { upd.to_string() },
                "thumbnail": s(r, "thumbnail"), "tags": r.get("tags").cloned().unwrap_or(json!([])),
                "space_age": truthy(r.get("requires_space_age")), "deprecated": truthy(r.get("deprecated")),
            })
        })
        .collect();
    let n = items.len();
    Ok(json!({
        "total": pg.get("count").cloned().unwrap_or(json!(n)), "page": pg.get("page").cloned().unwrap_or(json!(a.page)),
        "pages": pg.get("page_count").and_then(Value::as_u64).unwrap_or(1).max(1),
        "items": items, "categories": d.get("category_hits").cloned().unwrap_or(json!({})),
        "tags": d.get("tag_hits").cloned().unwrap_or(json!({})),
        "expansions": d.get("expansion_hits").cloned().unwrap_or(json!({})), "game": true,
    }))
}

// ---------------------------------------------------------------- релизы (лёгкий пакетный запрос) и обновления

static RELEASES: LazyLock<Mutex<HashMap<String, (f64, Vec<Value>)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn remember_releases(items: &HashMap<String, Value>) {
    let t = now();
    let mut r = RELEASES.lock().unwrap();
    for (n, it) in items {
        r.insert(n.clone(), (t, arr(it, "releases").to_vec()));
    }
}

pub fn cached_releases(name: &str) -> Option<Vec<Value>> {
    let r = RELEASES.lock().unwrap();
    r.get(name).filter(|(t, _)| now() - t < 1800.0).map(|(_, v)| v.clone())
}

pub fn check_updates() -> Res<Value> {
    let mods: Vec<Value> = mods::scan_mods()
        .into_iter()
        .filter(|m| s(m, "kind") == "zip" && !is_builtin(s(m, "name")))
        .collect();
    let names: Vec<String> = mods.iter().map(|m| sv(m, "name")).collect();
    let portal = portal_batch(&names)?;
    remember_releases(&portal);
    let mut result = Obj::new();
    for m in &mods {
        let name = sv(m, "name");
        let Some(full) = portal.get(&name) else {
            result.insert(name, json!({"status": "not_on_portal"}));
            continue;
        };
        let rels = compatible_releases(arr(full, "releases"));
        let mut all = arr(full, "releases").to_vec();
        all.sort_by(|a, b| vcmp(s(b, "version"), s(a, "version")));
        let best = rels.first();
        let newest = all.first();
        let status = match best {
            Some(b) if vcmp(s(b, "version"), s(m, "version")).is_gt() => "update",
            None => "incompatible",
            _ => "ok",
        };
        result.insert(name, json!({
            "latest": best.map(|b| sv(b, "version")),
            "latest_any": newest.map(|b| sv(b, "version")),
            "latest_any_fv": newest.map(|b| rel_fv(b).to_string()),
            "status": status,
        }));
    }
    Ok(Value::Object(result))
}

/// Все зависимости мода (вложенные тоже) для окна установки / скачивания в папку.
/// kind: main — сам мод, required — нужен обязательно, optional — по желанию (и всё, что тянет необязательный мод).
pub fn dependency_tree(name: &str, version: Option<&str>) -> Value {
    let max_nodes = 120;
    let installed = mods::installed_versions();
    let mut out: HashMap<String, Value> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut conflicts: Vec<Value> = Vec::new();
    // (имя, версия, кто тянет, вид, оператор, нужная версия)
    type Node = (String, Option<String>, Option<String>, String, Option<String>, Option<String>);
    let mut level: Vec<Node> = vec![(name.into(), version.map(str::to_string), None, "main".into(), None, None)];
    while !level.is_empty() && out.len() < max_nodes {
        level.retain(|x| !out.contains_key(&x.0));
        let names: Vec<String> = level.iter().map(|x| x.0.clone()).collect();
        let fulls: HashMap<String, (Option<Value>, Option<String>)> =
            names.iter().cloned().zip(par_map(&names, 6, |n| safe_full(n))).collect();
        let mut nxt: Vec<Node> = Vec::new();
        for (n, ver, parent, kind, op, need) in &level {
            if out.contains_key(n) {
                continue;
            }
            let (full, err) = fulls.get(n).cloned().unwrap_or((None, Some("нет ответа".into())));
            let mut rel: Option<Value> = None;
            if let Some(f) = &full {
                let rels = arr(f, "releases");
                if let Some(v) = ver {
                    rel = rels.iter().find(|r| s(r, "version") == v).cloned();
                }
                if rel.is_none() {
                    rel = compatible_releases(rels).into_iter().next();
                }
            }
            let have = installed.get(n).cloned();
            let satisfied = have.as_deref().map(|h| version_ok(h, op.as_deref(), need.as_deref())).unwrap_or(false);
            let error = if full.is_none() { err } else if rel.is_none() { Some("нет версии для вашей игры".into()) } else { None };
            out.insert(n.clone(), json!({
                "name": n, "title": full.as_ref().map(|f| s(f, "title")).filter(|t| !t.is_empty()).unwrap_or(n),
                "kind": kind, "via": parent, "version": rel.as_ref().map(|r| sv(r, "version")),
                "installed": have, "satisfied": satisfied,
                "need": match (op, need) { (Some(o), Some(v)) => format!("{o} {v}"), _ => String::new() },
                "error": error,
            }));
            order.push(n.clone());
            if kind == "optional" {
                continue; // у необязательных — только первый уровень, иначе дерево разрастается до сотни модов
            }
            let deps = rel.as_ref().and_then(|r| r.get("info_json")).map(|i| arr(i, "dependencies").to_vec()).unwrap_or_default();
            for d in deps.iter().filter_map(|d| d.as_str()).filter_map(parse_dep) {
                if is_builtin(&d.name) {
                    continue;
                }
                if d.kind == "incompatible" {
                    if installed.contains_key(&d.name) {
                        // конфликты — только у самого мода и обязательных зависимостей
                        conflicts.push(json!({"name": d.name, "by": n}));
                    }
                    continue;
                }
                if d.kind == "hidden" {
                    continue;
                }
                let child = if d.kind == "optional" || kind == "optional" { "optional" } else { "required" };
                if let Some(o) = out.get_mut(&d.name) {
                    // уже есть; обязательность сильнее
                    if child == "required" && s(o, "kind") == "optional" {
                        o["kind"] = json!("required");
                    }
                    continue;
                }
                nxt.push((d.name.clone(), None, Some(n.clone()), child.into(), d.op.clone(), d.version.clone()));
            }
        }
        // если мод встречается и как обязательный, и как необязательный — берём обязательный
        let mut merged: Vec<Node> = Vec::new();
        for x in nxt {
            match merged.iter_mut().find(|m| m.0 == x.0) {
                Some(m) => {
                    if x.3 == "required" && m.3 == "optional" {
                        *m = x;
                    }
                }
                None => merged.push(x),
            }
        }
        level = merged;
    }
    json!({"mods": order.iter().map(|n| out[n].clone()).collect::<Vec<_>>(), "conflicts": conflicts})
}

/// Лёгкая карточка мода, как в игре: без списка изменений, полного описания, FAQ и галереи.
pub fn mod_info(name: &str) -> Res<Value> {
    let full = portal_full(name)?;
    let rels = arr(&full, "releases");
    let cv = compatible_releases(rels).first().map(|r| sv(r, "version"));
    let newest = rels.iter().max_by(|a, b| vcmp(s(a, "version"), s(b, "version"))).map(|r| sv(r, "version"));
    let mut info = Obj::new();
    for k in ["name", "title", "summary", "owner", "homepage", "source_url", "thumbnail", "downloads_count", "category",
              "tags", "requires_space_age", "deprecated"] {
        info.insert(k.into(), full.get(k).cloned().unwrap_or(Value::Null));
    }
    // зависимости нужны только у версии, которую покажем (подходящей или самой новой) — так в разы меньше данных
    let rels_out: Vec<Value> = rels
        .iter()
        .map(|r| {
            let v = sv(r, "version");
            let ij = r.get("info_json").cloned().unwrap_or(json!({}));
            let mut info_json = json!({"factorio_version": ij.get("factorio_version").cloned().unwrap_or(Value::Null)});
            if Some(&v) == cv.as_ref() || Some(&v) == newest.as_ref() {
                info_json["dependencies"] = ij.get("dependencies").cloned().unwrap_or(json!([]));
            }
            json!({"version": v, "released_at": s(r, "released_at").chars().take(10).collect::<String>(), "info_json": info_json})
        })
        .collect();
    info.insert("releases".into(), json!(rels_out));
    info.insert("compatible_version".into(), json!(cv));
    Ok(Value::Object(info))
}

pub fn mod_full_view(name: &str, no_changelog: bool) -> Res<Value> {
    let mut full = portal_full(name)?;
    let cv = compatible_releases(arr(&full, "releases")).first().map(|r| sv(r, "version"));
    full["compatible_version"] = json!(cv);
    if no_changelog {
        if let Some(o) = full.as_object_mut() {
            o.remove("changelog");
        }
    }
    Ok(full)
}

pub fn changelog(name: &str) -> String {
    let text = portal_full(name).ok().map(|f| sv(&f, "changelog")).unwrap_or_default();
    if text.is_empty() {
        mods::local_changelog(name)
    } else {
        text
    }
}
