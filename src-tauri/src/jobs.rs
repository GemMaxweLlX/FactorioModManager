//! Очередь загрузок: несколько модов качаются одновременно, версии всей очереди берутся одним запросом к порталу.
use crate::config::{cfg_bool, cfg_str, factorio_versions, file_lock, is_builtin, mods_dir, PORTAL};
use crate::mods;
use crate::portal::{self, enc, Error, Res, AGENT};
use crate::util::*;
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

/// Сколько модов качается одновременно: моды маленькие, больше всего времени уходит на ожидание портала.
pub const DOWNLOAD_WORKERS: usize = 3;
const FINISHED: &[&str] = &["done", "error", "skipped", "cancelled"];

pub type After = Box<dyn FnOnce() + Send>;

#[derive(Default)]
pub struct State {
    jobs: HashMap<String, Obj>,
    order: Vec<String>,
    queue: VecDeque<String>,
    running: Vec<String>,
    total: u64,
    done: u64,
    errors: u64,
    auth_error: Option<String>,
    /// действие после загрузок, например запуск игры с модпаком
    pub after: Option<After>,
    /// выбранный в окне установки релиз (kind = install_resolved)
    rels: HashMap<String, Value>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::default()));
static CV: Condvar = Condvar::new();
static CANCEL: AtomicBool = AtomicBool::new(false);
/// параллельные загрузки не должны дважды поставить в очередь одну зависимость
static DEPS_LOCK: Mutex<()> = Mutex::new(());
/// общий запрос версий: остальные потоки ждут его, а не идут на портал сами
static PREFETCH_LOCK: Mutex<()> = Mutex::new(());

pub fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn is_finished(j: &Obj) -> bool {
    FINISHED.contains(&j.get("state").and_then(Value::as_str).unwrap_or(""))
}

fn set(jid: &str, kv: &[(&str, Value)]) {
    let mut st = state();
    if let Some(j) = st.jobs.get_mut(jid) {
        for (k, v) in kv {
            j.insert(k.to_string(), v.clone());
        }
    }
}

fn get(jid: &str, k: &str) -> Value {
    state().jobs.get(jid).and_then(|j| j.get(k).cloned()).unwrap_or(Value::Null)
}

fn gets(jid: &str, k: &str) -> String {
    get(jid, k).as_str().unwrap_or("").to_string()
}

/// Новая задача. extra — поля, которые нужно задать до того, как её возьмёт поток (dest, no_deps, message).
pub fn new_job(kind: &str, name: &str, version: Option<&str>, auto: bool, extra: &[(&str, Value)]) -> String {
    let jid = uuid::Uuid::new_v4().simple().to_string()[..10].to_string();
    let mut job = Obj::new();
    for (k, v) in [
        ("id", json!(jid)), ("kind", json!(kind)), ("name", json!(name)), ("version", json!(version)),
        ("state", json!("queued")), ("progress", json!(0.0)), ("message", json!("В очереди")),
        ("auto", json!(auto)), ("created", json!(now())),
    ] {
        job.insert(k.into(), v);
    }
    for (k, v) in extra {
        job.insert(k.to_string(), v.clone());
    }
    let mut st = state();
    if st.queue.is_empty() && st.running.is_empty() {
        // новая партия загрузок
        st.total = 0;
        st.done = 0;
        st.errors = 0;
        st.auth_error = None;
        let State { jobs, order, .. } = &mut *st;
        order.retain(|j| !jobs.get(j).map(is_finished).unwrap_or(true));
        jobs.retain(|k, _| order.contains(k));
    }
    st.jobs.insert(jid.clone(), job);
    st.order.push(jid.clone());
    st.queue.push_back(jid.clone());
    st.total += 1;
    CV.notify_one();
    jid
}

pub fn snapshot() -> Value {
    let st = state();
    let running: Vec<&Obj> = st.running.iter().filter_map(|j| st.jobs.get(j)).collect();
    let cur = running.first().map(|o| Value::Object((*o).clone())); // для полосы загрузки — первый запущенный
    let start = st.order.len().saturating_sub(300);
    let jobs: Vec<Value> = st.order[start..].iter().filter_map(|j| st.jobs.get(j)).map(|o| Value::Object(o.clone())).collect();
    json!({
        "jobs": jobs,
        "batch": {"total": st.total, "done": st.done, "errors": st.errors},
        "auth_error": st.auth_error,
        "current": cur,
        "running": running.len(),
        "active": !st.queue.is_empty() || !running.is_empty(),
    })
}

