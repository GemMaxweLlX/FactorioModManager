//! Модпаки как в Factorio: модпак — обычный мод `имя_версия.zip`, внутри только info.json с зависимостями
//! и иконка. Такой архив игра понимает сама: его можно положить в папку модов, выложить на портал, отдать другу.
//!
//! Старые модпаки программы (modpacks.json — просто списки модов) показываются как «старый формат»,
//! их можно превратить в zip-модпаки.
use crate::config::{self, app_dir, cfg, cfg_mut, file_lock, is_builtin, DLC_MODS};
use crate::util::*;
use crate::{detect, installs, jobs, mods};
use base64::Engine;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

static NAME_RE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^[A-Za-z0-9_-]{2,100}$").unwrap());
static VER_RE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^\d+\.\d+\.\d+$").unwrap());

/// Подпись программы в поле author модпака: «НИК, FactorioModManager».
const SIGNATURE: &str = "FactorioModManager";

/// Ник без подписи программы (при изменении пака подпись не должна удваиваться).
pub fn strip_signature(author: &str) -> String {
    let a = author.trim();
    let a = a.strip_suffix(SIGNATURE).map(|x| x.trim_end().trim_end_matches(',').trim_end()).unwrap_or(a);
    a.to_string()
}

// ---------------------------------------------------------------- старый формат (modpacks.json)

fn legacy_path() -> PathBuf {
    app_dir().join("modpacks.json")
}

fn load_legacy() -> Vec<Value> {
    read_json(legacy_path()).map(|d| arr(&d, "packs").to_vec()).unwrap_or_default()
}

