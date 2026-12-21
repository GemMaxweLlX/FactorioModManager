//! Несколько установок Factorio на одном компьютере (1.1, 2.0, …): у каждой своя папка игры, данных и модов.
//!
//! В config.json — "installs": [{id, title, version, game_dir, data_dir, mods_dir, factorio_versions}] и
//! "active_install". Корневые mods_dir / game_dir / data_dir / factorio_versions остаются и всегда равны
//! полям активной установки: остальной код и старые версии программы читают их как раньше.
use crate::config::{cfg, cfg_mut, default_data_dir, save_config};
use crate::detect;
use crate::util::*;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;

const SYNCED: &[&str] = &["game_dir", "data_dir", "mods_dir", "factorio_versions"];

fn short(v: &str) -> String {
    v.split('.').take(2).collect::<Vec<_>>().join(".")
}

fn title_for(game_dir: &str, data_dir: &str) -> String {
    if game_dir.is_empty() {
        return "Без папки игры".into();
    }
    if game_dir.to_lowercase().contains("steamapps") {
        return "Steam".into();
    }
    let name = Path::new(game_dir).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if norm_key(game_dir) == norm_key(data_dir) {
        format!("{name} (портативная)")
    } else {
        name
    }
}

fn new_id(base: &str, taken: &HashSet<String>) -> String {
    let mut slug: String = base
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if slug.is_empty() {
        slug = "factorio".into();
    }
    if !taken.contains(&slug) {
        return slug;
    }
    (2..).map(|i| format!("{slug}-{i}")).find(|s| !taken.contains(s)).unwrap()
}

fn ids(list: &[Value]) -> HashSet<String> {
    list.iter().map(|i| sv(i, "id")).collect()
}

/// Новая запись по папке игры (версия, write-data и mods — как у самой игры).
fn make(game_dir: &str, taken: &HashSet<String>) -> Value {
    let version = detect::base_version(game_dir).map(|v| short(&v)).unwrap_or_default();
    let data = detect::detect_data_dir(game_dir).unwrap_or_else(default_data_dir);
    let data_s = data.to_string_lossy().into_owned();
    let title = title_for(game_dir, &data_s);
    json!({
        "id": new_id(&format!("{title}-{version}"), taken),
        "title": title,
        "version": version,
        "game_dir": game_dir,
        "data_dir": data_s,
        "mods_dir": data.join("mods"),
        "factorio_versions": if version.is_empty() { json!([]) } else { json!([version]) },
    })
}

fn list_of(c: &Obj) -> Vec<Value> {
    c.get("installs").and_then(Value::as_array).cloned().unwrap_or_default()
}

/// Корневые поля ← активная установка.
fn mirror(c: &mut Obj) {
    let list = list_of(c);
    let active = c.get("active_install").and_then(Value::as_str).unwrap_or("").to_string();
    let Some(inst) = list.iter().find(|i| s(i, "id") == active).or(list.first()) else { return };
    c.insert("active_install".into(), inst["id"].clone());
    for k in SYNCED {
        if let Some(v) = inst.get(*k) {
            c.insert(k.to_string(), v.clone());
        }
    }
}

/// Активная установка ← корневые поля (после «Настроек», где их можно поменять вручную).
pub fn sync_active_from_root(c: &mut Obj) {
    let mut list = list_of(c);
    let active = c.get("active_install").and_then(Value::as_str).unwrap_or("").to_string();
    if let Some(inst) = list.iter_mut().find(|i| s(i, "id") == active) {
        for k in SYNCED {
            if let Some(v) = c.get(*k) {
                inst[*k] = v.clone();
            }
        }
        let gd = sv(inst, "game_dir");
        if let Some(v) = detect::base_version(&gd) {
            inst["version"] = json!(short(&v));
        }
    }
    c.insert("installs".into(), json!(list));
}

/// При запуске: перенести старый конфиг в список, обновить версии (игра обновляется), добавить новые найденные.
pub fn init(c: &mut Obj) {
    let mut list = list_of(c);
    if list.is_empty() {
        // старый конфиг: одна установка из корневых полей
        let gd = c.get("game_dir").and_then(Value::as_str).unwrap_or("").to_string();
        let mut first = make(&gd, &HashSet::new());
        for k in SYNCED {
            if let Some(v) = c.get(*k) {
                first[*k] = v.clone();
            }
        }
        first["title"] = json!(title_for(&gd, s(&first, "data_dir")));
        list.push(first);
    }
    for inst in list.iter_mut() {
        let gd = sv(inst, "game_dir");
        if let Some(v) = detect::base_version(&gd).map(|v| short(&v)) {
            let old = sv(inst, "version");
            if v != old {
                // игра обновилась (2.0 → 2.1): фильтр портала тоже, если он был «ровно эта версия»
                let fvs: Vec<String> = arr(inst, "factorio_versions").iter().filter_map(|x| x.as_str().map(str::to_string)).collect();
                if fvs.is_empty() || fvs == [old.clone()] {
                    inst["factorio_versions"] = json!([v]);
                }
                inst["version"] = json!(v);
            }
        }
    }
    let mut known: HashSet<String> = list.iter().map(|i| norm_key(s(i, "game_dir"))).collect();
    for h in c.get("hidden_installs").and_then(Value::as_array).into_iter().flatten() {
        known.insert(norm_key(h.as_str().unwrap_or(""))); // убранные вручную не добавляем снова
    }
    for (_, d, _) in detect::all_game_dirs() {
        if !known.contains(&norm_key(&d)) {
            let inst = make(&d, &ids(&list));
            println!("[installs] найдена ещё одна установка: {} {} — {d}", s(&inst, "title"), s(&inst, "version"));
            list.push(inst);
        }
    }
    c.insert("installs".into(), json!(list));
    mirror(c);
}