pub fn cancel_jobs() {
    let mut st = state();
    let q: Vec<String> = st.queue.drain(..).collect();
    for jid in q {
        if let Some(j) = st.jobs.get_mut(&jid) {
            j.insert("state".into(), json!("cancelled"));
            j.insert("message".into(), json!("Отменено"));
        }
        st.done += 1;
    }
    st.after = None;
    if !st.running.is_empty() {
        CANCEL.store(true, Ordering::SeqCst);
    }
}

pub fn clear_finished() {
    let mut st = state();
    let State { jobs, order, .. } = &mut *st;
    order.retain(|j| !jobs.get(j).map(is_finished).unwrap_or(true));
    jobs.retain(|k, _| order.contains(k));
}

pub fn set_after(f: After) {
    state().after = Some(f);
}

// ---------------------------------------------------------------- версии модов

/// Версии всех модов из очереди (и тех, что качаются) — одним пакетным запросом вместо запроса на каждый мод.
fn prefetch(extra: &[String], quiet: bool) -> Res<()> {
    let names: Vec<String> = {
        let st = state();
        st.queue
            .iter()
            .chain(st.running.iter())
            .filter_map(|j| st.jobs.get(j))
            .filter(|j| matches!(j.get("kind").and_then(Value::as_str), Some("install" | "update" | "download")))
            .filter_map(|j| j.get("name").and_then(Value::as_str).map(str::to_string))
            .collect()
    };
    let mut need: Vec<String> = extra
        .iter()
        .cloned()
        .chain(names)
        .collect::<HashSet<_>>()
        .into_iter()
        .filter(|n| portal::cached_releases(n).is_none())
        .collect();
    need.sort();
    if need.is_empty() || (quiet && need.len() < 2) {
        return Ok(()); // один мод get_releases запросит сам, когда до него дойдёт очередь
    }
    match portal::portal_batch(&need) {
        Ok(items) => {
            portal::remember_releases(&items);
            if need.len() > 1 {
                println!("[jobs] версии {} модов получены одним запросом", need.len());
            }
            Ok(())
        }
        Err(e) if quiet => {
            println!("[jobs] предзагрузка версий не удалась: {e}"); // не страшно: каждый мод запросит свои версии сам
            Ok(())
        }
        Err(e) => Err(e),
    }
}

pub fn prefetch_releases() {
    let _g = PREFETCH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _ = prefetch(&[], true);
}

/// Список релизов мода: из кэша, иначе пакетный запрос — сразу с остальными модами очереди.
fn get_releases(name: &str) -> Res<Vec<Value>> {
    if let Some(r) = portal::cached_releases(name) {
        return Ok(r);
    }
    {
        let _g = PREFETCH_LOCK.lock().unwrap_or_else(|e| e.into_inner()); // идёт общий запрос — дождаться его
        if portal::cached_releases(name).is_none() {
            prefetch(&[name.to_string()], false)?;
        }
    }
    portal::cached_releases(name).ok_or_else(|| Error::Msg(format!("Мод «{name}» не найден на портале")))
}

fn pick_release(name: &str, version: Option<&str>) -> Res<Value> {
    let rels = get_releases(name)?;
    if let Some(v) = version.filter(|v| !v.is_empty()) {
        if let Some(r) = rels.iter().find(|r| s(r, "version") == v) {
            return Ok(r.clone());
        }
    }
    portal::compatible_releases(&rels)
        .into_iter()
        .next()
        .ok_or_else(|| Error::Msg(format!("У «{name}» нет версии для Factorio {}", factorio_versions().join(", "))))
}

/// После скачивания: поставить в очередь недостающие/устаревшие обязательные зависимости.
fn queue_missing_deps(deps: &[String], parent: &str) {
    {
        let _g = DEPS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let installed = mods::installed_versions();
        let queued: HashSet<String> = {
            let st = state();
            st.jobs
                .values()
                .filter(|j| !is_finished(j))
                .filter_map(|j| j.get("name").and_then(Value::as_str).map(str::to_string))
                .collect()
        };
        for p in deps.iter().filter_map(|d| parse_dep(d)) {
            if is_builtin(&p.name) || queued.contains(&p.name) {
                continue;
            }
            let want = p.kind == "required" || p.kind == "nolink" || (p.kind == "optional" && cfg_bool("install_optional_deps"));
            if !want {
                continue;
            }
            match installed.get(&p.name) {
                None => {
                    new_job("install", &p.name, None, true, &[("message", json!(format!("Зависимость для {parent}")))]);
                }
                Some(have) if !version_ok(have, p.op.as_deref(), p.version.as_deref()) => {
                    new_job("update", &p.name, None, true, &[("message", json!(format!("Нужна новее для {parent}")))]);
                }
                _ => {}
            }
        }
    }
    prefetch_releases(); // версии новых зависимостей — тоже одним запросом
}

