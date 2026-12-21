//! Пути программы, config.json, язык. Формат config.json тот же, что у Python-версии.
use crate::detect;
use crate::util::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock, RwLock};

pub const APP_NAME: &str = "Factorio Mod Manager";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const PORTAL: &str = "https://mods.factorio.com";
pub const USER_AGENT: &str = concat!("FactorioModManager/", env!("CARGO_PKG_VERSION"), " (+standalone)");
pub const BUILTIN_MODS: &[&str] = &["base", "core", "space-age", "quality", "elevated-rails", "recycler"];
pub const DLC_MODS: &[&str] = &["space-age", "quality", "elevated-rails", "recycler"];
pub const PORTAL_LIST_TTL: f64 = 6.0 * 3600.0;
/// язык интерфейса → код локали Factorio (папка locale/<код> внутри модов)
pub const FACTORIO_LOCALE: &[(&str, &str)] =
    &[("ru", "ru"), ("en", "en"), ("uk", "uk"), ("de", "de"), ("pl", "pl"), ("es", "es-ES")];

pub fn is_builtin(name: &str) -> bool {
    BUILTIN_MODS.contains(&name)
}

/// Общий замок для mod-list.json и других файлов (как `lock` в Python-версии).
pub static LOCK: Mutex<()> = Mutex::new(());

pub fn file_lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

static APP_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Папка настроек/кэша/модпаков. Портативный режим — если рядом с exe лежит config.json или portable.txt;
/// FMM_APP_DIR — для разработки и проверок (не трогать настоящие данные).
pub fn app_dir() -> &'static Path {
    APP_DIR.get_or_init(|| {
        if let Ok(d) = std::env::var("FMM_APP_DIR") {
            let p = PathBuf::from(d);
            let _ = std::fs::create_dir_all(&p);
            return p;
        }
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));
        if exe_dir.join("portable.txt").exists() || exe_dir.join("config.json").exists() {
            return exe_dir;
        }
        let base = if cfg!(windows) {
            std::env::var_os("APPDATA").map(PathBuf::from)
        } else if cfg!(target_os = "macos") {
            home().map(|h| h.join("Library").join("Application Support"))
        } else {
            std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| home().map(|h| h.join(".config")))
        };
        let p = base.or_else(home).unwrap_or_else(|| exe_dir.clone()).join("FactorioModManager");
        let _ = std::fs::create_dir_all(&p);
        p
    })
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

pub fn config_path() -> PathBuf {
    app_dir().join("config.json")
}

pub fn cache_dir() -> PathBuf {
    app_dir().join("cache")
}

/// Папка write-data игры по умолчанию (там mods, saves, player-data.json).
pub fn default_data_dir() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Factorio")
    } else if cfg!(target_os = "macos") {
        home().unwrap_or_default().join("Library/Application Support/factorio")
    } else {
        home().unwrap_or_default().join(".factorio")
    }
}

pub static CFG: LazyLock<RwLock<Obj>> = LazyLock::new(|| RwLock::new(load_config()));

pub fn cfg() -> std::sync::RwLockReadGuard<'static, Obj> {
    CFG.read().unwrap_or_else(|e| e.into_inner())
}

pub fn cfg_mut() -> std::sync::RwLockWriteGuard<'static, Obj> {
    CFG.write().unwrap_or_else(|e| e.into_inner())
}

