// SPDX-License-Identifier: GPL-3.0-or-later
//! Factorio Mod Manager — менеджер модов Factorio вне игры.
//! Внутри: локальный HTTP-сервер (моды, mod-list.json, портал, очередь загрузок, модпаки) и окно Tauri
//! на системном WebView (WebView2 в Windows, WebKitGTK в Linux). Интерфейс — index.html, вшит в программу.
//!
//! Ключи: --server (только сервер, адрес в консоли), --browser (открыть в браузере вместо окна), --port N.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod detect;
mod dialogs;
mod installs;
mod jobs;
mod mods;
mod packs;
mod portal;
mod server;
mod util;

use config::{APP_NAME, APP_VERSION};

fn arg_value(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn has_arg(name: &str) -> bool {
    std::env::args().any(|a| a == name)
}

/// Оконная программа без консоли: журнал — в fmm.log в папке программы, чтобы пользователь мог его прислать.
fn redirect_log() {
    #[cfg(windows)]
    unsafe {
        use std::os::windows::io::AsRawHandle;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetStdHandle(n: u32) -> *mut std::ffi::c_void;
            fn SetStdHandle(n: u32, h: *mut std::ffi::c_void) -> i32;
        }
        const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
        const STD_ERROR_HANDLE: u32 = -12i32 as u32;
        let h = GetStdHandle(STD_OUTPUT_HANDLE);
        if !h.is_null() && h as isize != -1 {
            return; // есть консоль — пишем в неё
        }
        let path = config::app_dir().join("fmm.log");
        if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let raw = f.as_raw_handle();
            std::mem::forget(f); // дескриптор нужен до конца работы программы
            SetStdHandle(STD_OUTPUT_HANDLE, raw as _);
            SetStdHandle(STD_ERROR_HANDLE, raw as _);
        }
    }
}

fn open_in_browser(url: &str) {
    if let Err(e) = open::that_detached(url) {
        eprintln!("Не удалось открыть браузер: {e}. Откройте вручную: {url}");
    }
}

fn main() {
    redirect_log();
    println!("--- {APP_NAME} {APP_VERSION}, {}", std::env::args().collect::<Vec<_>>().join(" "));
    config::set_mod_language(&config::effective_lang());
    mods::load_scan_cache();
    jobs::start_workers();
    // постоянный порт: от него зависит localStorage окна (положение окна «Моды» и т. п.)
    let port = arg_value("--port").and_then(|p| p.parse().ok()).unwrap_or_else(|| server::free_port(27420));
    let url = match server::start(port) {
        Ok(u) => u,
        Err(e) => {
            eprintln!("Не удалось запустить сервер: {e}");
            std::process::exit(1);
        }
    };
    println!("{APP_NAME}: {url}");

    if has_arg("--server") || has_arg("--browser") {
        if has_arg("--browser") {
            open_in_browser(&url);
        }
        loop {
            std::thread::park();
        }
    }

    if let Err(e) = run_window(&url) {
        // окна нет (например, не установлен WebView2) — открываем в браузере, сервер уже работает
        eprintln!("Окно не открылось: {e}. Открываю в браузере.");
        open_in_browser(&format!("{url}?nowebview=1"));
        loop {
            std::thread::park();
        }
    }
}

fn run_window(url: &str) -> Result<(), String> {
    let start: tauri::Url = url.parse().map_err(|e| format!("{e}"))?;
    let local = start.clone();
    tauri::Builder::default()
        .setup(move |app| {
            let handle = app.handle().clone();
            let _ = server::ON_SHUTDOWN.set(Box::new(move || handle.exit(0)));
            // системные диалоги на macOS — только из главного потока окна
            let main_handle = app.handle().clone();
            let _ = dialogs::MAIN_THREAD.set(Box::new(move |job| {
                let _ = main_handle.run_on_main_thread(job);
            }));
            let local = local.clone();
            let win = tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::External(start.clone()))
                .title(APP_NAME)
                .decorations(false) // без системной рамки — свои кнопки окна в интерфейсе
                .min_inner_size(900.0, 600.0)
                .inner_size(1280.0, 800.0)
                .visible(false)
                .background_color(tauri::window::Color(0x1a, 0x19, 0x19, 0xff))
                .on_navigation(move |u| {
                    // внутри окна — только наш сервер; остальные ссылки открываются в браузере
                    let ours = u.scheme() == local.scheme() && u.host_str() == local.host_str() && u.port() == local.port();
                    if !ours && (u.scheme() == "http" || u.scheme() == "https") {
                        let _ = open::that_detached(u.as_str());
                    }
                    ours
                })
                .build()?;
            // обычный (не развёрнутый) размер — по рабочей области монитора, чтобы окно не уходило за экран
            if let Ok(Some(m)) = win.current_monitor() {
                let area = m.work_area().size.to_logical::<f64>(m.scale_factor());
                let (w, h) = (1280f64.min(area.width - 80.0).max(900.0), 800f64.min(area.height - 60.0).max(600.0));
                let _ = win.set_size(tauri::LogicalSize::new(w, h));
                let _ = win.center();
            }
            let _ = win.maximize();
            let _ = win.show();
            Ok(())
        })
        .run(tauri::generate_context!())
        .map_err(|e| e.to_string())
}