// ---------------------------------------------------------------- скачивание

enum Fail {
    Cancelled,
    Auth(String),
    Other(String),
}

impl From<Error> for Fail {
    fn from(e: Error) -> Self {
        match e {
            Error::Auth(m) => Fail::Auth(m),
            e => Fail::Other(e.to_string()),
        }
    }
}

impl From<std::io::Error> for Fail {
    fn from(e: std::io::Error) -> Self {
        Fail::Other(e.to_string())
    }
}

fn need_token() -> Result<(String, String), Fail> {
    let (u, t) = (cfg_str("username"), cfg_str("token"));
    if u.is_empty() || t.is_empty() {
        return Err(Fail::Other("Нет логина/токена factorio.com — укажите их в «Настройках»".into()));
    }
    Ok((u, t))
}

/// Скачать релиз. dest_dir = None — установить в папку модов игры; иначе просто сохранить zip в dest_dir.
fn download_release(jid: &str, name: &str, rel: &Value, dest_dir: Option<&Path>) -> Result<&'static str, Fail> {
    let (user, token) = need_token()?;
    let install = dest_dir.is_none();
    let dir: PathBuf = dest_dir.map(Path::to_path_buf).unwrap_or_else(mods_dir);
    fs::create_dir_all(&dir)?;
    let file_name = sv(rel, "file_name");
    if file_name.is_empty() || file_name.contains(['/', '\\']) {
        return Err(Fail::Other("Портал вернул странное имя файла".into()));
    }
    let target = dir.join(&file_name);
    if !install && target.is_file() {
        set(jid, &[("version", rel["version"].clone())]);
        return Ok("exists");
    }
    let part = dir.join(format!("{file_name}.part"));
    let url = format!("{PORTAL}{}?username={}&token={}", s(rel, "download_url"), enc(&user), enc(&token));
    set(jid, &[("state", json!("downloading")), ("message", json!(format!("Скачивание {file_name}"))), ("version", rel["version"].clone())]);
    let res = (|| -> Result<String, Fail> {
        let r = match AGENT.get(&url).timeout(Duration::from_secs(600)).call() {
            Ok(r) => r,
            Err(ureq::Error::Status(401 | 403, _)) => {
                return Err(Fail::Auth("Портал отказал в скачивании (403): логин или токен factorio.com недействителен. \
                    Возьмите новый токен на factorio.com/profile и вставьте его в «Настройках».".into()))
            }
            Err(ureq::Error::Status(c, r)) => return Err(Fail::Other(format!("Портал: {c} {}", r.status_text()))),
            Err(e) => return Err(Fail::Other(e.to_string())),
        };
        if r.content_type().contains("html") {
            return Err(Fail::Other("Портал вернул страницу входа — проверьте логин и токен".into()));
        }
        let total: u64 = r.header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
        let mut reader = r.into_reader();
        let mut f = fs::File::create(&part)?;
        let mut sha = Sha1::new();
        let mut buf = vec![0u8; 65536];
        let mut got: u64 = 0;
        let mut last_ui = std::time::Instant::now();
        loop {
            if CANCEL.load(Ordering::SeqCst) {
                return Err(Fail::Cancelled);
            }
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            f.write_all(&buf[..n])?;
            sha.update(&buf[..n]);
            got += n as u64;
            if last_ui.elapsed() > Duration::from_millis(150) {
                last_ui = std::time::Instant::now();
                set(jid, &[
                    ("progress", json!(if total > 0 { got as f64 / total as f64 } else { 0.0 })),
                    ("message", json!(format!("Скачивание {file_name} — {:.1} МБ", got as f64 / 1048576.0))),
                ]);
            }
        }
        f.flush()?;
        Ok(sha.finalize().iter().map(|b| format!("{b:02x}")).collect())
    })();
    let digest = match res {
        Ok(d) => d,
        Err(e) => {
            let _ = fs::remove_file(&part);
            return Err(e);
        }
    };
    let want = s(rel, "sha1");
    if !want.is_empty() && !digest.eq_ignore_ascii_case(want) {
        let _ = fs::remove_file(&part);
        return Err(Fail::Other("Контрольная сумма SHA1 не совпала — файл повреждён".into()));
    }
    if !install {
        // скачивание в отдельную папку: игру и mod-list.json не трогаем
        fs::rename(&part, &target)?;
        return Ok("saved");
    }
    set(jid, &[("state", json!("installing")), ("message", json!("Установка")), ("progress", json!(1.0))]);
    if !cfg_bool("keep_old_versions") {
        // удалить старые версии этого мода
        let re = regex::Regex::new(&format!(r"^{}_\d+\.\d+\.\d+\.zip$", regex::escape(name))).unwrap();
        if let Ok(rd) = fs::read_dir(&dir) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if n != file_name && re.is_match(&n) && e.path().is_file() {
                    let _ = fs::remove_file(e.path());
                }
            }
        }
    }
    fs::rename(&part, &target)?;
    let _g = file_lock();
    let mut states = mods::read_mod_list();
    if !states.contains_key(name) {
        states.insert(name.to_string(), true);
        mods::write_mod_list(&states);
    }
    Ok("installed")
}

