//! Поиск игры: запущенная factorio(.exe) → библиотеки Steam (путь Steam из реестра) → ключи Uninstall
//! (factorio.com, GOG) → стандартные папки. Где искали — в DETECT_LOG и в журнал.
use crate::config::{default_data_dir, home};
use crate::util::*;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

#[derive(Serialize, Clone)]
pub struct DetectEntry {
    pub source: String,
    pub path: String,
    pub found: bool,
}

pub static DETECT_LOG: Mutex<Vec<DetectEntry>> = Mutex::new(Vec::new());

static FALLBACK_DIRS: LazyLock<Vec<String>> = LazyLock::new(|| {
    if cfg!(windows) {
        [
            r"C:\Program Files (x86)\Steam\steamapps\common\Factorio",
            r"C:\Program Files\Steam\steamapps\common\Factorio",
            r"D:\SteamLibrary\steamapps\common\Factorio",
            r"E:\SteamLibrary\steamapps\common\Factorio",
            r"D:\Steam\steamapps\common\Factorio",
            r"C:\Program Files\Factorio",
            r"D:\Factorio",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    } else if cfg!(target_os = "macos") {
        // на Mac папка игры — factorio.app/Contents (там data/ и config-path.cfg)
        let h = home().unwrap_or_default();
        vec!["/Applications/factorio.app/Contents".into(), h.join("Applications/factorio.app/Contents").to_string_lossy().into_owned()]
    } else {
        let h = home().unwrap_or_default();
        vec![h.join("factorio").to_string_lossy().into_owned(), "/opt/factorio".into()]
    }
});

fn exe_rel() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from("bin").join("x64").join("factorio.exe")
    } else if cfg!(target_os = "macos") {
        PathBuf::from("MacOS").join("factorio") // относительно factorio.app/Contents
    } else {
        PathBuf::from("bin").join("x64").join("factorio")
    }
}

pub fn game_exe(game_dir: &str) -> PathBuf {
    Path::new(game_dir).join(exe_rel())
}

#[cfg(windows)]
fn reg_value(hive: winreg::HKEY, key: &str, name: &str) -> Option<String> {
    winreg::RegKey::predef(hive).open_subkey(key).ok()?.get_value::<String, _>(name).ok()
}