fn save_legacy(packs: &[Value]) -> Result<(), String> {
    write_json(legacy_path(), &json!({ "packs": packs })).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------- список

struct Inst {
    id: String,
    title: String,
    version: String,
    mods_dir: PathBuf,
    game_dir: String,
}

fn insts() -> Vec<Inst> {
    installs::all()
        .iter()
        .map(|i| Inst {
            id: sv(i, "id"),
            title: sv(i, "title"),
            version: sv(i, "version"),
            mods_dir: PathBuf::from(s(i, "mods_dir")),
            game_dir: sv(i, "game_dir"),
        })
        .collect()
}

fn active_id() -> String {
    config::cfg_str("active_install")
}

/// Модпаки-архивы во всех установках (ключ "установка/имя") и старые модпаки ("legacy/название").
pub fn list() -> Value {
    let active = active_id();
    let active_ver = insts().into_iter().find(|i| i.id == active).map(|i| i.version).unwrap_or_default();
    let mut out = Vec::new();
    let mut seen_dirs = HashSet::new();
    for inst in insts() {
        if !seen_dirs.insert(norm_key(&inst.mods_dir.to_string_lossy())) {
            continue; // у двух установок общая папка модов — паки показываем один раз
        }
        let all = mods::scan_mods_at(&inst.mods_dir, &inst.game_dir);
        let by: HashMap<String, &Value> = all.iter().map(|m| (sv(m, "name"), m)).collect();
        for p in all.iter().filter(|m| truthy(m.get("modpack"))) {
            let deps: Vec<Value> = arr(p, "dependencies")
                .iter()
                .filter_map(|d| d.as_str().and_then(parse_dep))
                .filter(|d| d.kind != "incompatible")
                .map(|d| {
                    let m = by.get(&d.name);
                    let have = m.map(|m| sv(m, "version"));
                    json!({
                        "name": d.name, "title": m.map(|m| sv(m, "title")).unwrap_or_else(|| d.name.clone()),
                        "kind": d.kind, "op": d.op, "version": d.version, "builtin": is_builtin(&d.name),
                        "installed": have,
                        "enabled": m.map(|m| truthy(m.get("enabled"))).unwrap_or(false),
                        "satisfied": have.as_deref().map(|h| version_ok(h, d.op.as_deref(), d.version.as_deref())).unwrap_or(false),
                    })
                })
                .collect();
            let missing: Vec<String> = deps
                .iter()
                .filter(|d| matches!(s(d, "kind"), "required" | "nolink") && !truthy(d.get("satisfied")) && !truthy(d.get("builtin")))
                .map(|d| sv(d, "name"))
                .collect();
            let fv = sv(p, "factorio_version");
            let key = format!("{}/{}", inst.id, s(p, "name"));
            out.push(json!({
                "key": key, "name": s(p, "name"), "title": s(p, "title"), "version": s(p, "version"),
                "author": s(p, "author"), "description": s(p, "description"), "factorio_version": fv,
                "install": inst.id, "install_title": inst.title, "install_version": inst.version,
                "other_version": !active_ver.is_empty() && fv != active_ver,
                "file": s(p, "file"), "has_thumb": truthy(p.get("has_thumb")), "enabled": truthy(p.get("enabled")),
                "mods": deps.iter().filter(|d| !truthy(d.get("builtin"))).map(|d| sv(d, "name")).collect::<Vec<_>>(),
                "deps": deps, "missing": missing, "legacy": false,
                "active": cfg().get("active_pack").and_then(Value::as_str) == Some(&key),
            }));
        }
    }
    let installed: HashSet<String> = mods::scan_mods().iter().map(|m| sv(m, "name")).collect();
    for p in load_legacy() {
        let name = sv(&p, "name");
        let mods_list: Vec<String> = arr(&p, "mods").iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
        let missing: Vec<&String> = mods_list.iter().filter(|n| !installed.contains(*n) && !is_builtin(n)).collect();
        out.push(json!({
            "key": format!("legacy/{name}"), "name": name, "title": name, "description": s(&p, "description"),
            "mods": mods_list, "missing": missing, "legacy": true, "updated": p.get("updated").cloned().unwrap_or(Value::Null),
        }));
    }
    out.sort_by(|a, b| lower_cmp(s(a, "title"), s(b, "title")));
    json!({ "packs": out, "current": current_enabled(), "active": cfg().get("active_pack").cloned().unwrap_or(Value::Null) })
}

/// Включённые сейчас моды активной установки (без base) — для формы «Создать модпак».
pub fn current_enabled() -> Vec<Value> {
    let mut v: Vec<Value> = mods::scan_mods()
        .into_iter()
        .filter(|m| truthy(m.get("enabled")) && s(m, "name") != "base" && !truthy(m.get("modpack")))
        .map(|m| json!({"name": m["name"], "title": m["title"], "version": m["version"], "builtin": s(&m, "kind") == "builtin"}))
        .collect();
    v.sort_by(|a, b| s(b, "builtin").cmp(s(a, "builtin")).then_with(|| lower_cmp(s(a, "title"), s(b, "title"))));
    v
}

fn find(key: &str) -> Result<(Inst, Value), String> {
    let (iid, name) = key.split_once('/').ok_or("Модпак не найден")?;
    let inst = insts().into_iter().find(|i| i.id == iid).ok_or("Установка модпака не найдена")?;
    let rec = mods::scan_mods_at(&inst.mods_dir, &inst.game_dir)
        .into_iter()
        .find(|m| s(m, "name") == name && truthy(m.get("modpack")))
        .ok_or("Модпак не найден")?;
    Ok((inst, rec))
}

pub fn thumb(key: &str) -> Option<Vec<u8>> {
    let (inst, rec) = find(key).ok()?;
    mods::zip_member(&inst.mods_dir.join(s(&rec, "file")), "thumbnail.png")
}

// ---------------------------------------------------------------- создание

fn bump(v: &str) -> String {
    let t = vtuple(v);
    format!("{}.{}.{}", t.first().unwrap_or(&1), t.get(1).unwrap_or(&0), t.get(2).unwrap_or(&0) + 1)
}

/// Версии этого мода, уже лежащие в папке (zip и папки).
fn existing_versions(dir: &Path, name: &str) -> Vec<(String, PathBuf)> {
    let re = regex::Regex::new(&format!(r"^{}_(\d+\.\d+\.\d+)(\.zip)?$", regex::escape(name))).unwrap();
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            re.captures(&n).map(|c| (c[1].to_string(), e.path()))
        })
        .collect()
}

fn dep_string(d: &Value) -> Option<String> {
    let name = s(d, "name");
    if name.is_empty() || name == "base" {
        return None;
    }
    let prefix = match s(d, "kind") {
        "optional" => "? ",
        "hidden" => "(?) ",
        _ => "",
    };
    let ver = s(d, "version");
    let pin = match s(d, "pin") {
        "exact" if !ver.is_empty() => format!(" = {ver}"),
        "min" if !ver.is_empty() => format!(" >= {ver}"),
        _ => String::new(),
    };
    Some(format!("{prefix}{name}{pin}"))
}