/// Скачивание в папку: если эта версия мода уже есть в папке модов игры — копируем zip оттуда.
fn copy_installed(jid: &str) -> Result<bool, Fail> {
    let name = gets(jid, "name");
    let want = gets(jid, "version");
    let Some(rec) = mods::scan_mods().into_iter().find(|m| s(m, "name") == name && s(m, "kind") == "zip") else {
        return Ok(false);
    };
    if !want.is_empty() && want != s(&rec, "version") {
        return Ok(false);
    }
    let file = sv(&rec, "file");
    let src = mods_dir().join(&file);
    let dest = PathBuf::from(gets(jid, "dest"));
    fs::create_dir_all(&dest)?;
    let target = dest.join(&file);
    set(jid, &[("version", rec["version"].clone())]);
    let src_len = fs::metadata(&src)?.len();
    if target.is_file() && fs::metadata(&target).map(|m| m.len()).unwrap_or(0) == src_len {
        set(jid, &[("state", json!("done")), ("progress", json!(1.0)), ("message", json!(format!("Уже есть в папке: {file}")))]);
        return Ok(true);
    }
    set(jid, &[("state", json!("downloading")), ("message", json!(format!("Копирование из папки модов: {file}"))), ("progress", json!(0.0))]);
    let part = dest.join(format!("{file}.part"));
    let res = (|| -> Result<(), Fail> {
        let mut fi = fs::File::open(&src)?;
        let mut fo = fs::File::create(&part)?;
        let mut buf = vec![0u8; 1 << 20];
        let mut got = 0u64;
        loop {
            if CANCEL.load(Ordering::SeqCst) {
                return Err(Fail::Cancelled);
            }
            let n = fi.read(&mut buf)?;
            if n == 0 {
                break;
            }
            fo.write_all(&buf[..n])?;
            got += n as u64;
            set(jid, &[("progress", json!(got as f64 / src_len.max(1) as f64))]);
        }
        Ok(())
    })();
    if let Err(e) = res {
        let _ = fs::remove_file(&part);
        return Err(e);
    }
    fs::rename(&part, &target)?;
    set(jid, &[("state", json!("done")), ("progress", json!(1.0)), ("message", json!(format!("Скопировано из папки модов: {file}")))]);
    Ok(true)
}

