//! Установленные моды: info.json из zip/папок, локализация названий, mod-list.json, удаление и включение.
use crate::config::{self, cache_dir, file_lock, is_builtin, mod_lang, mods_dir};
use crate::util::*;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

// ---------------------------------------------------------------- локализация

/// Ищет [mod-name] / [mod-description] в .cfg-файлах локализации.
fn parse_locale(texts: &[String]) -> HashMap<String, HashMap<String, String>> {
    let mut out: HashMap<String, HashMap<String, String>> = HashMap::new();
    for text in texts {
        let mut section: Option<String> = None;
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('[') && line.ends_with(']') && line.len() >= 2 {
                section = Some(line[1..line.len() - 1].trim().to_string());
            } else if let Some(sec) = section.as_deref().filter(|s| *s == "mod-name" || *s == "mod-description") {
                if line.starts_with('#') || line.starts_with(';') {
                    continue;
                }
                if let Some((k, v)) = line.split_once('=') {
                    out.entry(sec.to_string())
                        .or_default()
                        .insert(k.trim().to_string(), v.trim().replace("\\n", "\n"));
                }
            }
        }
    }
    out
}

/// Название/описание мода из его локализации: выбранный язык, иначе английский, иначе info.json.
fn apply_locale(info: &mut Obj, texts: &[String], fallback: &[String]) {
    let loc = parse_locale(texts);
    let en = parse_locale(fallback);
    let n = info.get("name").and_then(Value::as_str).unwrap_or("").to_string();
    let pick = |sec: &str| {
        loc.get(sec).and_then(|m| m.get(&n)).or_else(|| en.get(sec).and_then(|m| m.get(&n))).cloned()
    };
    if let Some(t) = pick("mod-name") {
        if !(t.starts_with('[') && t.ends_with(']')) && !t.is_empty() {
            info.insert("title".into(), json!(t));
        }
    }
    if let Some(d) = pick("mod-description").filter(|d| !d.is_empty()) {
        info.insert("description".into(), json!(d));
    }
}

fn read_locale_dir(folder: &Path, code: &str) -> Vec<String> {
    let mut texts = Vec::new();
    if let Ok(rd) = fs::read_dir(folder.join("locale").join(code)) {
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        files.sort();
        for f in files {
            if f.extension().map(|e| e == "cfg").unwrap_or(false) {
                if let Ok(b) = fs::read(&f) {
                    texts.push(String::from_utf8_lossy(b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&b)).into_owned());
                }
            }
        }
    }
    texts
}

fn locale_texts(folder: &Path) -> (Vec<String>, Vec<String>) {
    let lang = mod_lang();
    let fb = if lang != "en" { read_locale_dir(folder, "en") } else { vec![] };
    (read_locale_dir(folder, &lang), fb)
}

// ---------------------------------------------------------------- zip

type Zip = zip::ZipArchive<File>;

fn open_zip(path: &Path) -> Result<Zip, String> {
    let f = File::open(path).map_err(|e| e.to_string())?;
    zip::ZipArchive::new(f).map_err(|e| e.to_string())
}

fn zip_read(z: &mut Zip, name: &str) -> Option<Vec<u8>> {
    let mut f = z.by_name(name).ok()?;
    let mut buf = Vec::with_capacity(f.size() as usize);
    f.read_to_end(&mut buf).ok()?;
    Some(buf)
}

fn zip_names(z: &Zip) -> Vec<String> {
    z.file_names().map(str::to_string).collect()
}

fn depth(n: &str) -> usize {
    n.matches('/').count()
}

/// info.json из zip мода (+ "_thumb" — путь к thumbnail.png внутри архива или null).
pub fn info_from_zip(path: &Path) -> Result<Option<Obj>, String> {
    let mut z = open_zip(path)?;
    let names = zip_names(&z);
    let mut cands: Vec<&String> = names.iter().filter(|n| n.ends_with("info.json") && depth(n) == 1).collect();
    if cands.is_empty() {
        cands = names.iter().filter(|n| n.ends_with("info.json")).collect();
    }
    cands.sort_by_key(|n| depth(n));
    let Some(first) = cands.first().map(|s| s.to_string()) else { return Ok(None) };
    let data = zip_read(&mut z, &first).ok_or("не читается info.json")?;
    let mut info = match serde_json::from_str::<Value>(&decode_text(&data)).map_err(|e| e.to_string())? {
        Value::Object(o) => o,
        _ => return Err("info.json — не объект".into()),
    };
    let top = first.rsplit_once('/').map(|(t, _)| t.to_string()).unwrap_or_default();
    let tname = if top.is_empty() { "thumbnail.png".to_string() } else { format!("{top}/thumbnail.png") };
    info.insert("_thumb".into(), if names.contains(&tname) { json!(tname) } else { Value::Null });
    // модпак: в архиве нет ничего, кроме info.json, иконки и списка изменений (ни одного .lua)
    let only_meta = names.iter().filter(|n| !n.ends_with('/')).all(|n| {
        let base = n.rsplit('/').next().unwrap_or("");
        depth(n) <= 1 && matches!(base, "info.json" | "thumbnail.png" | "changelog.txt")
    });
    info.insert("_modpack".into(), json!(only_meta));
    Ok(Some(info))
}