pub fn cfg_str(k: &str) -> String {
    cfg().get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

pub fn cfg_bool(k: &str) -> bool {
    truthy(cfg().get(k))
}

pub fn mods_dir() -> PathBuf {
    PathBuf::from(cfg_str("mods_dir"))
}

pub fn game_dir() -> String {
    cfg_str("game_dir")
}

pub fn factorio_versions() -> Vec<String> {
    cfg().get("factorio_versions")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

fn load_config() -> Obj {
    let mut cfg = read_obj(config_path());
    if !cfg.contains_key("mods_dir") || !cfg.contains_key("factorio_versions") {
        let (v, game, data, mods) = detect::detect_paths();
        cfg.entry("mods_dir").or_insert(json!(mods));
        cfg.entry("data_dir").or_insert(json!(data));
        cfg.entry("game_dir").or_insert(json!(game.unwrap_or_default()));
        cfg.entry("factorio_versions").or_insert(json!([v.unwrap_or_else(|| "2.0".into())]));
    } else if !detect::game_dir_ok(cfg.get("game_dir").and_then(Value::as_str).unwrap_or("")) {
        // конфиг от старой версии, где игра не нашлась (Steam не в Program Files): ищем снова
        if let (_, Some(gd)) = detect::detect_game_version(None) {
            cfg.insert("game_dir".into(), json!(gd));
            let mods_ok = cfg.get("mods_dir").and_then(Value::as_str).map(|m| Path::new(m).is_dir()).unwrap_or(false);
            if !mods_ok {
                let data = detect::detect_data_dir(&gd).unwrap_or_else(default_data_dir);
                cfg.insert("mods_dir".into(), json!(data.join("mods")));
                cfg.insert("data_dir".into(), json!(data));
            }
            let _ = write_json(config_path(), &Value::Object(cfg.clone()));
        }
    }
    if !cfg.contains_key("data_dir") {
        let parent = Path::new(cfg.get("mods_dir").and_then(Value::as_str).unwrap_or(""))
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        cfg.insert("data_dir".into(), json!(parent));
    }
    for (k, v) in [
        ("game_dir", json!("")),
        ("username", json!("")),
        ("token", json!("")),
        ("keep_old_versions", json!(false)),
        ("install_optional_deps", json!(false)),
        ("background", json!("image")), // off | image | live
        ("lang", json!("auto")),       // язык интерфейса и названий модов; auto — как в системе
        ("sound", json!(true)),
        ("volume", json!(60)),
    ] {
        cfg.entry(k).or_insert(v);
    }
    if !matches!(cfg.get("background").and_then(Value::as_str), Some("off" | "image" | "live")) {
        cfg.insert("background".into(), json!("image")); // симуляция убрана
    }
    crate::installs::init(&mut cfg); // список установок игры; корневые пути — из активной
    load_credentials(&mut cfg); // логин/токен из player-data.json самой игры, если не заданы вручную
    cfg
}

pub fn load_credentials(cfg: &mut Obj) {
    let has = |cfg: &Obj, k: &str| cfg.get(k).and_then(Value::as_str).map(|s| !s.is_empty()).unwrap_or(false);
    let (has_user, has_token) = (has(cfg, "username"), has(cfg, "token"));
    if has_user && has_token {
        return;
    }
    let data_dir = cfg.get("data_dir").and_then(Value::as_str).unwrap_or("").to_string();
    for d in [PathBuf::from(&data_dir), default_data_dir()] {
        if d.as_os_str().is_empty() {
            continue;
        }
        let pd = read_obj(d.join("player-data.json"));
        let (u, t) = (
            pd.get("service-username").and_then(Value::as_str).unwrap_or(""),
            pd.get("service-token").and_then(Value::as_str).unwrap_or(""),
        );
        if !u.is_empty() && !t.is_empty() {
            if !has_user {
                cfg.insert("username".into(), json!(u));
            }
            if !has_token {
                cfg.insert("token".into(), json!(t));
            }
            cfg.insert("credentials_from_game".into(), json!(true));
            return;
        }
    }
}

pub fn save_config() {
    let c = cfg().clone();
    let mut data = c.clone();
    data.remove("credentials_from_game");
    if truthy(c.get("credentials_from_game")) {
        data.remove("token"); // токен из игры не дублируем в config.json
        data.remove("username");
    }
    let _ = write_json(config_path(), &Value::Object(data));
}

pub fn public_config() -> Value {
    let mut c = cfg().clone();
    let has_token = c.get("token").and_then(Value::as_str).map(|s| !s.is_empty()).unwrap_or(false);
    c.remove("token");
    c.insert("has_token".into(), json!(has_token));
    c.insert("game_found".into(), json!(detect::game_dir_ok(&game_dir())));
    c.insert("detect_log".into(), json!(*detect::DETECT_LOG.lock().unwrap_or_else(|e| e.into_inner())));
    c.insert("lang_effective".into(), json!(effective_lang()));
    c.insert("app_version".into(), json!(APP_VERSION));
    Value::Object(c)
}

/// Язык системы → один из наших; если такого нет — английский.
pub fn system_lang() -> String {
    let loc = sys_locale::get_locale().unwrap_or_default().to_lowercase();
    let prim = loc.split(['-', '_']).next().unwrap_or("");
    match prim {
        "ru" | "en" | "uk" | "de" | "pl" | "es" => prim.to_string(),
        _ => "en".into(),
    }
}

pub fn effective_lang() -> String {
    let lang = cfg_str("lang");
    if FACTORIO_LOCALE.iter().any(|(k, _)| *k == lang) {
        lang
    } else {
        system_lang()
    }
}

static MOD_LANG: RwLock<String> = RwLock::new(String::new());

/// Код локали Factorio для названий и описаний модов.
pub fn mod_lang() -> String {
    let l = MOD_LANG.read().unwrap_or_else(|e| e.into_inner()).clone();
    if l.is_empty() {
        "ru".into()
    } else {
        l
    }
}

pub fn set_mod_language(lang: &str) {
    let code = FACTORIO_LOCALE.iter().find(|(k, _)| *k == lang).map(|(_, v)| *v).unwrap_or("ru");
    *MOD_LANG.write().unwrap_or_else(|e| e.into_inner()) = code.to_string();
    crate::mods::clear_info_cache();
}