fn write_zip(path: &Path, folder: &str, info: &Value, thumb: Option<&[u8]>) -> Result<(), String> {
    let tmp = path.with_extension("zip.part");
    let res = (|| -> zip::result::ZipResult<()> {
        let mut z = zip::ZipWriter::new(fs::File::create(&tmp)?);
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        z.add_directory(format!("{folder}/"), opts)?;
        z.start_file(format!("{folder}/info.json"), opts)?;
        z.write_all(serde_json::to_string_pretty(info).unwrap_or_default().as_bytes())?;
        if let Some(png) = thumb {
            z.start_file(format!("{folder}/thumbnail.png"), opts)?;
            z.write_all(png)?;
        }
        z.finish()?;
        Ok(())
    })();
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Не удалось записать архив модпака: {e}"));
    }
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// Создать или обновить модпак в папке модов активной установки.
/// b: {name, title, author, description, factorio_version, version?, deps:[{name, kind, pin, version}],
///     thumb: {type:"png", data:base64} | {type:"mod", name} | {type:"keep"} | null, old_key?}
pub fn create(b: &Value) -> Result<Value, String> {
    let name = s(b, "name").trim().to_string();
    if !NAME_RE.is_match(&name) {
        return Err("Внутреннее имя модпака: латиница, цифры, «-» и «_», от 2 символов".into());
    }
    if is_builtin(&name) {
        return Err("Это имя занято встроенным модом игры".into());
    }
    let title = Some(s(b, "title").trim()).filter(|t| !t.is_empty()).unwrap_or(&name).to_string();
    let fv = s(b, "factorio_version").trim().to_string();
    if !regex::Regex::new(r"^\d+\.\d+$").unwrap().is_match(&fv) {
        return Err("Версия Factorio — в виде 2.0 или 1.1".into());
    }
    // пак кладём в установку его версии (иначе игра другой версии ругается на мод не для неё), если такой нет — в активную
    let inst = insts()
        .into_iter()
        .find(|i| i.version == fv)
        .or_else(|| insts().into_iter().find(|i| i.id == active_id()))
        .ok_or("Нет активной установки")?;
    let dir = inst.mods_dir.clone();
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // такой мод уже есть и это не модпак — не затираем
    if mods::scan_mods_at(&dir, &inst.game_dir).iter().any(|m| s(m, "name") == name && !truthy(m.get("modpack"))) {
        return Err(format!("Мод с именем «{name}» уже установлен и это не модпак — выберите другое имя"));
    }
    let existing = existing_versions(&dir, &name);
    let mut version = Some(s(b, "version").trim().to_string()).filter(|v| VER_RE.is_match(v)).unwrap_or_else(|| "1.0.0".into());
    if let Some(max) = existing.iter().map(|(v, _)| v.clone()).max_by(|a, b| vcmp(a, b)) {
        // при изменении пака версия растёт, иначе в папке окажутся две версии одного пака
        if !vcmp(&version, &max).is_gt() {
            version = bump(&max);
        }
    }
    let mut deps = vec![format!("base >= {fv}")];
    deps.extend(arr(b, "deps").iter().filter_map(dep_string));
    // автор — тот, кто пользуется программой: из формы, иначе его ник из «Настроек», иначе его логин factorio.com.
    // Ник разработчика программы сюда не попадает никогда — только ник того, кто ей пользуется.
    let nick = [strip_signature(s(b, "author")), config::cfg_str("pack_author").trim().to_string(), config::cfg_str("username")]
        .into_iter()
        .find(|a| !a.is_empty())
        .unwrap_or_default();
    // «НИК, FactorioModManager»: кто сделал пак и в какой программе
    let author = if nick.is_empty() { SIGNATURE.to_string() } else { format!("{nick}, {SIGNATURE}") };
    let info = json!({
        "name": name, "version": version, "title": title,
        "author": author, "description": s(b, "description").trim(),
        "factorio_version": fv, "dependencies": deps,
    });
    // иконка: картинка из интерфейса (уже обрезана до квадрата 144×144), иконка мода или прежняя
    let thumb_data: Option<Vec<u8>> = match b.get("thumb").map(|t| s(t, "type")) {
        Some("png") => {
            let data = s(&b["thumb"], "data");
            let data = data.split_once("base64,").map(|x| x.1).unwrap_or(data);
            let png = base64::engine::general_purpose::STANDARD.decode(data).map_err(|_| "Иконка повреждена")?;
            if !png.starts_with(b"\x89PNG") || png.len() > 2_000_000 {
                return Err("Иконка должна быть PNG до 2 МБ".into());
            }
            Some(png)
        }
        Some("mod") => mods::thumb_bytes(s(&b["thumb"], "name")),
        Some("keep") => existing
            .iter()
            .max_by(|a, b| vcmp(&a.0, &b.0))
            .and_then(|(_, p)| mods::zip_member(p, "thumbnail.png")),
        _ => None,
    };
    let folder = format!("{name}_{version}");
    let target = dir.join(format!("{folder}.zip"));
    write_zip(&target, &folder, &info, thumb_data.as_deref())?;
    for (_, p) in existing {
        if p != target {
            let _ = if p.is_dir() { fs::remove_dir_all(&p) } else { fs::remove_file(&p) };
        }
    }
    // переименование (другое внутреннее имя) — старый пак убираем
    if let Some(old) = b.get("old_key").and_then(Value::as_str).filter(|k| !k.is_empty()) {
        if old != format!("{}/{name}", inst.id) {
            let _ = delete(old);
        }
    }
    {
        let _g = file_lock();
        let mut st = mods::read_mod_list_at(&dir);
        st.entry(name.clone()).or_insert(true);
        mods::write_mod_list_at(&dir, &st);
    }
    Ok(json!({"key": format!("{}/{name}", inst.id), "version": version, "file": target}))
}

