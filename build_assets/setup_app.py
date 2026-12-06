# SPDX-License-Identifier: GPL-3.0-or-later
"""Установщик Factorio Mod Manager.
Внутри лежит app.zip (собранная программа). Ставит в папку пользователя (права администратора не нужны),
создаёт ярлыки, регистрирует удаление в «Параметры → Приложения». Настройки пользователя не трогает."""
import ctypes
import os
import shutil
import subprocess
import sys
import threading
import tkinter as tk
import winreg
import zipfile
from tkinter import filedialog, messagebox, ttk

APP_NAME = "Factorio Mod Manager"
APP_VERSION = "1.0.0"
EXE = "FactorioModManager.exe"
KEY = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\FactorioModManager"
RES = getattr(sys, "_MEIPASS", os.path.dirname(os.path.abspath(__file__)))
PAYLOAD = os.path.join(RES, "app.zip")
NOWIN = getattr(subprocess, "CREATE_NO_WINDOW", 0)

try:
    RU = (ctypes.windll.kernel32.GetUserDefaultUILanguage() & 0x3FF) in (0x19, 0x22)
except Exception:
    RU = False
TXT = {
    "title": ("Установка Factorio Mod Manager", "Factorio Mod Manager Setup"),
    "head": ("Factorio Mod Manager", "Factorio Mod Manager"),
    "sub": (f"Версия {APP_VERSION} · менеджер модов Factorio", f"Version {APP_VERSION} · Factorio mod manager"),
    "folder": ("Папка установки", "Install folder"),
    "browse": ("Обзор…", "Browse…"),
    "desktop": ("Ярлык на рабочем столе", "Desktop shortcut"),
    "launch": ("Запустить после установки", "Launch after install"),
    "install": ("Установить", "Install"),
    "cancel": ("Отмена", "Cancel"),
    "close": ("Готово", "Finish"),
    "working": ("Установка…", "Installing…"),
    "done": ("Установка завершена.", "Installation complete."),
    "running": ("Factorio Mod Manager сейчас запущен. Закрыть его и продолжить?", "Factorio Mod Manager is running. Close it and continue?"),
    "fail": ("Не удалось установить:", "Installation failed:"),
    "note": ("Настройки, токен и модпаки хранятся в %APPDATA%\\FactorioModManager и при обновлении сохраняются.",
             "Settings, token and modpacks live in %APPDATA%\\FactorioModManager and are kept on update."),
}
T = lambda k: TXT[k][0 if RU else 1]

BG, PANEL, DEEP, GOLD, TEXT, BTN, ORANGE, GREEN = "#313031", "#403f40", "#242324", "#ffe6c0", "#e8e8e8", "#8e8e8e", "#e39827", "#5eb663"


def shell_folder(name, default):
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders") as k:
            return os.path.expandvars(winreg.QueryValueEx(k, name)[0])
    except OSError:
        return default


def make_shortcut(lnk, target, workdir, icon):
    ps = ("$s=(New-Object -ComObject WScript.Shell).CreateShortcut($env:FMM_LNK);"
          "$s.TargetPath=$env:FMM_TGT;$s.WorkingDirectory=$env:FMM_WD;$s.IconLocation=$env:FMM_ICO+',0';"
          "$s.Description='Factorio Mod Manager';$s.Save()")
    env = dict(os.environ, FMM_LNK=lnk, FMM_TGT=target, FMM_WD=workdir, FMM_ICO=icon)
    subprocess.run(["powershell", "-NoProfile", "-NonInteractive", "-Command", ps], env=env,
                   capture_output=True, creationflags=NOWIN, timeout=60)


def is_running():
    out = subprocess.run(["tasklist", "/FI", f"IMAGENAME eq {EXE}", "/NH"], capture_output=True, text=True,
                         creationflags=NOWIN).stdout
    return EXE.lower() in out.lower()


def install(target, desktop, progress):
    os.makedirs(target, exist_ok=True)
    # чистое обновление: убрать старые файлы программы (данные пользователя лежат в %APPDATA% — их не трогаем)
    for old in ("_internal", EXE):
        p = os.path.join(target, old)
        if os.path.isdir(p):
            shutil.rmtree(p)
        elif os.path.isfile(p):
            os.remove(p)
    with zipfile.ZipFile(PAYLOAD) as z:
        items = z.infolist()
        total = sum(i.file_size for i in items) or 1
        done = 0
        for i in items:
            z.extract(i, target)
            done += i.file_size
            progress(done / total)
    exe = os.path.join(target, EXE)
    if not os.path.isfile(exe) or not os.path.isdir(os.path.join(target, "_internal")):
        raise RuntimeError(("Файлы программы не появились в папке: " if RU else "Program files are missing in: ") + target)
    make_shortcut(os.path.join(shell_folder("Programs", ""), APP_NAME + ".lnk"), exe, target, exe)
    lnk_desk = os.path.join(shell_folder("Desktop", os.path.join(os.path.expanduser("~"), "Desktop")), APP_NAME + ".lnk")
    if desktop:
        make_shortcut(lnk_desk, exe, target, exe)
    elif os.path.exists(lnk_desk):
        os.remove(lnk_desk)
    size_kb = sum(os.path.getsize(os.path.join(dp, f)) for dp, _, fs in os.walk(target) for f in fs) // 1024
    with winreg.CreateKey(winreg.HKEY_CURRENT_USER, KEY) as k:
        for name, val in (("DisplayName", APP_NAME), ("DisplayVersion", APP_VERSION), ("Publisher", APP_NAME),
                          ("DisplayIcon", exe), ("InstallLocation", target),
                          ("UninstallString", f'"{exe}" --uninstall')):
            winreg.SetValueEx(k, name, 0, winreg.REG_SZ, val)
        winreg.SetValueEx(k, "EstimatedSize", 0, winreg.REG_DWORD, size_kb)
        winreg.SetValueEx(k, "NoModify", 0, winreg.REG_DWORD, 1)
        winreg.SetValueEx(k, "NoRepair", 0, winreg.REG_DWORD, 1)
    return exe