/// Список для интерфейса: с пометками «папки нет», «общая папка модов».
pub fn list() -> Value {
    let c = cfg();
    let list = list_of(&c);
    let active = c.get("active_install").cloned().unwrap_or(Value::Null);
    drop(c);
    let out: Vec<Value> = list
        .iter()
        .map(|i| {
            let mut i = i.clone();
            let mk = norm_key(s(&i, "mods_dir"));
            let shared = list.iter().filter(|o| norm_key(s(o, "mods_dir")) == mk).count() > 1;
            i["game_found"] = json!(detect::game_dir_ok(s(&i, "game_dir")));
            i["mods_dir_exists"] = json!(Path::new(s(&i, "mods_dir")).is_dir());
            i["shared_mods"] = json!(shared);
            i
        })
        .collect();
    json!({ "installs": out, "active": active })
}

pub fn all() -> Vec<Value> {
    list_of(&cfg())
}

pub fn switch(id: &str) -> Result<(), String> {
    let mut c = cfg_mut();
    if !list_of(&c).iter().any(|i| s(i, "id") == id) {
        return Err("Установка не найдена".into());
    }
    c.insert("active_install".into(), json!(id));
    c.remove("active_pack"); // модпак был применён в другой установке
    mirror(&mut c);
    drop(c);
    save_config();
    Ok(())
}

/// Добавить установку по папке игры (возвращает её id). Уже известная папка — просто вернуть её.
pub fn add(game_dir: &str, title: Option<&str>) -> Result<String, String> {
    let gd = game_dir.trim().trim_end_matches(['\\', '/']).to_string();
    if !detect::game_dir_ok(&gd) {
        return Err(format!("В папке «{gd}» нет Factorio (data/base/info.json)"));
    }
    let mut c = cfg_mut();
    let mut list = list_of(&c);
    if let Some(i) = list.iter().find(|i| norm_key(s(i, "game_dir")) == norm_key(&gd)) {
        return Ok(sv(i, "id"));
    }
    let mut inst = make(&gd, &ids(&list));
    if let Some(t) = title.map(str::trim).filter(|t| !t.is_empty()) {
        inst["title"] = json!(t);
    }
    let id = sv(&inst, "id");
    list.push(inst);
    c.insert("installs".into(), json!(list));
    let hidden: Vec<Value> = c.get("hidden_installs").and_then(Value::as_array).cloned().unwrap_or_default()
        .into_iter().filter(|h| norm_key(h.as_str().unwrap_or("")) != norm_key(&gd)).collect();
    c.insert("hidden_installs".into(), json!(hidden));
    drop(c);
    save_config();
    Ok(id)
}

pub fn rename(id: &str, title: &str) -> Result<(), String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("Укажите название".into());
    }
    let mut c = cfg_mut();
    let mut list = list_of(&c);
    let inst = list.iter_mut().find(|i| s(i, "id") == id).ok_or("Установка не найдена")?;
    inst["title"] = json!(title);
    c.insert("installs".into(), json!(list));
    drop(c);
    save_config();
    Ok(())
}

/// Убрать из списка (файлы игры и модов не трогаем). Последнюю — нельзя; активную — переключаемся на другую.
pub fn remove(id: &str) -> Result<(), String> {
    let mut c = cfg_mut();
    let all = list_of(&c);
    let removed = all.iter().find(|i| s(i, "id") == id).map(|i| sv(i, "game_dir")).ok_or("Установка не найдена")?;
    let list: Vec<Value> = all.into_iter().filter(|i| s(i, "id") != id).collect();
    if list.is_empty() {
        return Err("Это единственная установка — её нельзя убрать".into());
    }
    if c.get("active_install").and_then(Value::as_str) == Some(id) {
        c.insert("active_install".into(), list[0]["id"].clone());
        c.remove("active_pack");
    }
    c.insert("installs".into(), json!(list));
    // иначе при следующем запуске поиск найдёт её снова — запоминаем, что её убрали вручную
    let mut hidden: Vec<Value> = c.get("hidden_installs").and_then(Value::as_array).cloned().unwrap_or_default();
    if !removed.is_empty() {
        hidden.push(json!(removed));
    }
    c.insert("hidden_installs".into(), json!(hidden));
    mirror(&mut c);
    drop(c);
    save_config();
    Ok(())
}