// ---------------------------------------------------------------- применение и запуск

/// Включить модпак и всё, что ему нужно (вложенные обязательные зависимости тоже), остальное выключить.
/// Возвращает зависимости, которых не хватает: [{name, version (для «= x.y.z»)}].
pub fn apply(key: &str) -> Result<Vec<Value>, String> {
    let (inst, pack) = find(key)?;
    let all = mods::scan_mods_at(&inst.mods_dir, &inst.game_dir);
    let by: HashMap<String, &Value> = all.iter().map(|m| (sv(m, "name"), m)).collect();
    let mut want: HashSet<String> = ["base".to_string(), sv(&pack, "name")].into();
    let mut missing: Vec<Value> = Vec::new();
    let mut stack: Vec<(String, bool)> = Vec::new(); // (мод, из самого пака?)
    let push_deps = |m: &Value, from_pack: bool, stack: &mut Vec<(String, bool)>, missing: &mut Vec<Value>| {
        for d in arr(m, "dependencies").iter().filter_map(|d| d.as_str().and_then(parse_dep)) {
            let required = matches!(d.kind, "required" | "nolink");
            // необязательные и скрытые зависимости самого пака — тоже включаем, если установлены
            let wanted = required || (from_pack && matches!(d.kind, "optional" | "hidden"));
            if !wanted || d.name == "base" {
                continue;
            }
            match by.get(&d.name) {
                Some(have) if version_ok(s(have, "version"), d.op.as_deref(), d.version.as_deref()) => stack.push((d.name, false)),
                _ if required && !is_builtin(&d.name) => missing.push(json!({
                    "name": d.name, "version": if d.op.as_deref() == Some("=") { d.version.clone() } else { None },
                })),
                Some(_) => stack.push((d.name, false)), // встроенный или старая версия — всё равно включаем
                None => {}
            }
        }
    };
    push_deps(&pack, true, &mut stack, &mut missing);
    while let Some((n, _)) = stack.pop() {
        if want.insert(n.clone()) {
            if let Some(m) = by.get(&n) {
                push_deps(m, false, &mut stack, &mut missing);
            }
        }
    }
    {
        let _g = file_lock();
        let mut st: BTreeMap<String, bool> = mods::read_mod_list_at(&inst.mods_dir);
        for m in &all {
            let n = sv(m, "name");
            let on = want.contains(&n);
            st.insert(n, on);
        }
        for n in DLC_MODS {
            st.insert(n.to_string(), want.contains(*n));
        }
        mods::write_mod_list_at(&inst.mods_dir, &st);
    }
    cfg_mut().insert("active_pack".into(), json!(key));
    config::save_config();
    let mut seen = HashSet::new();
    missing.retain(|m| seen.insert(sv(m, "name")));
    Ok(missing)
}

/// Установка, в которой модпак запускается: его собственная, если её версия подходит, иначе любая подходящая.
fn install_for(key: &str) -> Result<String, String> {
    let (inst, pack) = find(key)?;
    let fv = sv(&pack, "factorio_version");
    if inst.version == fv || fv.is_empty() {
        return Ok(inst.id);
    }
    insts().into_iter().find(|i| i.version == fv).map(|i| i.id).ok_or_else(|| {
        format!("Для этого модпака нужна Factorio {fv} — она не найдена. Добавьте её установку (шапка окна → «Добавить установку…»).")
    })
}