def game_font():
    """Шрифт игры (Lilittium) берём из установленной Factorio, если она есть — как и сама программа."""
    roots = []
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, r"Software\Valve\Steam") as k:
            steam = winreg.QueryValueEx(k, "SteamPath")[0]
        roots.append(steam)
        vdf = os.path.join(steam, "steamapps", "libraryfolders.vdf")
        if os.path.isfile(vdf):
            import re
            roots += [p.replace("\\\\", "\\") for p in re.findall(r'"path"\s+"([^"]+)"', open(vdf, encoding="utf-8", errors="ignore").read())]
    except OSError:
        pass
    for r in roots:
        d = os.path.join(r, "steamapps", "common", "Factorio", "data", "core", "fonts")
        if os.path.isfile(os.path.join(d, "Lilittium-Bold.ttf")):
            for f in ("Lilittium-Bold.ttf", "Lilittium-SemiBold.ttf", "Lilittium-Regular.ttf"):
                ctypes.windll.gdi32.AddFontResourceExW(os.path.join(d, f), 0x10, 0)  # FR_PRIVATE — только для этого процесса
            return "Lilittium"
    return "Segoe UI"


def main():
    try:
        ctypes.windll.shcore.SetProcessDpiAwareness(1)
    except Exception:
        pass
    FONT = game_font()
    root = tk.Tk()
    root.title(T("title"))
    root.configure(bg="#000")
    root.resizable(False, False)
    ico = os.path.join(RES, "fmm.ico")
    if os.path.isfile(ico):
        root.iconbitmap(ico)
    # окно без системной рамки — своя полоса заголовка в стиле программы/игры
    root.overrideredirect(True)
    root.update_idletasks()
    hwnd = ctypes.windll.user32.GetParent(root.winfo_id())
    ex = ctypes.windll.user32.GetWindowLongW(hwnd, -20)
    ctypes.windll.user32.SetWindowLongW(hwnd, -20, (ex & ~0x80) | 0x40000)  # WS_EX_APPWINDOW: остаётся на панели задач
    root.withdraw()
    root.after(10, root.deiconify)
    outer = tk.Frame(root, bg=BG, highlightbackground="#000", highlightthickness=1)
    outer.pack(fill="both", expand=True)
    head = tk.Frame(outer, bg=BG)
    head.pack(fill="x", padx=10, pady=(6, 0))
    title = tk.Label(head, text=T("title"), bg=BG, fg="#fff", font=(FONT, 13, "bold"))
    title.pack(side="left")
    # «ручка» перетаскивания, как в заголовках окон игры
    grip = tk.Canvas(head, height=20, bg=BG, highlightthickness=0, cursor="fleur")
    grip.pack(side="left", fill="x", expand=True, padx=8)

    def draw_grip(e=None):
        grip.delete("all")
        w = grip.winfo_width()
        for y in range(3, 18, 4):
            grip.create_line(0, y, w, y, fill="#1d1c1d", width=2)
            grip.create_line(0, y + 2, w, y + 2, fill="#4a494a")
    grip.bind("<Configure>", draw_grip)

    def wbtn(text, cmd, hover):
        b = tk.Label(head, text=text, bg=BTN, fg="#000", font=("Segoe UI", 9, "bold"), width=3, relief="raised", bd=2,
                     cursor="hand2")
        b.bind("<Enter>", lambda e: b.config(bg=hover))
        b.bind("<Leave>", lambda e: b.config(bg=BTN))
        b.bind("<Button-1>", lambda e: cmd())
        return b
    wbtn("✕", lambda: root.destroy() if str(cancel["state"]) != "disabled" else None, "#fe5a5a").pack(side="right")
    wbtn("—", lambda: ctypes.windll.user32.ShowWindow(hwnd, 6), ORANGE).pack(side="right", padx=(0, 3))
    drag = {}

    def start(e):
        drag.update(x=e.x_root - root.winfo_x(), y=e.y_root - root.winfo_y())

    def move(e):
        root.geometry(f"+{e.x_root - drag['x']}+{e.y_root - drag['y']}")
    for w in (head, title, grip):
        w.bind("<ButtonPress-1>", start)
        w.bind("<B1-Motion>", move)
    st = ttk.Style(root)
    st.theme_use("clam")
    st.configure("F.Horizontal.TProgressbar", troughcolor="#1b1a1b", background="#33cc33", bordercolor="#000",
                 lightcolor="#7cf07c", darkcolor="#1f8a1f")

    def button(parent, text, cmd, color=BTN):
        b = tk.Button(parent, text=text, command=cmd, bg=color, fg="#000", activebackground=ORANGE, relief="raised",
                      bd=2, font=(FONT, 11, "bold"), padx=14, pady=3, cursor="hand2")
        b.bind("<Enter>", lambda e: b.config(bg=ORANGE if b["state"] != "disabled" else color))
        b.bind("<Leave>", lambda e: b.config(bg=color))
        return b

    frame = tk.Frame(outer, bg=BG, padx=12, pady=8)
    frame.pack(fill="both")
    tk.Label(frame, text=T("head"), bg=BG, fg=GOLD, font=(FONT, 16, "bold")).pack(anchor="w")
    tk.Label(frame, text=T("sub"), bg=BG, fg="#a0a0a0", font=(FONT, 10)).pack(anchor="w", pady=(0, 10))
    box = tk.Frame(frame, bg=DEEP, padx=12, pady=10, highlightbackground="#000", highlightthickness=1)
    box.pack(fill="x")
    tk.Label(box, text=T("folder"), bg=DEEP, fg=GOLD, font=(FONT, 11, "bold")).grid(row=0, column=0, sticky="w")
    default = os.path.join(os.environ.get("LOCALAPPDATA", os.path.expanduser("~")), "Programs", APP_NAME)
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, KEY) as k:  # обновление — туда же, где стоит
            default = winreg.QueryValueEx(k, "InstallLocation")[0] or default
    except OSError:
        pass
    path = tk.StringVar(value=default)
    ent = tk.Entry(box, textvariable=path, width=52, bg="#8e8e8e", fg="#000", relief="sunken", bd=2, font=("Segoe UI", 10))
    ent.grid(row=1, column=0, pady=(4, 8), sticky="we")

    def pick():
        d = filedialog.askdirectory(initialdir=path.get(), title=T("folder"))
        if d:
            path.set(os.path.normpath(os.path.join(d, APP_NAME)) if os.path.basename(d) != APP_NAME else os.path.normpath(d))
    button(box, T("browse"), pick).grid(row=1, column=1, padx=(8, 0), pady=(4, 8))
    desk, launch = tk.BooleanVar(value=True), tk.BooleanVar(value=True)
    for i, (var, key) in enumerate(((desk, "desktop"), (launch, "launch"))):
        tk.Checkbutton(box, text=T(key), variable=var, bg=DEEP, fg=TEXT, selectcolor="#3a3a3a", activebackground=DEEP,
                       activeforeground=GOLD, font=(FONT, 11)).grid(row=2 + i, column=0, sticky="w")
    tk.Label(frame, text=T("note"), bg=BG, fg="#a0a0a0", font=(FONT, 9), wraplength=660, justify="left").pack(anchor="w", pady=(8, 4))
    pb = ttk.Progressbar(frame, style="F.Horizontal.TProgressbar", length=470, maximum=1.0)
    pb.pack(fill="x", pady=(4, 8))
    status = tk.Label(frame, text="", bg=BG, fg=TEXT, font=(FONT, 10))
    status.pack(anchor="w")
    bar = tk.Frame(frame, bg=BG)
    bar.pack(fill="x", pady=(8, 0))
    cancel = button(bar, T("cancel"), root.destroy)
    cancel.pack(side="left")
    go = button(bar, T("install"), None, GREEN)
    go.pack(side="right")

    def run():
        target = os.path.normpath(path.get().strip())
        if is_running():
            if not messagebox.askyesno(APP_NAME, T("running")):
                return
            subprocess.run(["taskkill", "/F", "/IM", EXE], capture_output=True, creationflags=NOWIN)
        go.config(state="disabled")
        cancel.config(state="disabled")
        status.config(text=T("working"))

        def work():
            try:
                exe = install(target, desk.get(), lambda f: root.after(0, pb.config, {"value": f}))
                root.after(0, finish, exe, None)
            except Exception as e:
                root.after(0, finish, None, e)
        threading.Thread(target=work, daemon=True).start()

    def finish(exe, err):
        if err:
            messagebox.showerror(APP_NAME, f"{T('fail')}\n{err}")
            go.config(state="normal")
            cancel.config(state="normal")
            status.config(text="")
            return
        pb.config(value=1.0)
        status.config(text=T("done"), fg="#8fe08f")
        if launch.get():
            subprocess.Popen([exe], cwd=os.path.dirname(exe), close_fds=True)
        go.config(text=T("close"), state="normal", command=root.destroy)
    go.config(command=run)
    root.update_idletasks()
    w, h = root.winfo_width(), root.winfo_height()
    root.geometry(f"+{(root.winfo_screenwidth() - w) // 2}+{(root.winfo_screenheight() - h) // 3}")
    root.mainloop()


if __name__ == "__main__":
    main()