fn info_from_zip_localized(path: &Path) -> Result<Option<Obj>, String> {
    let Some(mut info) = info_from_zip(path)? else { return Ok(None) };
    if let Ok(mut z) = open_zip(path) {
        let names = zip_names(&z);
        let mut grab = |code: &str| -> Vec<String> {
            let pat = format!("/locale/{code}/");
            names
                .iter()
                .filter(|n| format!("/{n}").contains(&pat) && n.ends_with(".cfg") && depth(n) <= 3)
                .filter_map(|n| zip_read(&mut z, n))
                .map(|b| String::from_utf8_lossy(b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&b)).into_owned())
                .collect()
        };
        let lang = mod_lang();
        let texts = grab(&lang);
        let fb = if lang != "en" { grab("en") } else { vec![] };
        apply_locale(&mut info, &texts, &fb);
    }
    Ok(Some(info))
}

// ---------------------------------------------------------------- кэш сканирования

#[derive(Clone)]
struct CacheItem {
    mtime: u128,
    size: u64,
    info: Option<Obj>,
    kind: Option<String>,
}

static INFO_CACHE: LazyLock<Mutex<(HashMap<String, CacheItem>, bool)>> =
    LazyLock::new(|| Mutex::new((HashMap::new(), false)));

fn scan_cache_path() -> PathBuf {
    cache_dir().join("scan-rs.json")
}

fn cache_tag() -> String {
    format!("{}/rs2", mod_lang())
}

pub fn clear_info_cache() {
    let mut c = INFO_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    c.0.clear();
    c.1 = false;
}

pub fn load_scan_cache() {
    let data = read_obj(scan_cache_path());
    if data.get("lang").and_then(Value::as_str) != Some(&cache_tag()) {
        return;
    }
    let mut c = INFO_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(Value::Object(items)) = data.get("items") {
        for (full, v) in items {
            let a = v.as_array().cloned().unwrap_or_default();
            if a.len() != 4 {
                continue;
            }
            let mtime = a[0].as_str().and_then(|s| s.parse().ok()).unwrap_or(0);
            c.0.insert(full.clone(), CacheItem {
                mtime,
                size: a[1].as_u64().unwrap_or(0),
                info: a[2].as_object().cloned(),
                kind: a[3].as_str().map(str::to_string),
            });
        }
    }
}

fn save_scan_cache() {
    let mut c = INFO_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if !c.1 {
        return;
    }
    c.1 = false;
    let items: serde_json::Map<String, Value> = c
        .0
        .iter()
        .filter(|(_, v)| v.info.is_some())
        .map(|(k, v)| (k.clone(), json!([v.mtime.to_string(), v.size, v.info, v.kind])))
        .collect();
    drop(c);
    let _ = fs::create_dir_all(cache_dir());
    let _ = write_json(scan_cache_path(), &json!({"lang": cache_tag(), "items": items}));
}