/// «Запустить пак»: переключиться на установку нужной версии, применить пак, докачать недостающее и запустить.
pub fn launch(key: &str, download_missing: bool) -> Result<Value, String> {
    if detect::factorio_running() {
        return Err("Factorio уже запущен — закройте игру".into());
    }
    let iid = install_for(key)?;
    let (pack_inst, pack) = find(key)?;
    let mut key = key.to_string();
    if iid != pack_inst.id {
        // пак лежит у установки другой версии — переносим его туда, где он запустится (там, где он лежал, игра
        // другой версии ругалась бы на мод не для неё)
        let target = insts().into_iter().find(|i| i.id == iid).ok_or("Установка не найдена")?;
        fs::create_dir_all(&target.mods_dir).map_err(|e| e.to_string())?;
        let file = sv(&pack, "file");
        fs::copy(pack_inst.mods_dir.join(&file), target.mods_dir.join(&file)).map_err(|e| e.to_string())?;
        delete(&format!("{}/{}", pack_inst.id, s(&pack, "name")))?;
        key = format!("{iid}/{}", s(&pack, "name"));
    }
    let switched = iid != active_id();
    if switched {
        installs::switch(&iid)?;
    }
    let missing = apply(&key)?;
    if !missing.is_empty() && download_missing {
        for m in &missing {
            jobs::new_job("install", s(m, "name"), m.get("version").and_then(Value::as_str), false, &[]);
        }
        let k = key.clone();
        jobs::set_after(Box::new(move || {
            if let Err(e) = apply(&k).and_then(|_| launch_game()) {
                eprintln!("[packs] запуск после загрузок: {e}");
            }
        }));
        return Ok(json!({"queued": missing, "switched": switched, "key": key}));
    }
    launch_game()?;
    Ok(json!({"queued": [], "switched": switched, "key": key}))
}

pub fn delete(key: &str) -> Result<(), String> {
    if let Some(name) = key.strip_prefix("legacy/") {
        let packs: Vec<Value> = load_legacy().into_iter().filter(|p| s(p, "name") != name).collect();
        return save_legacy(&packs);
    }
    let (inst, pack) = find(key)?;
    let name = sv(&pack, "name");
    for (_, p) in existing_versions(&inst.mods_dir, &name) {
        let _ = if p.is_dir() { fs::remove_dir_all(&p) } else { fs::remove_file(&p) };
    }
    let _g = file_lock();
    let mut st = mods::read_mod_list_at(&inst.mods_dir);
    if st.remove(&name).is_some() {
        mods::write_mod_list_at(&inst.mods_dir, &st);
    }
    if cfg().get("active_pack").and_then(Value::as_str) == Some(key) {
        cfg_mut().remove("active_pack");
    }
    Ok(())
}

// ---------------------------------------------------------------- импорт, экспорт, перенос

/// Положить zip модпака (свой, чужой, скачанный с портала) в папку модов установки с подходящей версией.
pub fn import(path: &str) -> Result<Value, String> {
    let src = Path::new(path);
    let info = mods::info_from_zip(src).map_err(|e| format!("Не читается архив: {e}"))?.ok_or("В архиве нет info.json")?;
    let name = info.get("name").and_then(Value::as_str).unwrap_or("").to_string();
    let version = info.get("version").and_then(Value::as_str).unwrap_or("").to_string();
    if !NAME_RE.is_match(&name) || !VER_RE.is_match(&version) {
        return Err("Это не мод Factorio: в info.json нет имени или версии".into());
    }
    if !truthy(info.get("_modpack")) {
        return Err("В архиве есть код мода — это обычный мод, а не модпак. Его можно поставить как мод.".into());
    }
    let fv = info.get("factorio_version").and_then(Value::as_str).unwrap_or("").to_string();
    let target = insts()
        .into_iter()
        .find(|i| i.version == fv)
        .or_else(|| insts().into_iter().find(|i| i.id == active_id()))
        .ok_or("Нет установки для модпака")?;
    fs::create_dir_all(&target.mods_dir).map_err(|e| e.to_string())?;
    let file = format!("{name}_{version}.zip");
    for (v, p) in existing_versions(&target.mods_dir, &name) {
        if v != version {
            let _ = if p.is_dir() { fs::remove_dir_all(&p) } else { fs::remove_file(&p) };
        }
    }
    fs::copy(src, target.mods_dir.join(&file)).map_err(|e| e.to_string())?;
    let key = format!("{}/{name}", target.id);
    let pack = list()["packs"].as_array().and_then(|a| a.iter().find(|p| s(p, "key") == key).cloned()).unwrap_or(json!({}));
    Ok(json!({"key": key, "install": target.id, "install_title": target.title, "factorio_version": fv, "missing": pack["missing"]}))
}

