//! Системные диалоги (выбор папки, файла, «Сохранить как…»).
//!
//! На macOS окна AppKit можно открывать только из главного потока, а диалоги вызывает поток
//! HTTP-сервера. Поэтому там диалог выполняется в главном потоке Tauri, а сервер ждёт результат.
//! В Windows и Linux rfd открывает диалог из любого потока — вызываем напрямую.
use std::path::PathBuf;
use std::sync::OnceLock;

pub type Job = Box<dyn FnOnce() + Send>;

/// Выполнить задачу в главном потоке окна (задаёт main.rs, когда окно Tauri создано).
pub static MAIN_THREAD: OnceLock<Box<dyn Fn(Job) + Send + Sync>> = OnceLock::new();

fn on_ui_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    if cfg!(target_os = "macos") {
        if let Some(run) = MAIN_THREAD.get() {
            let (tx, rx) = std::sync::mpsc::channel();
            run(Box::new(move || {
                let _ = tx.send(f());
            }));
            return rx.recv().ok();
        }
    }
    Some(f())
}

pub fn pick_folder(initial: &str, title: &str) -> Option<PathBuf> {
    let (initial, title) = (initial.to_string(), title.to_string());
    on_ui_thread(move || {
        let mut d = rfd::FileDialog::new().set_title(if title.is_empty() { "Выберите папку" } else { &title });
        if !initial.is_empty() && std::path::Path::new(&initial).is_dir() {
            d = d.set_directory(&initial);
        }
        d.pick_folder()
    })
    .flatten()
}

pub fn pick_zip(title: &str) -> Option<PathBuf> {
    let title = title.to_string();
    on_ui_thread(move || rfd::FileDialog::new().set_title(&title).add_filter("Модпак Factorio", &["zip"]).pick_file()).flatten()
}

pub fn save_zip(title: &str, file_name: &str) -> Option<PathBuf> {
    let (title, file_name) = (title.to_string(), file_name.to_string());
    on_ui_thread(move || {
        rfd::FileDialog::new().set_title(&title).set_file_name(&file_name).add_filter("Модпак Factorio", &["zip"]).save_file()
    })
    .flatten()
}