fn mtime_ns(md: &fs::Metadata) -> u128 {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// info.json мода с кэшем по (mtime, size).
fn read_entry(full: &Path, entry: &str) -> (Option<Obj>, Option<String>) {
    let Ok(md) = fs::metadata(full) else { return (None, None) };
    let key = full.to_string_lossy().into_owned();
    let is_zip = entry.to_lowercase().ends_with(".zip") && md.is_file();
    let ij = full.join("info.json");
    let (mt, size) = if md.is_dir() {
        match fs::metadata(&ij) {
            Ok(m) => (mtime_ns(&m), md.len()),
            Err(_) => return (None, None),
        }
    } else {
        (mtime_ns(&md), md.len())
    };
    {
        let c = INFO_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(it) = c.0.get(&key) {
            if it.mtime == mt && it.size == size {
                return (it.info.clone(), it.kind.clone());
            }
        }
    }
    let (info, kind): (Option<Obj>, Option<String>) = if is_zip {
        match info_from_zip_localized(full) {
            Ok(i) => (i, Some("zip".into())),
            Err(e) => (Some(broken(entry, &e)), Some("broken".into())),
        }
    } else if md.is_dir() {
        match read_json(&ij) {
            Some(Value::Object(mut info)) => {
                let has_thumb = full.join("thumbnail.png").is_file();
                info.insert("_thumb".into(), if has_thumb { json!("thumbnail.png") } else { Value::Null });
                let (t, fb) = locale_texts(full);
                apply_locale(&mut info, &t, &fb);
                (Some(info), Some("folder".into()))
            }
            Some(_) => (Some(broken(entry, "info.json — не объект")), Some("broken".into())),
            None => (None, Some("folder".into())),
        }
    } else {
        (None, None)
    };
    let mut c = INFO_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    c.0.insert(key, CacheItem { mtime: mt, size, info: info.clone(), kind: kind.clone() });
    c.1 = true;
    (info, kind)
}

fn broken(entry: &str, err: &str) -> Obj {
    let mut o = Obj::new();
    o.insert("name".into(), json!(entry));
    o.insert("version".into(), json!("?"));
    o.insert("title".into(), json!(entry));
    o.insert("_error".into(), json!(err));
    o
}

// ---------------------------------------------------------------- mod-list.json

pub fn read_mod_list() -> BTreeMap<String, bool> {
    read_mod_list_at(&mods_dir())
}

pub fn read_mod_list_at(dir: &Path) -> BTreeMap<String, bool> {
    let data = read_json(dir.join("mod-list.json")).unwrap_or(json!({"mods": []}));
    arr(&data, "mods")
        .iter()
        .filter_map(|m| {
            let n = m.get("name")?.as_str()?;
            Some((n.to_string(), m.get("enabled").and_then(Value::as_bool).unwrap_or(true)))
        })
        .collect()
}

pub fn write_mod_list(states: &BTreeMap<String, bool>) {
    write_mod_list_at(&mods_dir(), states)
}

/// base всегда первым и всегда включён.
pub fn write_mod_list_at(dir: &Path, states: &BTreeMap<String, bool>) {
    let path = dir.join("mod-list.json");
    let bak = path.with_extension("json.fmm-backup");
    if path.is_file() && !bak.is_file() {
        let _ = fs::copy(&path, &bak); // однократная резервная копия исходного mod-list.json
    }
    let mut names: Vec<&String> = states.keys().filter(|n| n.as_str() != "base").collect();
    names.sort_by(|a, b| lower_cmp(a, b));
    let mut mods = vec![json!({"name": "base", "enabled": true})];
    mods.extend(names.into_iter().map(|n| json!({"name": n, "enabled": states[n]})));
    let _ = write_json(&path, &json!({ "mods": mods }));
}

// ---------------------------------------------------------------- список модов

fn builtin_names(gd: &str) -> Vec<String> {
    let mut names = Vec::new();
    if let Ok(rd) = fs::read_dir(Path::new(gd).join("data")) {
        let mut all: Vec<String> = rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        all.sort();
        for n in all {
            if n != "base" && n != "core" && Path::new(gd).join("data").join(&n).join("info.json").is_file() {
                names.push(n);
            }
        }
    }
    let mut out = vec!["base".to_string()];
    out.extend(names);
    out
}

fn ostr(o: &Obj, k: &str) -> String {
    o.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn deps_of(o: &Obj, default: Value) -> Value {
    match o.get("dependencies") {
        Some(Value::Array(a)) => Value::Array(a.clone()),
        _ => default,
    }
}

pub fn scan_mods() -> Vec<Value> {
    scan_mods_at(&mods_dir(), &config::game_dir())
}

/// Моды в папке `d`; встроенные — из папки игры `gd` (пустая — без встроенных).
pub fn scan_mods_at(d: &Path, gd: &str) -> Vec<Value> {
    let mut found: BTreeMap<String, Value> = BTreeMap::new();
    if !d.is_dir() {
        return vec![];
    }
    if let Ok(rd) = fs::read_dir(d) {
        for e in rd.flatten() {
            let entry = e.file_name().to_string_lossy().into_owned();
            if entry.ends_with(".part") || entry == "mod-list.json" || entry == "mod-settings.dat" {
                continue;
            }
            let full = e.path();
            let (Some(info), kind) = read_entry(&full, &entry) else { continue };
            let Some(name) = info.get("name").and_then(Value::as_str).map(str::to_string) else { continue };
            let kind = kind.unwrap_or_default();
            let title = Some(ostr(&info, "title")).filter(|t| !t.is_empty()).unwrap_or_else(|| name.clone());
            let rec = json!({
                "name": name,
                "version": info.get("version").and_then(Value::as_str).unwrap_or("?"),
                "title": title,
                "author": ostr(&info, "author"),
                "description": ostr(&info, "description"),
                "homepage": ostr(&info, "homepage"),
                "contact": ostr(&info, "contact"),
                "factorio_version": info.get("factorio_version").and_then(Value::as_str).unwrap_or("0.12"),
                "dependencies": deps_of(&info, json!(["base"])),
                "file": entry,
                "kind": kind,
                "size": if kind == "zip" { e.metadata().map(|m| m.len()).unwrap_or(0) } else { 0 },
                "has_thumb": truthy(info.get("_thumb")),
                "modpack": kind == "zip" && truthy(info.get("_modpack")),
                "error": info.get("_error").cloned().unwrap_or(Value::Null),
            });
            match found.get_mut(&name) {
                None => {
                    found.insert(name, rec);
                }
                Some(prev) => {
                    if vcmp(s(&rec, "version"), s(prev, "version")).is_gt() {
                        let mut rec = rec;
                        let mut others: Vec<Value> = arr(prev, "other_files").to_vec();
                        others.push(prev["file"].clone());
                        rec["other_files"] = Value::Array(others);
                        *prev = rec;
                    } else {
                        let mut others: Vec<Value> = arr(prev, "other_files").to_vec();
                        others.push(rec["file"].clone());
                        prev["other_files"] = Value::Array(others);
                    }
                }
            }
        }
    }
    if !gd.is_empty() {
        let core = Path::new(gd).join("data").join("core");
        for (i, bn) in builtin_names(gd).iter().enumerate() {
            let bdir = Path::new(gd).join("data").join(bn);
            let Some(Value::Object(mut info)) = read_json(bdir.join("info.json")) else { continue };
            let (mut t, mut fb) = locale_texts(&core);
            let (t2, fb2) = locale_texts(&bdir);
            t.extend(t2);
            fb.extend(fb2);
            apply_locale(&mut info, &t, &fb);
            let ver = info.get("version").and_then(Value::as_str).unwrap_or("?").to_string();
            let fv = Some(ostr(&info, "factorio_version"))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| ver.split('.').take(2).collect::<Vec<_>>().join("."));
            let title = Some(ostr(&info, "title")).filter(|t| !t.is_empty()).unwrap_or_else(|| bn.clone());
            found.insert(bn.clone(), json!({
                "name": bn, "version": ver, "title": title,
                "author": ostr(&info, "author"), "description": ostr(&info, "description"),
                "homepage": ostr(&info, "homepage"), "contact": ostr(&info, "contact"),
                "factorio_version": fv, "dependencies": deps_of(&info, json!([])),
                "file": bdir.to_string_lossy(), "kind": "builtin", "size": 0,
                "has_thumb": bdir.join("thumbnail.png").is_file(), "error": null, "order": i,
            }));
        }
    }
    let states = read_mod_list_at(d);
    let names: HashSet<String> = found.keys().cloned().collect();
    for rec in found.values_mut() {
        let name = sv(rec, "name");
        let enabled = name == "base" || *states.get(&name).unwrap_or(&true);
        let missing: Vec<String> = arr(rec, "dependencies")
            .iter()
            .filter_map(|x| x.as_str().and_then(parse_dep))
            .filter(|p| (p.kind == "required" || p.kind == "nolink") && !is_builtin(&p.name) && !names.contains(&p.name))
            .map(|p| p.name)
            .collect();
        rec["enabled"] = json!(enabled);
        rec["missing_deps"] = json!(missing);
    }
    save_scan_cache();
    let mut out: Vec<Value> = found.into_values().collect();
    out.sort_by(|a, b| {
        let oa = a.get("order").and_then(Value::as_u64).unwrap_or(99);
        let ob = b.get("order").and_then(Value::as_u64).unwrap_or(99);
        oa.cmp(&ob).then_with(|| lower_cmp(s(a, "title"), s(b, "title")))
    });
    out
}

pub fn installed_versions() -> HashMap<String, String> {
    installed_versions_at(&mods_dir(), &config::game_dir())
}

pub fn installed_versions_at(d: &Path, gd: &str) -> HashMap<String, String> {
    scan_mods_at(d, gd).iter().map(|m| (sv(m, "name"), sv(m, "version"))).collect()
}

fn mod_file(name: &str) -> Option<(Value, PathBuf)> {
    scan_mods().into_iter().find(|r| s(r, "name") == name).map(|r| {
        let full = if s(&r, "kind") == "builtin" { PathBuf::from(s(&r, "file")) } else { mods_dir().join(s(&r, "file")) };
        (r, full)
    })
}

fn read_member(rec: &Value, full: &Path, member: &str) -> Option<Vec<u8>> {
    if s(rec, "kind") == "zip" {
        let info = info_from_zip(full).ok()??;
        let mut z = open_zip(full).ok()?;
        let thumb = info.get("_thumb").and_then(Value::as_str).unwrap_or("");
        let top = if thumb.contains('/') {
            thumb.rsplit_once('/').map(|(t, _)| t.to_string()).unwrap_or_default()
        } else {
            zip_names(&z)
                .iter()
                .find(|n| n.ends_with("/info.json") && depth(n) == 1)
                .map(|n| n.split('/').next().unwrap_or("").to_string())
                .unwrap_or_default()
        };
        let path = if top.is_empty() { member.to_string() } else { format!("{top}/{member}") };
        return zip_read(&mut z, &path);
    }
    fs::read(full.join(member)).ok()
}

/// Файл из zip мода (путь внутри — от папки мода), например thumbnail.png модпака в папке другой установки.
pub fn zip_member(path: &Path, member: &str) -> Option<Vec<u8>> {
    read_member(&json!({"kind": "zip"}), path, member)
}

pub fn thumb_bytes(name: &str) -> Option<Vec<u8>> {
    let (rec, full) = mod_file(name)?;
    if !truthy(rec.get("has_thumb")) {
        return None;
    }
    read_member(&rec, &full, "thumbnail.png")
}

pub fn local_changelog(name: &str) -> String {
    let Some((rec, full)) = mod_file(name) else { return String::new() };
    if s(&rec, "kind") == "broken" {
        return String::new();
    }
    read_member(&rec, &full, "changelog.txt").map(|b| decode_text(&b)).unwrap_or_default()
}

/// Зависимости из скачанного zip — без лишних запросов к порталу.
pub fn deps_from_file(dir: &Path, file_name: &str) -> Vec<String> {
    info_from_zip(&dir.join(file_name))
        .ok()
        .flatten()
        .and_then(|i| i.get("dependencies").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect()
}

// ---------------------------------------------------------------- действия

pub fn delete_mod(name: &str) -> Result<Vec<String>, String> {
    let d = mods_dir();
    let mut removed = Vec::new();
    for rec in scan_mods() {
        if s(&rec, "name") != name {
            continue;
        }
        if s(&rec, "kind") == "builtin" {
            return Err("Встроенные моды игры удалить нельзя".into());
        }
        let mut files = vec![sv(&rec, "file")];
        files.extend(arr(&rec, "other_files").iter().filter_map(|v| v.as_str().map(str::to_string)));
        for f in files {
            let full = d.join(&f);
            if full.is_dir() {
                fs::remove_dir_all(&full).map_err(|e| e.to_string())?;
            } else if full.is_file() {
                fs::remove_file(&full).map_err(|e| e.to_string())?;
            }
            removed.push(f);
        }
    }
    let _g = file_lock();
    let mut states = read_mod_list();
    if states.remove(name).is_some() {
        write_mod_list(&states);
    }
    Ok(removed)
}

pub fn set_enabled(names: &[String], enabled: bool) {
    let _g = file_lock();
    let mut states = read_mod_list();
    for rec in scan_mods() {
        states.entry(sv(&rec, "name")).or_insert(true);
    }
    for n in names {
        if n != "base" {
            // base всегда включён
            states.insert(n.clone(), enabled);
        }
    }
    write_mod_list(&states);
}

pub fn apply_states(new_states: &serde_json::Map<String, Value>) {
    let _g = file_lock();
    let mut states = read_mod_list();
    for (n, v) in new_states {
        if n != "base" {
            states.insert(n.clone(), truthy(Some(v)));
        }
    }
    write_mod_list(&states);
}