/// Папки, где может стоять сам Steam: из реестра, затем стандартные.
pub fn steam_roots() -> Vec<String> {
    let mut roots: Vec<String> = Vec::new();
    #[cfg(windows)]
    {
        use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
        for (hive, key, val) in [
            (HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath"),
            (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath"),
            (HKEY_LOCAL_MACHINE, r"SOFTWARE\Valve\Steam", "InstallPath"),
        ] {
            if let Some(v) = reg_value(hive, key, val) {
                roots.push(v.replace('/', "\\"));
            }
        }
        roots.push(r"C:\Program Files (x86)\Steam".into());
        roots.push(r"C:\Program Files\Steam".into());
    }
    #[cfg(target_os = "macos")]
    roots.push(home().unwrap_or_default().join("Library/Application Support/Steam").to_string_lossy().into_owned());
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let h = home().unwrap_or_default();
        for p in [".steam/steam", ".local/share/Steam", ".var/app/com.valvesoftware.Steam/.local/share/Steam"] {
            roots.push(h.join(p).to_string_lossy().into_owned());
        }
    }
    dedup(roots)
}

fn dedup(v: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    v.into_iter().filter(|p| seen.insert(norm_key(p))).collect()
}

/// Папки Factorio во всех библиотеках Steam (по libraryfolders.vdf каждого найденного Steam).
pub fn steam_library_dirs() -> Vec<String> {
    static PATH_RE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r#""path"\s+"([^"]+)""#).unwrap());
    let mut out = Vec::new();
    for steam in steam_roots() {
        let lib = |p: &str| {
            let d = Path::new(p).join("steamapps").join("common").join("Factorio");
            // на Mac в библиотеке Steam лежит factorio.app
            let d = if cfg!(target_os = "macos") { d.join("factorio.app").join("Contents") } else { d };
            d.to_string_lossy().into_owned()
        };
        out.push(lib(&steam));
        let vdf = Path::new(&steam).join("steamapps").join("libraryfolders.vdf");
        if let Ok(b) = std::fs::read(vdf) {
            let text = String::from_utf8_lossy(&b);
            for c in PATH_RE.captures_iter(&text) {
                out.push(lib(&c[1].replace("\\\\", "\\")));
            }
        }
    }
    out
}

/// Установки Factorio не из Steam (factorio.com, GOG): ключи Uninstall, DisplayName с «Factorio».
pub fn uninstall_dirs() -> Vec<String> {
    #[allow(unused_mut)]
    let mut out = Vec::new();
    #[cfg(windows)]
    {
        use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
        use winreg::RegKey;
        let base = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
        for (hive, key) in [
            (HKEY_LOCAL_MACHINE, base),
            (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"),
            (HKEY_CURRENT_USER, base),
        ] {
            let Ok(k) = RegKey::predef(hive).open_subkey(key) else { continue };
            for sub in k.enum_keys().flatten() {
                let Ok(sk) = k.open_subkey(&sub) else { continue };
                let name: String = sk.get_value("DisplayName").unwrap_or_default();
                let low = name.to_lowercase();
                if low.contains("factorio") && !low.contains("mod manager") {
                    if let Ok(loc) = sk.get_value::<String, _>("InstallLocation") {
                        let loc = loc.trim_matches('"').trim_end_matches('\\').to_string();
                        if !loc.is_empty() {
                            out.push(loc);
                        }
                    }
                }
            }
        }
    }
    out
}

/// Пути запущенных factorio(.exe).
pub fn running_exes() -> Vec<PathBuf> {
    #[allow(unused_mut)]
    let mut out = Vec::new();
    #[cfg(windows)]
    unsafe {
        use win::*;
        let mut pids = vec![0u32; 4096];
        let mut got = 0u32;
        if EnumProcesses(pids.as_mut_ptr(), (pids.len() * 4) as u32, &mut got) != 0 {
            for &pid in &pids[..(got as usize / 4)] {
                let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                if h.is_null() {
                    continue;
                }
                let mut buf = [0u16; 1024];
                let mut n = buf.len() as u32;
                if QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n) != 0 {
                    let p = PathBuf::from(String::from_utf16_lossy(&buf[..n as usize]));
                    if p.file_name().map(|f| f.to_string_lossy().eq_ignore_ascii_case("factorio.exe")).unwrap_or(false) {
                        out.push(p);
                    }
                }
                CloseHandle(h);
            }
        }
    }
    #[cfg(target_os = "macos")]
    if let Ok(o) = std::process::Command::new("ps").args(["-axo", "comm="]).output() {
        // на macOS comm — полный путь к исполняемому файлу
        for line in String::from_utf8_lossy(&o.stdout).lines() {
            let p = PathBuf::from(line.trim());
            if p.file_name().map(|f| f == "factorio").unwrap_or(false) {
                out.push(p);
            }
        }
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    if let Ok(rd) = std::fs::read_dir("/proc") {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().chars().all(|c| c.is_ascii_digit()) {
                if let Ok(exe) = std::fs::read_link(e.path().join("exe")) {
                    if exe.file_name().map(|f| f == "factorio").unwrap_or(false) {
                        out.push(exe);
                    }
                }
            }
        }
    }
    out
}

#[cfg(windows)]
#[allow(non_snake_case)]
mod win {
    use std::ffi::c_void;
    pub const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    #[link(name = "kernel32")]
    extern "system" {
        pub fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        pub fn CloseHandle(h: *mut c_void) -> i32;
        pub fn QueryFullProcessImageNameW(h: *mut c_void, flags: u32, buf: *mut u16, size: *mut u32) -> i32;
        #[link_name = "K32EnumProcesses"]
        pub fn EnumProcesses(pids: *mut u32, cb: u32, needed: *mut u32) -> i32;
    }
}

pub fn factorio_running() -> bool {
    !running_exes().is_empty()
}

/// Папка игры по пути запущенной factorio: …/bin/x64/factorio(.exe) → три уровня вверх;
/// на Mac …/factorio.app/Contents/MacOS/factorio → два уровня вверх (factorio.app/Contents).
pub fn running_game_dirs() -> Vec<String> {
    let up = if cfg!(target_os = "macos") { 2 } else { 3 };
    running_exes()
        .into_iter()
        .filter_map(|e| e.ancestors().nth(up).map(|p| p.to_string_lossy().into_owned()))
        .collect()
}

fn candidates() -> Vec<(&'static str, String)> {
    let groups: [(&'static str, fn() -> Vec<String>); 4] = [
        ("process", running_game_dirs),
        ("steam", steam_library_dirs),
        ("registry", uninstall_dirs),
        ("fallback", || FALLBACK_DIRS.clone()),
    ];
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (src, f) in groups {
        for d in f() {
            if seen.insert(norm_key(&d)) {
                out.push((src, d));
            }
        }
    }
    out
}

/// Полная версия игры ("2.0.76") из data/base/info.json.
pub fn base_version(dir: &str) -> Option<String> {
    let info = read_json(Path::new(dir).join("data").join("base").join("info.json"))?;
    let v = info.get("version")?.as_str()?.to_string();
    if v.is_empty() {
        None
    } else {
        Some(v)
    }
}

/// Все найденные установки игры: (откуда, папка, версия) — в том же порядке, что и при поиске одной.
pub fn all_game_dirs() -> Vec<(&'static str, String, String)> {
    candidates().into_iter().filter_map(|(src, d)| base_version(&d).map(|v| (src, d, v))).collect()
}

pub fn game_dir_ok(d: &str) -> bool {
    !d.is_empty() && Path::new(d).join("data").join("base").join("info.json").is_file()
}

/// (версия "2.0", папка игры). С game_dir — проверить только её.
pub fn detect_game_version(game_dir: Option<&str>) -> (Option<String>, Option<String>) {
    let manual = game_dir.filter(|s| !s.is_empty());
    let cands = match manual {
        Some(d) => vec![("manual", d.to_string())],
        None => candidates(),
    };
    let mut log = Vec::new();
    for (src, d) in &cands {
        let v = base_version(d);
        if manual.is_none() {
            log.push(DetectEntry { source: src.to_string(), path: d.clone(), found: v.is_some() });
        }
        if let Some(v) = v {
            println!("[detect] игра найдена ({src}): {d}, версия {v}");
            if manual.is_none() {
                *DETECT_LOG.lock().unwrap_or_else(|e| e.into_inner()) = log;
            }
            let short: Vec<&str> = v.split('.').take(2).collect();
            return (Some(short.join(".")), Some(d.clone()));
        }
    }
    if manual.is_none() {
        println!("[detect] игра не найдена. Проверены папки:");
        for (s, d) in &cands {
            println!("  [{s}] {d}");
        }
        *DETECT_LOG.lock().unwrap_or_else(|e| e.into_inner()) = log;
    }
    (None, None)
}

fn replace_vars(v: &str, game_dir: &str) -> String {
    let gd = Path::new(game_dir);
    v.replace("__PATH__executable__", &game_exe(game_dir).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default())
        .replace("__PATH__system-write-data__", &default_data_dir().to_string_lossy())
        .replace("__PATH__system-read-data__", &gd.join("data").to_string_lossy())
}

/// Папка write-data игры: учитывает config-path.cfg и config.ini (path.write-data).
pub fn detect_data_dir(game_dir: &str) -> Option<PathBuf> {
    if game_dir.is_empty() {
        return None;
    }
    let gd = Path::new(game_dir);
    let mut cfg_dir = gd.join("config");
    let mut use_system = false;
    if let Ok(b) = std::fs::read(gd.join("config-path.cfg")) {
        for line in decode_text(&b).lines() {
            let line = line.trim();
            if let Some(v) = line.strip_prefix("config-path=") {
                let v = replace_vars(v.trim(), game_dir);
                let p = PathBuf::from(&v);
                cfg_dir = if p.is_absolute() { p } else { gd.join(p) };
            } else if let Some(v) = line.strip_prefix("use-system-read-write-data-directories=") {
                use_system = v.trim().eq_ignore_ascii_case("true");
            }
        }
    }
    let mut write_data = None;
    if let Ok(b) = std::fs::read(cfg_dir.join("config.ini")) {
        for line in decode_text(&b).lines() {
            let t = line.trim_start();
            if let Some(rest) = t.strip_prefix("write-data") {
                if let Some(v) = rest.trim_start().strip_prefix('=') {
                    write_data = Some(v.trim().to_string());
                    break;
                }
            }
        }
    }
    if let Some(w) = write_data.filter(|w| !w.is_empty()) {
        let p = PathBuf::from(replace_vars(&w, game_dir));
        return Some(if p.is_absolute() { p } else { gd.join(p) });
    }
    if gd.join("mods").is_dir() && !use_system {
        return Some(gd.to_path_buf());
    }
    Some(default_data_dir())
}

/// (версия, папка игры, папка данных, папка модов).
pub fn detect_paths() -> (Option<String>, Option<String>, String, String) {
    let (v, gd) = detect_game_version(None);
    let data = gd.as_deref().and_then(detect_data_dir).unwrap_or_else(default_data_dir);
    let mods = data.join("mods");
    (v, gd, data.to_string_lossy().into_owned(), mods.to_string_lossy().into_owned())
}