fn run_job(jid: &str) {
    let kind = gets(jid, "kind");
    let name = gets(jid, "name");
    let res = (|| -> Result<(), Fail> {
        if kind == "download" && copy_installed(jid)? {
            return Ok(()); // нужная версия уже лежит в папке модов игры — скопировали, портал не нужен
        }
        need_token()?;
        match kind.as_str() {
            "install" | "update" => {
                set(jid, &[("state", json!("resolving")), ("message", json!("Поиск версии на портале"))]);
                let ver = if kind == "install" { Some(gets(jid, "version")) } else { None };
                let rel = pick_release(&name, ver.as_deref())?;
                let cur = mods::scan_mods().into_iter().find(|m| s(m, "name") == name);
                if let Some(c) = &cur {
                    if kind == "update" && !vcmp(s(&rel, "version"), s(c, "version")).is_gt() {
                        set(jid, &[("state", json!("skipped")), ("message", json!("Уже последняя версия")), ("progress", json!(1.0))]);
                        return Ok(());
                    }
                    if kind == "install" && s(c, "version") == s(&rel, "version") {
                        set(jid, &[("state", json!("skipped")), ("message", json!("Уже установлен")), ("progress", json!(1.0))]);
                        return Ok(());
                    }
                }
                download_release(jid, &name, &rel, None)?;
                // зависимости читаем из скачанного файла — без лишних запросов к порталу
                // (если пользователь сам выбрал зависимости в окне установки — ничего не добавляем)
                if !truthy(Some(&get(jid, "no_deps"))) {
                    queue_missing_deps(&mods::deps_from_file(s(&rel, "file_name")), &name);
                }
            }
            "download" => {
                // скачать zip в выбранную папку, не устанавливая в игру
                set(jid, &[("state", json!("resolving")), ("message", json!("Поиск версии на портале"))]);
                let ver = gets(jid, "version");
                let rel = pick_release(&name, Some(&ver))?;
                let dest = PathBuf::from(gets(jid, "dest"));
                let r = download_release(jid, &name, &rel, Some(&dest))?;
                let pre = if r == "exists" { "Уже есть в папке: " } else { "Сохранено: " };
                set(jid, &[("state", json!("done")), ("progress", json!(1.0)), ("message", json!(format!("{pre}{}", s(&rel, "file_name"))))]);
                return Ok(());
            }
            "install_resolved" => {
                let rel = state().rels.get(jid).cloned().ok_or(Fail::Other("нет данных релиза".into()))?;
                download_release(jid, &name, &rel, None)?;
            }
            _ => return Err(Fail::Other(format!("неизвестная задача {kind}"))),
        }
        let v = gets(jid, "version");
        set(jid, &[("state", json!("done")), ("progress", json!(1.0)), ("message", json!(format!("Готово: {name} {v}").trim().to_string()))]);
        Ok(())
    })();
    match res {
        Ok(()) => {}
        Err(Fail::Cancelled) => set(jid, &[("state", json!("cancelled")), ("message", json!("Отменено"))]),
        Err(Fail::Auth(m)) => {
            set(jid, &[("state", json!("error")), ("message", json!(m))]);
            // остальная очередь тоже упрётся в 403 — останавливаем её сразу
            let mut st = state();
            let q: Vec<String> = st.queue.drain(..).collect();
            for j in q {
                if let Some(o) = st.jobs.get_mut(&j) {
                    o.insert("state".into(), json!("cancelled"));
                    o.insert("message".into(), json!("Остановлено: нет доступа к порталу"));
                }
                st.done += 1;
            }
            st.after = None;
            st.auth_error = Some(m);
        }
        Err(Fail::Other(m)) => set(jid, &[("state", json!("error")), ("message", json!(m))]),
    }
    state().rels.remove(jid);
}

/// Следующая задача; мод, который уже качается в другом потоке, пропускаем — дойдём до него позже.
fn next_job(st: &mut State) -> Option<String> {
    let busy: HashSet<String> =
        st.running.iter().filter_map(|j| st.jobs.get(j)).filter_map(|j| j.get("name").and_then(Value::as_str).map(str::to_string)).collect();
    let i = st.queue.iter().position(|jid| {
        st.jobs.get(jid).and_then(|j| j.get("name").and_then(Value::as_str)).map(|n| !busy.contains(n)).unwrap_or(true)
    })?;
    st.queue.remove(i)
}

pub fn worker() {
    loop {
        let (jid, first_guard) = {
            let mut st = state();
            let jid = loop {
                if let Some(j) = next_job(&mut st) {
                    break j;
                }
                st = CV.wait(st).unwrap_or_else(|e| e.into_inner());
            };
            st.running.push(jid.clone());
            // началась партия загрузок — сразу берём версии всей очереди. Замок занимаем, пока очередь ещё у нас:
            // другие потоки в get_releases дождутся общего запроса, а не пойдут на портал сами
            let g = if st.running.len() == 1 { PREFETCH_LOCK.try_lock().ok() } else { None };
            (jid, g)
        };
        if let Some(g) = first_guard {
            let _ = prefetch(&[], true);
            drop(g);
        }
        run_job(&jid);
        let after = {
            let mut st = state();
            st.running.retain(|j| j != &jid);
            st.done += 1;
            if st.jobs.get(&jid).and_then(|j| j.get("state")).and_then(Value::as_str) == Some("error") {
                st.errors += 1;
            }
            if st.running.is_empty() {
                CANCEL.store(false, Ordering::SeqCst); // отмена действует, пока не остановятся все текущие загрузки
            }
            let after = if st.queue.is_empty() && st.running.is_empty() { st.after.take() } else { None };
            CV.notify_all(); // освободился мод — другой поток может взять пропущенную задачу
            after
        };
        if let Some(f) = after {
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_err() {
                eprintln!("[jobs] действие после загрузок завершилось с ошибкой");
            }
        }
    }
}

pub fn start_workers() {
    for _ in 0..DOWNLOAD_WORKERS {
        std::thread::spawn(worker);
    }
}