/// «Сохранить как…»: копия zip модпака в выбранное место.
pub fn export(key: &str) -> Result<Value, String> {
    let (inst, pack) = find(key)?;
    let file = sv(&pack, "file");
    let Some(dest) = rfd::FileDialog::new().set_title("Сохранить модпак").set_file_name(&file).add_filter("Модпак Factorio", &["zip"]).save_file() else {
        return Ok(json!({"saved": null}));
    };
    fs::copy(inst.mods_dir.join(&file), &dest).map_err(|e| e.to_string())?;
    Ok(json!({ "saved": dest }))
}

fn slug(title: &str) -> String {
    const TR: &[(&str, &str)] = &[
        ("а", "a"), ("б", "b"), ("в", "v"), ("г", "g"), ("д", "d"), ("е", "e"), ("ё", "e"), ("ж", "zh"), ("з", "z"), ("и", "i"),
        ("й", "y"), ("к", "k"), ("л", "l"), ("м", "m"), ("н", "n"), ("о", "o"), ("п", "p"), ("р", "r"), ("с", "s"), ("т", "t"),
        ("у", "u"), ("ф", "f"), ("х", "h"), ("ц", "ts"), ("ч", "ch"), ("ш", "sh"), ("щ", "sch"), ("ъ", ""), ("ы", "y"), ("ь", ""),
        ("э", "e"), ("ю", "yu"), ("я", "ya"), ("і", "i"), ("ї", "yi"), ("є", "ye"), ("ґ", "g"),
    ];
    let mut out = String::new();
    for ch in title.to_lowercase().chars() {
        let c = ch.to_string();
        if let Some((_, t)) = TR.iter().find(|(k, _)| *k == c) {
            out.push_str(t);
        } else if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let s = out.trim_matches('-').to_string();
    if s.len() < 2 { format!("pack-{s}") } else { s }
}

/// Внутреннее имя для названия (латиницей) — подсказка для формы.
pub fn suggest_name(title: &str) -> String {
    slug(title)
}

/// Старый модпак (список модов) → zip-модпак в активной установке. Версии — «не ниже установленной».
pub fn migrate(key: &str) -> Result<Value, String> {
    let name = key.strip_prefix("legacy/").ok_or("Это не модпак старого формата")?;
    let pack = load_legacy().into_iter().find(|p| s(p, "name") == name).ok_or("Модпак не найден")?;
    let installed = mods::installed_versions();
    let deps: Vec<Value> = arr(&pack, "mods")
        .iter()
        .filter_map(Value::as_str)
        .filter(|n| *n != "base")
        .map(|n| json!({"name": n, "kind": "required", "pin": if is_builtin(n) { "any" } else { "min" }, "version": installed.get(n)}))
        .collect();
    let fv = config::factorio_versions().first().cloned().unwrap_or_else(|| "2.0".into());
    let mut internal = slug(name);
    let taken: HashSet<String> = installed.keys().cloned().collect();
    if taken.contains(&internal) {
        internal = (2..).map(|i| format!("{internal}-{i}")).find(|n| !taken.contains(n)).unwrap();
    }
    let r = create(&json!({
        "name": internal, "title": name, "description": s(&pack, "description"), "factorio_version": fv, "deps": deps,
    }))?;
    delete(key)?;
    Ok(r)
}

// ---------------------------------------------------------------- игра

pub fn launch_game() -> Result<(), String> {
    if detect::factorio_running() {
        return Err("Factorio уже запущен — закройте игру, чтобы применить моды".into());
    }
    let gd = config::game_dir();
    let exe = detect::game_exe(&gd);
    if exe.is_file() {
        let mut cmd = std::process::Command::new(&exe);
        if let Some(d) = exe.parent() {
            cmd.current_dir(d);
        }
        cmd.spawn().map_err(|e| format!("Не удалось запустить Factorio: {e}"))?;
        return Ok(());
    }
    if gd.to_lowercase().contains("steamapps") {
        open::that_detached("steam://rungameid/427520").map_err(|e| e.to_string())?;
        return Ok(());
    }
    Err("Не найден исполняемый файл Factorio — укажите папку игры в «Настройках»".into())
}
