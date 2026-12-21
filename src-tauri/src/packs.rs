//! Модпаки (modpacks.json, как в Python-версии) и запуск игры.
use crate::config::{self, app_dir, cfg_mut, file_lock, is_builtin, DLC_MODS};
use crate::detect;
use crate::jobs;
use crate::mods;
use crate::util::*;
use serde_json::{json, Value};
use std::collections::HashSet;

fn packs_path() -> std::path::PathBuf {
    app_dir().join("modpacks.json")
}

pub fn load_packs() -> Vec<Value> {
    read_json(packs_path()).map(|d| arr(&d, "packs").to_vec()).unwrap_or_default()
}

fn save_packs(packs: &[Value]) -> Result<(), String> {
    write_json(packs_path(), &json!({ "packs": packs })).map_err(|e| e.to_string())
}

/// Включённые сейчас моды (без base), как список для модпака.
pub fn current_enabled() -> Vec<String> {
    let states = mods::read_mod_list();
    let mut names: HashSet<String> = mods::scan_mods()
        .iter()
        .map(|m| sv(m, "name"))
        .filter(|n| *states.get(n).unwrap_or(&true))
        .collect();
    names.extend(DLC_MODS.iter().filter(|n| *states.get(**n).unwrap_or(&true)).map(|n| n.to_string()));
    names.remove("base");
    let mut v: Vec<String> = names.into_iter().collect();
    v.sort_by(|a, b| lower_cmp(a, b));
    v
}

pub fn pack_status(pack: &Value) -> Value {
    let installed: HashSet<String> = mods::scan_mods().iter().map(|m| sv(m, "name")).collect();
    let missing: Vec<String> = arr(pack, "mods")
        .iter()
        .filter_map(Value::as_str)
        .filter(|n| !installed.contains(*n) && !is_builtin(n))
        .map(str::to_string)
        .collect();
    let mut p = pack.clone();
    p["missing"] = json!(missing);
    p
}

pub fn save_pack(name: &str, mods_list: &[String], old_name: Option<&str>, description: &str) -> Result<Value, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Укажите название модпака".into());
    }
    let packs = load_packs();
    let old = old_name.filter(|o| !o.is_empty()).unwrap_or(name);
    if old != name && packs.iter().any(|p| s(p, "name") == name) {
        return Err(format!("Модпак «{name}» уже есть"));
    }
    let prev = packs.iter().find(|p| s(p, "name") == old);
    let mut m: Vec<String> = mods_list.iter().cloned().collect::<HashSet<_>>().into_iter().collect();
    m.sort_by(|a, b| lower_cmp(a, b));
    let pack = json!({
        "name": name, "description": description, "mods": m,
        "created": prev.and_then(|p| p.get("created").cloned()).unwrap_or(json!(now())),
        "updated": now(),
    });
    let mut packs: Vec<Value> = packs.iter().filter(|p| s(p, "name") != old).cloned().collect();
    packs.push(pack.clone());
    packs.sort_by(|a, b| lower_cmp(s(a, "name"), s(b, "name")));
    save_packs(&packs)?;
    Ok(pack)
}

pub fn delete_pack(name: &str) -> Result<(), String> {
    let packs: Vec<Value> = load_packs().into_iter().filter(|p| s(p, "name") != name).collect();
    save_packs(&packs)
}

/// Включить в mod-list.json ровно моды модпака (остальные — отключить; base всегда включён).
pub fn apply_pack(name: &str) -> Result<Value, String> {
    let pack = load_packs().into_iter().find(|p| s(p, "name") == name).ok_or("Модпак не найден")?;
    let want: HashSet<String> = arr(&pack, "mods").iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
    {
        let _g = file_lock();
        let mut states = mods::read_mod_list();
        for m in mods::scan_mods() {
            let n = sv(&m, "name");
            let on = want.contains(&n) || n == "base";
            states.insert(n, on);
        }
        for n in DLC_MODS {
            states.insert(n.to_string(), want.contains(*n));
        }
        mods::write_mod_list(&states);
    }
    cfg_mut().insert("active_pack".into(), json!(name));
    config::save_config();
    Ok(pack)
}

pub fn launch_pack(name: &str, download_missing: bool) -> Result<Value, String> {
    if detect::factorio_running() {
        return Err("Factorio уже запущен — закройте игру".into());
    }
    let pack = load_packs()
        .into_iter()
        .find(|p| s(p, "name") == name)
        .unwrap_or_else(|| json!({"name": name, "mods": []}));
    let pack = pack_status(&pack);
    let missing: Vec<String> = arr(&pack, "missing").iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
    if !missing.is_empty() && download_missing {
        for n in &missing {
            jobs::new_job("install", n, None, false, &[]);
        }
        let n = name.to_string();
        jobs::set_after(Box::new(move || {
            if let Err(e) = apply_pack(&n).and_then(|_| launch_game()) {
                eprintln!("[packs] запуск после загрузок: {e}");
            }
        }));
        return Ok(json!({ "queued": missing }));
    }
    apply_pack(name)?;
    launch_game()?;
    Ok(json!({"queued": []}))
}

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
