# SPDX-License-Identifier: GPL-3.0-or-later
"""Factorio Mod Manager — менеджер модов Factorio вне игры.

Запуск: python app.py
Сервер — только стандартная библиотека Python 3.9+. Окно — PyQt6 + PyQt6-WebEngine;
без них интерфейс откроется в Edge/Chrome (режим приложения) или в браузере по умолчанию.
"""
import hashlib
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import threading
import time
import traceback
import urllib.error
import urllib.parse
import urllib.request
import uuid
import webbrowser
import zipfile
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

APP_NAME = "Factorio Mod Manager"
APP_VERSION = "1.0.1"
FROZEN = getattr(sys, "frozen", False)  # запущено как собранный .exe
# RES_DIR — файлы интерфейса (внутри сборки), APP_DIR — настройки/кэш/модпаки
RES_DIR = getattr(sys, "_MEIPASS", os.path.dirname(os.path.abspath(__file__)))
EXE_DIR = os.path.dirname(os.path.abspath(sys.executable if FROZEN else __file__))
if FROZEN and not (os.path.exists(os.path.join(EXE_DIR, "portable.txt")) or os.path.exists(os.path.join(EXE_DIR, "config.json"))):
    # установленная программа: данные пользователя — в %APPDATA%, а не в папке программы
    APP_DIR = os.path.join(os.environ.get("APPDATA") or os.path.expanduser("~"), "FactorioModManager")
    os.makedirs(APP_DIR, exist_ok=True)
else:
    APP_DIR = EXE_DIR  # портативный режим (рядом лежит config.json или portable.txt) и запуск из исходников
if sys.stdout is None or sys.stderr is None:  # оконное приложение без консоли — пишем журнал в файл
    try:
        _log = open(os.path.join(APP_DIR, "fmm.log"), "a", encoding="utf-8", buffering=1)
    except OSError:
        _log = open(os.devnull, "w")
    sys.stdout = sys.stdout or _log
    sys.stderr = sys.stderr or _log
CONFIG_PATH = os.path.join(APP_DIR, "config.json")
CACHE_DIR = os.path.join(APP_DIR, "cache")
PORTAL = "https://mods.factorio.com"
USER_AGENT = "FactorioModManager/1.0 (+standalone)"
BUILTIN_MODS = {"base", "core", "space-age", "quality", "elevated-rails", "recycler"}
PORTAL_LIST_TTL = 6 * 3600

APPDATA = os.environ.get("APPDATA", os.path.expanduser("~"))
DEFAULT_DATA_DIR = os.path.join(APPDATA, "Factorio")
GAME_DIR_CANDIDATES = [
    r"C:\Program Files (x86)\Steam\steamapps\common\Factorio",
    r"C:\Program Files\Steam\steamapps\common\Factorio",
    r"D:\SteamLibrary\steamapps\common\Factorio",
    r"E:\SteamLibrary\steamapps\common\Factorio",
    r"D:\Steam\steamapps\common\Factorio",
    r"C:\Program Files\Factorio",
    r"D:\Factorio",
    os.path.expanduser("~/.factorio"),
]

lock = threading.RLock()


# ---------------------------------------------------------------- utils
def vtuple(v):
    try:
        return tuple(int(x) for x in str(v).split("."))
    except ValueError:
        return (0,)


def http_get(url, timeout=30):
    req = urllib.request.Request(url, headers={"User-Agent": USER_AGENT})
    return urllib.request.urlopen(req, timeout=timeout)


def http_json(url, timeout=45, attempts=3):
    """GET JSON с повтором: портал иногда отвечает медленно или обрывает соединение."""
    last = None
    for i in range(attempts):
        try:
            with http_get(url, timeout) as r:
                return json.loads(r.read().decode("utf-8"))
        except urllib.error.HTTPError as e:
            if e.code < 500 and e.code != 429:
                raise  # 404 и т. п. — повтор не поможет
            last = e
        except (TimeoutError, socket.timeout, urllib.error.URLError, ConnectionError, OSError) as e:
            last = e
        time.sleep(1.5 * (i + 1))
    if isinstance(last, (TimeoutError, socket.timeout)):
        raise RuntimeError("Портал mods.factorio.com не отвечает (таймаут). Попробуйте позже.")
    raise last


def decode_text(b):
    """Текст из файла мода: UTF-8, а у старых/китайских модов бывает GBK или cp1251 — читаем и их."""
    for enc in ("utf-8-sig", "gbk", "cp1251"):
        try:
            return b.decode(enc)
        except UnicodeDecodeError:
            pass
    return b.decode("utf-8", errors="replace")


def read_json(path, default=None):
    try:
        with open(path, "rb") as f:
            return json.loads(decode_text(f.read()))
    except Exception:
        return default


def write_json(path, data):
    tmp = path + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(data, f, indent=2, ensure_ascii=False)
    os.replace(tmp, path)


DEP_RE = re.compile(r"^\s*(\(\?\)|\?|!|~|\+)?\s*(.+?)\s*(?:(<=|>=|<|>|=)\s*([\d.]+))?\s*$")


def parse_dep(s):
    m = DEP_RE.match(s or "")
    if not m:
        return None
    prefix, name, op, ver = m.groups()
    kind = {"!": "incompatible", "?": "optional", "(?)": "hidden", "~": "nolink"}.get(prefix, "required")
    return {"raw": s, "kind": kind, "name": name.strip(), "op": op, "version": ver}


def version_ok(ver, op, req):
    if not op:
        return True
    a, b = vtuple(ver), vtuple(req)
    return {"<": a < b, "<=": a <= b, ">": a > b, ">=": a >= b, "=": a == b}[op]


# ---------------------------------------------------------------- config
def _reg_value(hive, key, name):
    """Значение из реестра Windows или None."""
    try:
        import winreg
        with winreg.OpenKey(hive, key) as k:
            return winreg.QueryValueEx(k, name)[0]
    except (OSError, ImportError):
        return None


def steam_roots():
    """Папки, где может стоять сам Steam: из реестра, затем стандартные."""
    roots = []
    if os.name == "nt":
        import winreg
        for hive, key, val in (
            (winreg.HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath"),
            (winreg.HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath"),
            (winreg.HKEY_LOCAL_MACHINE, r"SOFTWARE\Valve\Steam", "InstallPath"),
        ):
            v = _reg_value(hive, key, val)
            if v:
                roots.append(os.path.normpath(v))
        roots += [r"C:\Program Files (x86)\Steam", r"C:\Program Files\Steam"]
    else:
        roots += [os.path.expanduser(p) for p in (
            "~/.steam/steam", "~/.local/share/Steam",
            "~/.var/app/com.valvesoftware.Steam/.local/share/Steam",  # Flatpak
        )]
    seen, out = set(), []
    for r in roots:  # без повторов (Windows не различает регистр), порядок сохраняется
        k = os.path.normcase(r)
        if k not in seen:
            seen.add(k)
            out.append(r)
    return out


def steam_library_dirs():
    """Папки Factorio во всех библиотеках Steam (по libraryfolders.vdf каждого найденного Steam)."""
    out = []
    for steam in steam_roots():
        out.append(os.path.join(steam, "steamapps", "common", "Factorio"))  # основная библиотека
        vdf = os.path.join(steam, "steamapps", "libraryfolders.vdf")
        try:
            with open(vdf, encoding="utf-8", errors="ignore") as f:
                for p in re.findall(r'"path"\s+"([^"]+)"', f.read()):
                    out.append(os.path.join(os.path.normpath(p.replace("\\\\", "\\")), "steamapps", "common", "Factorio"))
        except OSError:
            pass
    return out


def uninstall_dirs():
    """Установки Factorio не из Steam (factorio.com, GOG): ключи Uninstall в реестре, DisplayName с «Factorio»."""
    if os.name != "nt":
        return []
    import winreg
    out = []
    base = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall"
    for hive, key in ((winreg.HKEY_LOCAL_MACHINE, base),
                      (winreg.HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"),
                      (winreg.HKEY_CURRENT_USER, base)):
        try:
            with winreg.OpenKey(hive, key) as k:
                i = 0
                while True:
                    try:
                        sub = winreg.EnumKey(k, i)
                    except OSError:
                        break
                    i += 1
                    name = _reg_value(hive, key + "\\" + sub, "DisplayName") or ""
                    if "factorio" in name.lower() and "mod manager" not in name.lower():
                        loc = _reg_value(hive, key + "\\" + sub, "InstallLocation")
                        if loc:
                            out.append(os.path.normpath(loc.strip('"')))
        except OSError:
            pass
    return out


def running_game_dirs():
    """Папка игры по пути запущенного factorio.exe (…\\bin\\x64\\factorio.exe → три уровня вверх)."""
    exes = []
    if os.name == "nt":
        try:
            import ctypes
            from ctypes import wintypes
            psapi, k32 = ctypes.WinDLL("psapi"), ctypes.WinDLL("kernel32")
            arr = (wintypes.DWORD * 4096)()
            got = wintypes.DWORD()
            if psapi.EnumProcesses(arr, ctypes.sizeof(arr), ctypes.byref(got)):
                for pid in arr[:got.value // ctypes.sizeof(wintypes.DWORD)]:
                    h = k32.OpenProcess(0x1000, False, pid)  # PROCESS_QUERY_LIMITED_INFORMATION
                    if not h:
                        continue
                    try:
                        buf = ctypes.create_unicode_buffer(1024)
                        n = wintypes.DWORD(len(buf))
                        if k32.QueryFullProcessImageNameW(h, 0, buf, ctypes.byref(n)) and \
                                os.path.basename(buf.value).lower() == "factorio.exe":
                            exes.append(buf.value)
                    finally:
                        k32.CloseHandle(h)
        except Exception:
            pass
    elif os.path.isdir("/proc"):
        for pid in os.listdir("/proc"):
            if pid.isdigit():
                try:
                    exe = os.readlink(f"/proc/{pid}/exe")
                    if os.path.basename(exe) == "factorio":
                        exes.append(exe)
                except OSError:
                    pass
    return [os.path.dirname(os.path.dirname(os.path.dirname(e))) for e in exes]


DETECT_LOG = []  # где искали игру при последнем поиске — для журнала и окна «Игра не найдена»


def game_dir_candidates():
    """Все места, где может быть игра, по порядку надёжности; GAME_DIR_CANDIDATES — последний запасной вариант."""
    groups = [("process", running_game_dirs), ("steam", steam_library_dirs),
              ("registry", uninstall_dirs), ("fallback", lambda: GAME_DIR_CANDIDATES)]
    seen, out = set(), []
    for src, fn in groups:
        try:
            dirs = fn()
        except Exception as e:
            print(f"[detect] {src}: ошибка {e}")
            dirs = []
        for d in dirs:
            k = os.path.normcase(os.path.normpath(d))
            if k not in seen:
                seen.add(k)
                out.append((src, d))
    return out


def detect_game_version(game_dir=None):
    if game_dir:
        cands = [("manual", game_dir)]
    else:
        cands = game_dir_candidates()
        DETECT_LOG.clear()
    for src, d in cands:
        info = read_json(os.path.join(d, "data", "base", "info.json"))
        ok = bool(info and info.get("version"))
        if not game_dir:
            DETECT_LOG.append({"source": src, "path": d, "found": ok})
        if ok:
            print(f"[detect] игра найдена ({src}): {d}, версия {info['version']}")
            return ".".join(info["version"].split(".")[:2]), d
    if not game_dir:
        print("[detect] игра не найдена. Проверены папки:\n  " + "\n  ".join(f"[{s}] {d}" for s, d in cands))
    return None, None


def game_dir_ok(d):
    return bool(d) and os.path.isfile(os.path.join(d, "data", "base", "info.json"))


def detect_data_dir(game_dir):
    """Папка write-data игры: учитывает config-path.cfg и config.ini (path.write-data)."""
    if not game_dir:
        return None
    cfg_dir = os.path.join(game_dir, "config")
    use_system = False
    try:
        with open(os.path.join(game_dir, "config-path.cfg"), encoding="utf-8-sig", errors="ignore") as f:
            for line in f:
                line = line.strip()
                if line.startswith("config-path="):
                    v = line.split("=", 1)[1].strip()
                    v = v.replace("__PATH__executable__", os.path.join(game_dir, "bin", "x64"))
                    v = v.replace("__PATH__system-write-data__", DEFAULT_DATA_DIR)
                    cfg_dir = os.path.normpath(v if os.path.isabs(v) else os.path.join(game_dir, v))
                elif line.startswith("use-system-read-write-data-directories="):
                    use_system = line.split("=", 1)[1].strip().lower() == "true"
    except OSError:
        pass
    write_data = None
    try:
        with open(os.path.join(cfg_dir, "config.ini"), encoding="utf-8-sig", errors="ignore") as f:
            for line in f:
                m = re.match(r"\s*write-data\s*=\s*(.+?)\s*$", line)
                if m:
                    write_data = m.group(1)
                    break
    except OSError:
        pass
    if write_data:
        write_data = (write_data.replace("__PATH__system-write-data__", DEFAULT_DATA_DIR)
                      .replace("__PATH__executable__", os.path.join(game_dir, "bin", "x64"))
                      .replace("__PATH__system-read-data__", os.path.join(game_dir, "data")))
        if not os.path.isabs(write_data):
            write_data = os.path.join(game_dir, write_data)
        return os.path.normpath(write_data)
    if os.path.isdir(os.path.join(game_dir, "mods")) and not use_system:
        return game_dir
    return DEFAULT_DATA_DIR


def detect_paths():
    """Возвращает (версия, папка игры, папка данных, папка модов)."""
    v, game_dir = detect_game_version()
    data_dir = detect_data_dir(game_dir) or DEFAULT_DATA_DIR
    return v, game_dir, data_dir, os.path.join(data_dir, "mods")


def load_credentials(cfg):
    if cfg.get("username") and cfg.get("token"):
        return
    for d in [cfg.get("data_dir"), DEFAULT_DATA_DIR]:
        pd = read_json(os.path.join(d, "player-data.json"), {}) if d else {}
        if pd and pd.get("service-username") and pd.get("service-token"):
            cfg["username"] = cfg.get("username") or pd["service-username"]
            cfg["token"] = cfg.get("token") or pd["service-token"]
            cfg["credentials_from_game"] = True
            return


def load_config():
    cfg = read_json(CONFIG_PATH, {}) or {}
    if "mods_dir" not in cfg or "factorio_versions" not in cfg:
        v, game_dir, data_dir, mods_dir = detect_paths()
        cfg.setdefault("mods_dir", mods_dir)
        cfg.setdefault("data_dir", data_dir)
        cfg.setdefault("game_dir", game_dir or "")
        cfg.setdefault("factorio_versions", [v or "2.0"])
    elif not game_dir_ok(cfg.get("game_dir")):
        # конфиг от старой версии, где игра не нашлась (Steam не в Program Files): ищем снова
        v, game_dir = detect_game_version()
        if game_dir:
            cfg["game_dir"] = game_dir
            if not os.path.isdir(cfg["mods_dir"]):  # папку модов меняем, только если старой нет
                data_dir = detect_data_dir(game_dir) or DEFAULT_DATA_DIR
                cfg["data_dir"], cfg["mods_dir"] = data_dir, os.path.join(data_dir, "mods")
            write_json(CONFIG_PATH, {k: x for k, x in cfg.items() if k != "credentials_from_game"})
    cfg.setdefault("data_dir", os.path.dirname(os.path.normpath(cfg["mods_dir"])))
    cfg.setdefault("game_dir", "")
    cfg.setdefault("username", "")
    cfg.setdefault("token", "")
    cfg.setdefault("keep_old_versions", False)
    cfg.setdefault("install_optional_deps", False)
    cfg.setdefault("background", "image")  # off | image | live
    if cfg["background"] not in ("off", "image", "live"):  # симуляция убрана
        cfg["background"] = "image"
    cfg.setdefault("lang", "auto")  # язык интерфейса и названий модов; auto — как в Windows
    cfg.setdefault("sound", True)
    cfg.setdefault("volume", 60)
    # учётные данные из player-data.json самой игры, если не заданы вручную
    load_credentials(cfg)
    return cfg


CFG = load_config()


def save_config():
    data = {k: v for k, v in CFG.items() if k != "credentials_from_game"}
    if CFG.get("credentials_from_game"):
        data.pop("token", None)  # токен из игры не дублируем в config.json
        data.pop("username", None)
    write_json(CONFIG_PATH, data)


def public_config():
    c = {k: v for k, v in CFG.items() if k != "token"}
    c["has_token"] = bool(CFG.get("token"))
    c["game_found"] = game_dir_ok(CFG.get("game_dir"))
    c["detect_log"] = DETECT_LOG
    c["lang_effective"] = effective_lang()
    return c


# ---------------------------------------------------------------- installed mods
LANG = "ru"
# язык интерфейса → код локали Factorio (папка locale/<код> внутри модов)
FACTORIO_LOCALE = {"ru": "ru", "en": "en", "uk": "uk", "de": "de", "pl": "pl", "es": "es-ES"}


def system_lang():
    """Язык интерфейса Windows → один из наших; если такого нет — английский."""
    try:
        import ctypes
        prim = ctypes.windll.kernel32.GetUserDefaultUILanguage() & 0x3FF
        return {0x19: "ru", 0x09: "en", 0x22: "uk", 0x07: "de", 0x15: "pl", 0x0A: "es"}.get(prim, "en")
    except Exception:
        return "en"


def effective_lang():
    lang = CFG.get("lang", "auto")
    return system_lang() if lang not in FACTORIO_LOCALE else lang


def set_mod_language(lang):
    """Названия и описания модов — из их локализации на выбранном языке; кэш сканирования пересобирается."""
    global LANG
    LANG = FACTORIO_LOCALE.get(lang, "ru")
    _info_cache.clear()


def parse_locale(texts):
    """Ищет [mod-name] / [mod-description] в .cfg-файлах локализации."""
    out = {}
    for text in texts:
        section = None
        for line in text.splitlines():
            line = line.strip()
            if line.startswith("[") and line.endswith("]"):
                section = line[1:-1].strip()
            elif section in ("mod-name", "mod-description") and "=" in line and not line.startswith(("#", ";")):
                k, v = line.split("=", 1)
                out.setdefault(section, {})[k.strip()] = v.strip().replace("\\n", "\n")
    return out


def apply_locale(info, texts, fallback=()):
    """Название/описание мода из его локализации: выбранный язык, иначе английский, иначе info.json."""
    loc, en = parse_locale(texts), parse_locale(fallback) if fallback else {}
    n = info.get("name")
    t = loc.get("mod-name", {}).get(n) or en.get("mod-name", {}).get(n)
    d = loc.get("mod-description", {}).get(n) or en.get("mod-description", {}).get(n)
    if t and not (t.startswith("[") and t.endswith("]")):
        info["title"] = t
    if d:
        info["description"] = d


def read_info_from_zip(path):
    info = _read_info_from_zip(path)
    if info:
        try:
            with zipfile.ZipFile(path) as z:
                def grab(code):
                    return [z.read(n).decode("utf-8-sig", errors="replace") for n in z.namelist()
                            if f"/locale/{code}/" in "/" + n and n.endswith(".cfg") and n.count("/") <= 3]
                texts = grab(LANG)
                apply_locale(info, texts, grab("en") if LANG != "en" else ())
        except Exception:
            pass
    return info


def _read_info_from_zip(path):
    with zipfile.ZipFile(path) as z:
        cands = [n for n in z.namelist() if n.endswith("info.json") and n.count("/") == 1]
        if not cands:
            cands = [n for n in z.namelist() if n.endswith("info.json")]
        cands.sort(key=lambda n: n.count("/"))
        if not cands:
            return None
        info = json.loads(decode_text(z.read(cands[0])))
        top = cands[0].rsplit("/", 1)[0] if "/" in cands[0] else ""
        thumb = None
        tname = (top + "/thumbnail.png") if top else "thumbnail.png"
        if tname in z.namelist():
            thumb = tname
        info["_thumb"] = thumb
        return info


def mod_list_path():
    return os.path.join(CFG["mods_dir"], "mod-list.json")


def read_mod_list():
    data = read_json(mod_list_path(), {"mods": []}) or {"mods": []}
    return {m["name"]: bool(m.get("enabled", True)) for m in data.get("mods", []) if "name" in m}


def write_mod_list(states):
    path = mod_list_path()
    bak = path + ".fmm-backup"
    if os.path.isfile(path) and not os.path.isfile(bak):
        shutil.copy2(path, bak)  # однократная резервная копия исходного mod-list.json
    mods = [{"name": "base", "enabled": True}]
    for n in sorted(states, key=lambda s: s.lower()):
        if n != "base":
            mods.append({"name": n, "enabled": bool(states[n])})
    write_json(mod_list_path(), {"mods": mods})


_info_cache = {}
_info_dirty = [False]
SCAN_CACHE = os.path.join(CACHE_DIR, "scan.json")


def _load_scan_cache():
    data = read_json(SCAN_CACHE, {}) or {}
    if data.get("lang") != LANG + "/4":
        return
    for full, (m, sz, info, kind) in data.get("items", {}).items():
        _info_cache[full] = ((full, m, sz), info, kind)


def _save_scan_cache():
    if not _info_dirty[0]:
        return
    _info_dirty[0] = False
    items = {k: [v[0][1], v[0][2], v[1], v[2]] for k, v in _info_cache.items() if v[1] is not None}
    try:
        os.makedirs(CACHE_DIR, exist_ok=True)
        write_json(SCAN_CACHE, {"lang": LANG + "/4", "items": items})
    except OSError:
        pass


def read_locale_dir(folder, code=None):
    d = os.path.join(folder, "locale", code or LANG)
    texts = []
    try:
        for f in os.listdir(d):
            if f.endswith(".cfg"):
                with open(os.path.join(d, f), encoding="utf-8-sig", errors="replace") as fh:
                    texts.append(fh.read())
    except OSError:
        pass
    return texts


def read_entry(full, entry):
    """info.json мода с кэшем по (mtime, size)."""
    try:
        st = os.stat(full)
    except OSError:
        return None, None
    key = (full, st.st_mtime_ns, st.st_size)
    c = _info_cache.get(full)
    if c and c[0] == key:
        return c[1], c[2]
    info, kind = None, None
    try:
        if entry.lower().endswith(".zip") and os.path.isfile(full):
            info = read_info_from_zip(full)
            kind = "zip"
        elif os.path.isdir(full):
            ij = os.path.join(full, "info.json")
            if not os.path.isfile(ij):
                return None, None
            info = read_json(ij)
            if info:
                info["_thumb"] = "thumbnail.png" if os.path.isfile(os.path.join(full, "thumbnail.png")) else None
                apply_locale(info, read_locale_dir(full), read_locale_dir(full, "en") if LANG != "en" else ())
            kind = "folder"
            key = (full, os.stat(ij).st_mtime_ns, st.st_size)
    except Exception as e:
        info = {"name": entry, "version": "?", "title": entry, "_error": str(e)}
        kind = "broken"
    _info_cache[full] = (key, info, kind)
    _info_dirty[0] = True
    return info, kind


def builtin_names():
    """Встроенные моды игры: base первым, затем остальные папки data/* с info.json (кроме core)."""
    gd = CFG.get("game_dir") or ""
    names = []
    try:
        for n in sorted(os.listdir(os.path.join(gd, "data"))):
            if n not in ("base", "core") and os.path.isfile(os.path.join(gd, "data", n, "info.json")):
                names.append(n)
    except OSError:
        pass
    return ["base"] + names


def scan_mods():
    d = CFG["mods_dir"]
    found = {}
    if not os.path.isdir(d):
        return []
    for entry in os.listdir(d):
        if entry.endswith(".part") or entry == "mod-list.json" or entry == "mod-settings.dat":
            continue
        full = os.path.join(d, entry)
        info, kind = read_entry(full, entry)
        if not info or "name" not in info:
            continue
        rec = {
            "name": info["name"],
            "version": info.get("version", "?"),
            "title": info.get("title") or info["name"],
            "author": info.get("author", ""),
            "description": info.get("description", ""),
            "homepage": info.get("homepage", ""),
            "contact": info.get("contact", ""),
            "factorio_version": info.get("factorio_version", "0.12"),
            "dependencies": info.get("dependencies", ["base"]),
            "file": entry,
            "kind": kind,
            "size": os.path.getsize(full) if kind == "zip" else 0,
            "has_thumb": bool(info.get("_thumb")),
            "error": info.get("_error"),
        }
        prev = found.get(rec["name"])
        if prev is None or vtuple(rec["version"]) > vtuple(prev["version"]):
            if prev:
                rec.setdefault("other_files", []).append(prev["file"])
            found[rec["name"]] = rec
        else:
            prev.setdefault("other_files", []).append(rec["file"])
    gd = CFG.get("game_dir") or ""
    builtin_order = builtin_names()
    for i, bn in enumerate(builtin_order):
        bdir = os.path.join(gd, "data", bn)
        info = read_json(os.path.join(bdir, "info.json")) if gd else None
        if not info:
            continue
        apply_locale(info, read_locale_dir(os.path.join(gd, "data", "core")) + read_locale_dir(bdir),
                     read_locale_dir(os.path.join(gd, "data", "core"), "en") + read_locale_dir(bdir, "en") if LANG != "en" else ())
        found[bn] = {
            "name": bn, "version": info.get("version", "?"), "title": info.get("title") or bn,
            "author": info.get("author", ""), "description": info.get("description", ""),
            "homepage": info.get("homepage", ""), "contact": info.get("contact", ""),
            "factorio_version": info.get("factorio_version") or ".".join(info.get("version", "0.0").split(".")[:2]),
            "dependencies": info.get("dependencies", []), "file": bdir, "kind": "builtin", "size": 0,
            "has_thumb": os.path.isfile(os.path.join(bdir, "thumbnail.png")), "error": None, "order": i,
        }
    states = read_mod_list()
    names = set(found)
    for rec in found.values():
        rec["enabled"] = True if rec["name"] == "base" else states.get(rec["name"], True)
        deps = [parse_dep(x) for x in rec["dependencies"]]
        rec["missing_deps"] = [
            p["name"] for p in deps
            if p and p["kind"] in ("required", "nolink")
            and p["name"] not in BUILTIN_MODS and p["name"] not in names
        ]
    _save_scan_cache()
    return sorted(found.values(), key=lambda r: (r.get("order", 99), r["title"].lower()))


def _mod_file(name):
    for rec in scan_mods():
        if rec["name"] == name:
            return rec, os.path.join(CFG["mods_dir"], rec["file"])
    return None, None


def _read_member(rec, full, member):
    if rec["kind"] == "zip":
        with zipfile.ZipFile(full) as z:
            info = _read_info_from_zip(full)
            top = info["_thumb"].rsplit("/", 1)[0] if info.get("_thumb") and "/" in info["_thumb"] else None
            if top is None:
                cands = [n for n in z.namelist() if n.endswith("/info.json") and n.count("/") == 1]
                top = cands[0].split("/")[0] if cands else ""
            path = f"{top}/{member}" if top else member
            return z.read(path) if path in z.namelist() else None
    p = os.path.join(full, member)
    if os.path.isfile(p):
        with open(p, "rb") as f:
            return f.read()
    return None


def thumb_bytes(name):
    rec, full = _mod_file(name)
    if rec and rec["has_thumb"]:
        return _read_member(rec, full, "thumbnail.png")
    return None


def local_changelog(name):
    rec, full = _mod_file(name)
    if not rec or rec["kind"] == "broken":
        return ""
    data = _read_member(rec, full, "changelog.txt")
    return data.decode("utf-8-sig", errors="replace") if data else ""


# ---------------------------------------------------------------- portal
_full_cache = {}
_portal_list = {"ts": 0, "items": []}


def portal_full(name, force=False):
    with lock:
        c = _full_cache.get(name)
        if c and not force and time.time() - c[0] < 600:
            return c[1]
    data = http_json(f"{PORTAL}/api/mods/{urllib.parse.quote(name)}/full")
    with lock:
        _full_cache[name] = (time.time(), data)
        if len(_full_cache) > 150:  # не держать в памяти сотни больших ответов
            for k in sorted(_full_cache, key=lambda k: _full_cache[k][0])[:50]:
                _full_cache.pop(k, None)
    return data


def compatible_releases(full):
    accepted = set(CFG.get("factorio_versions") or [])
    rels = [r for r in full.get("releases", [])
            if not accepted or r.get("info_json", {}).get("factorio_version") in accepted]
    return sorted(rels, key=lambda r: vtuple(r["version"]), reverse=True)


def portal_list(force=False):
    path = os.path.join(CACHE_DIR, "portal_list.json")
    with lock:
        if _portal_list["items"] and not force and time.time() - _portal_list["ts"] < PORTAL_LIST_TTL:
            return _portal_list["items"]
    if not force and os.path.isfile(path) and time.time() - os.path.getmtime(path) < PORTAL_LIST_TTL:
        items = read_json(path, []) or []
        if items:
            with lock:
                _portal_list.update(ts=os.path.getmtime(path), items=items)
            return items
    data = http_json(f"{PORTAL}/api/mods?page_size=max", timeout=180)
    items = []
    for r in data.get("results", []):
        lr = r.get("latest_release") or {}
        items.append({
            "name": r.get("name"), "title": r.get("title") or r.get("name"),
            "owner": r.get("owner", ""), "summary": r.get("summary", ""),
            "downloads": r.get("downloads_count", 0), "category": r.get("category", ""),
            "version": lr.get("version", ""),
            "factorio_version": (lr.get("info_json") or {}).get("factorio_version", ""),
            "released_at": lr.get("released_at", ""),
        })
    os.makedirs(CACHE_DIR, exist_ok=True)
    write_json(path, items)
    with lock:
        _portal_list.update(ts=time.time(), items=items)
    return items


_meta_cache = None


def mod_meta(names_versions):
    """Превью и requires_space_age для модов страницы (короткий /api/mods/{name}, кэш на диске)."""
    global _meta_cache
    path = os.path.join(CACHE_DIR, "meta.json")
    with lock:
        if _meta_cache is None:
            _meta_cache = read_json(path, {}) or {}
    need = [(n, v) for n, v in names_versions if _meta_cache.get(n, {}).get("v") != v or "tags" not in _meta_cache.get(n, {})]

    def fetch(nv):
        n, v = nv
        try:
            r = portal_full(n)
            fvs = sorted({x.get("info_json", {}).get("factorio_version", "") for x in r.get("releases", [])} - {""},
                         key=vtuple)
            return n, {"v": v, "thumbnail": r.get("thumbnail"), "space_age": bool(r.get("requires_space_age")),
                       "tags": r.get("tags") or [],
                       "fv_range": (fvs[0] if len(fvs) == 1 else f"{fvs[0]} - {fvs[-1]}") if fvs else ""}
        except Exception:
            return n, None

    if need:
        with ThreadPoolExecutor(max_workers=10) as ex:
            for n, meta in ex.map(fetch, need):
                if meta:
                    _meta_cache[n] = meta
        with lock:
            os.makedirs(CACHE_DIR, exist_ok=True)
            write_json(path, _meta_cache)
    return {n: _meta_cache.get(n, {}) for n, _ in names_versions}


def search_portal(q, version_filter, sort, page, per_page=20, cats_in=(), cats_out=(), hide_installed=False):
    items = portal_list()
    ql = (q or "").strip().lower()
    res = [i for i in items if i["category"] != "internal"]
    if version_filter:
        res = [i for i in res if i["factorio_version"] == version_filter]
    if hide_installed:
        inst = {m["name"] for m in scan_mods()}
        res = [i for i in res if i["name"] not in inst]
    if ql:
        terms = ql.split()
        res = [i for i in res if all(t in (i["name"] + " " + i["title"] + " " + i["summary"] + " " + i["owner"]).lower() for t in terms)]
    counts = {}
    for i in res:
        c = i["category"] or "no-category"
        counts[c] = counts.get(c, 0) + 1
    if cats_in:
        res = [i for i in res if (i["category"] or "no-category") in cats_in]
    if cats_out:
        res = [i for i in res if (i["category"] or "no-category") not in cats_out]
    if sort == "updated":
        res = sorted(res, key=lambda i: i["released_at"], reverse=True)
    elif sort == "name":
        res = sorted(res, key=lambda i: i["title"].lower())
    elif sort == "relevance" and ql:
        res = sorted(res, key=lambda i: (ql not in i["title"].lower(), -i["downloads"]))
    else:
        res = sorted(res, key=lambda i: i["downloads"], reverse=True)
    total = len(res)
    pages = max(1, -(-total // per_page))
    page = min(max(1, page), pages)
    start = (page - 1) * per_page
    page_items = [dict(i) for i in res[start:start + per_page]]
    try:
        meta = mod_meta([(i["name"], i["version"]) for i in page_items])
        for i in page_items:
            i.update({k: v for k, v in meta.get(i["name"], {}).items() if k != "v"})
    except Exception:
        traceback.print_exc()
    return {"total": total, "page": page, "pages": pages, "items": page_items, "categories": counts}


def portal_batch(names):
    """Релизы сразу для многих модов: /api/mods?namelist=... (порциями по 80)."""
    out = {}
    chunks = [names[i:i + 80] for i in range(0, len(names), 80)]

    def fetch(chunk):
        q = urllib.parse.urlencode({"namelist": ",".join(chunk), "page_size": "max"})
        return http_json(f"{PORTAL}/api/mods?{q}", timeout=60).get("results", [])

    with ThreadPoolExecutor(max_workers=4) as ex:
        for results in ex.map(fetch, chunks):
            for r in results:
                out[r["name"]] = r
    return out


GAME_SORTS = {"relevancy", "most_downloads", "last_updated_at", "trending"}


def game_search(q="", page=1, sort="relevancy", version="", cat_in=(), cat_out=(), tag_in=(), tag_out=(),
                exp_in=(), exp_out=(), bookmarks=False, deprecated=False, page_size=20):
    """Поиск модов как в игре: POST /api/search портала (нужны логин и токен factorio.com).
    Отдаёт счётчики категорий/тегов/дополнений, превью, теги, Space Age, закладки, устаревшие моды."""
    if not CFG.get("username") or not CFG.get("token"):
        raise RuntimeError("no-token")
    body = {"username": CFG["username"], "token": CFG["token"], "query": q or "", "page": max(1, int(page)),
            "page_size": page_size, "sort_attribute": sort if sort in GAME_SORTS else "relevancy",
            "show_deprecated": bool(deprecated), "only_bookmarks": bool(bookmarks)}
    if version:
        body["version"] = version
    for key, val in (("category", cat_in), ("exclude_category", cat_out), ("tag", tag_in), ("exclude_tag", tag_out),
                     ("expansion", exp_in), ("exclude_expansion", exp_out)):
        if val:
            body[key] = list(val)
    req = urllib.request.Request(PORTAL + "/api/search", data=json.dumps(body).encode("utf-8"),
                                 headers={"Content-Type": "application/json", "User-Agent": USER_AGENT})
    try:
        with urllib.request.urlopen(req, timeout=45) as r:
            d = json.loads(r.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        if e.code in (401, 403):
            raise AuthError("Портал отказал в доступе (403): логин или токен factorio.com недействителен.")
        raise
    pg = d.get("pagination") or {}
    # заранее подгружаем карточки первых модов страницы — клик по ним откроется сразу
    names = [r.get("name") for r in d.get("results", [])[:10] if r.get("name")]
    threading.Thread(target=lambda: [_safe_full(n) for n in names], daemon=True).start()
    items = [{
        "name": r.get("name"), "title": r.get("title") or r.get("name"), "owner": r.get("owner", ""),
        "summary": r.get("summary", ""), "downloads": r.get("downloads_count", 0), "category": r.get("category", ""),
        "version": r.get("latest_release_version", ""), "factorio_version": ", ".join(r.get("factorio_versions") or []),
        "released_at": (r.get("updated_at") or "") + ("Z" if r.get("updated_at") and not r["updated_at"].endswith("Z") else ""),
        "thumbnail": r.get("thumbnail") or "", "tags": r.get("tags") or [], "space_age": bool(r.get("requires_space_age")),
        "deprecated": bool(r.get("deprecated")),
    } for r in d.get("results", [])]
    return {"total": pg.get("count", len(items)), "page": pg.get("page", page), "pages": max(1, pg.get("page_count", 1)),
            "items": items, "categories": d.get("category_hits") or {}, "tags": d.get("tag_hits") or {},
            "expansions": d.get("expansion_hits") or {}, "game": True}


def check_updates():
    mods = [m for m in scan_mods() if m["kind"] == "zip" and m["name"] not in BUILTIN_MODS]
    result = {}
    portal = portal_batch([m["name"] for m in mods])
    remember_releases(portal)

    def one(m):
        full = portal.get(m["name"])
        if not full:
            return m["name"], {"status": "not_on_portal"}
        rels = compatible_releases(full)
        allrels = sorted(full.get("releases", []), key=lambda r: vtuple(r["version"]), reverse=True)
        best = rels[0] if rels else None
        newest_any = allrels[0] if allrels else None
        info = {
            "latest": best["version"] if best else None,
            "latest_any": newest_any["version"] if newest_any else None,
            "latest_any_fv": (newest_any or {}).get("info_json", {}).get("factorio_version"),
        }
        if best and vtuple(best["version"]) > vtuple(m["version"]):
            info["status"] = "update"
        elif not best:
            info["status"] = "incompatible"
        else:
            info["status"] = "ok"
        return m["name"], info

    for m in mods:
        name, info = one(m)
        result[name] = info
    return result


# ---------------------------------------------------------------- jobs
JOBS = {}
JOB_ORDER = []
_job_cv = threading.Condition()
_job_queue = []


FINISHED = ("done", "error", "skipped", "cancelled")
BATCH = {"total": 0, "done": 0, "errors": 0, "running": [], "after": None}
CANCEL = threading.Event()
DOWNLOAD_WORKERS = 3  # сколько модов качается одновременно: моды маленькие, больше всего времени уходит на ожидание портала
_deps_lock = threading.Lock()  # параллельные загрузки не должны дважды поставить в очередь одну зависимость


class Cancelled(Exception):
    pass


class AuthError(RuntimeError):
    """Портал не принимает логин/токен — остальные загрузки тоже не пройдут."""


def new_job(kind, name, version=None, auto=False):
    jid = uuid.uuid4().hex[:10]
    job = {"id": jid, "kind": kind, "name": name, "version": version, "state": "queued",
           "progress": 0.0, "message": "В очереди", "auto": auto, "created": time.time()}
    with _job_cv:
        if not _job_queue and not BATCH["running"]:
            BATCH.update(total=0, done=0, errors=0, auth_error=None)  # новая партия загрузок
            for j in list(JOB_ORDER):
                if JOBS[j]["state"] in FINISHED:
                    JOB_ORDER.remove(j)
                    JOBS.pop(j, None)
        JOBS[jid] = job
        JOB_ORDER.append(jid)
        _job_queue.append(jid)
        BATCH["total"] += 1
        _job_cv.notify()
    return job


def jobs_snapshot():
    with _job_cv:
        running = [JOBS[j] for j in BATCH["running"] if j in JOBS]
        # для полосы загрузки — тот, что идёт дольше всех (первый запущенный)
        cur = running[0] if running else None
        return {"jobs": [{k: v for k, v in JOBS[j].items() if not k.startswith("_")} for j in JOB_ORDER[-300:]],
                "batch": {k: BATCH[k] for k in ("total", "done", "errors")},
                "auth_error": BATCH.get("auth_error"),
                "current": {k: v for k, v in cur.items() if not k.startswith("_")} if cur else None,
                "running": len(running),
                "active": bool(_job_queue) or cur is not None}


def cancel_jobs():
    with _job_cv:
        for jid in _job_queue:
            JOBS[jid].update(state="cancelled", message="Отменено")
            BATCH["done"] += 1
        _job_queue.clear()
        BATCH["after"] = None
        if BATCH["running"]:
            CANCEL.set()


def clear_finished_jobs():
    with _job_cv:
        for j in list(JOB_ORDER):
            if JOBS[j]["state"] in FINISHED:
                JOB_ORDER.remove(j)
                JOBS.pop(j, None)


_RELEASES = {}  # name -> (время, список релизов) из лёгкого пакетного запроса портала


def remember_releases(portal_items):
    now = time.time()
    with lock:
        for name, item in portal_items.items():
            _RELEASES[name] = (now, item.get("releases") or [])


def _cached_releases(name):
    with lock:
        c = _RELEASES.get(name)
    return c[1] if c and time.time() - c[0] < 1800 else None


def get_releases(name):
    """Список релизов мода: из кэша проверки обновлений, иначе лёгкий запрос namelist (без changelog).
    Запрос берёт сразу и все моды из очереди загрузок, чьих версий ещё нет, — следующим запрашивать уже не нужно."""
    rels = _cached_releases(name)
    if rels is not None:
        return rels
    with _prefetch_lock:  # если общий запрос уже идёт — дождаться его, а не спрашивать портал отдельно
        if _cached_releases(name) is None:
            _prefetch_releases(extra=[name], quiet=False)
    rels = _cached_releases(name)
    if rels is None:
        raise RuntimeError(f"Мод «{name}» не найден на портале")
    return rels


_prefetch_lock = threading.Lock()


def prefetch_releases():
    """Версии всех модов из очереди — одним пакетным запросом к порталу вместо запроса на каждый мод."""
    with _prefetch_lock:
        _prefetch_releases()


def _prefetch_releases(extra=(), quiet=True):
    with _job_cv:
        names = [JOBS[j]["name"] for j in _job_queue + BATCH["running"]
                 if j in JOBS and JOBS[j]["kind"] in ("install", "update", "download")]
    need = sorted({n for n in list(extra) + names if _cached_releases(n) is None})
    if not need or (quiet and len(need) < 2):
        return  # один мод get_releases запросит сам, когда до него дойдёт очередь
    try:
        remember_releases(portal_batch(need))
        if len(need) > 1:
            print(f"[jobs] версии {len(need)} модов получены одним запросом")
    except Exception as e:
        if not quiet:
            raise
        print(f"[jobs] предзагрузка версий не удалась: {e}")  # не страшно: каждый мод запросит свои версии сам


def pick_release(name, version=None):
    rels = get_releases(name)
    if version:
        exact = [r for r in rels if r.get("version") == version]
        if exact:
            return exact[0]
    comp = compatible_releases({"releases": rels})
    if not comp:
        raise RuntimeError(f"У «{name}» нет версии для Factorio {', '.join(CFG['factorio_versions'])}")
    return comp[0]


def queue_missing_deps(deps, parent):
    """После скачивания: поставить в очередь недостающие/устаревшие обязательные зависимости."""
    with _deps_lock:
        _queue_missing_deps(deps, parent)
    prefetch_releases()  # версии новых зависимостей — тоже одним запросом


def _queue_missing_deps(deps, parent):
    installed = {m["name"]: m["version"] for m in scan_mods()}
    with _job_cv:
        queued = {j["name"] for j in JOBS.values() if j["state"] not in FINISHED}
    for d in deps or []:
        p = parse_dep(d)
        if not p or p["name"] in BUILTIN_MODS or p["name"] in queued:
            continue
        want = p["kind"] in ("required", "nolink") or (p["kind"] == "optional" and CFG.get("install_optional_deps"))
        if not want:
            continue
        have = installed.get(p["name"])
        if not have:
            j = new_job("install", p["name"], auto=True)
            j["message"] = f"Зависимость для {parent}"
        elif not version_ok(have, p["op"], p["version"]):
            j = new_job("update", p["name"], auto=True)
            j["message"] = f"Нужна новее для {parent}"


def dependency_tree(name, version=None, max_nodes=120):
    """Все зависимости мода (вложенные тоже) для окна установки / скачивания в папку.
    kind: main — сам мод, required — нужен обязательно, optional — по желанию (и всё, что тянет необязательный мод)."""
    installed = {m["name"]: m["version"] for m in scan_mods()}
    out, order, conflicts = {}, [], []
    level = [(name, version, None, "main", None, None)]
    while level and len(out) < max_nodes:
        level = [x for x in level if x[0] not in out]
        fulls = {}
        with ThreadPoolExecutor(max_workers=6) as ex:
            for n, res in zip([x[0] for x in level], ex.map(lambda x: _safe_full(x[0]), level)):
                fulls[n] = res
        nxt = []
        for n, ver, parent, kind, op, need in level:
            if n in out:
                continue
            full, err = fulls.get(n, (None, "нет ответа"))
            rel = None
            if full:
                rels = full.get("releases", [])
                if ver:
                    rel = next((r for r in rels if r.get("version") == ver), None)
                if not rel:
                    comp = compatible_releases(full)
                    rel = comp[0] if comp else None
            have = installed.get(n)
            out[n] = {"name": n, "title": (full or {}).get("title") or n, "kind": kind, "via": parent,
                      "version": rel["version"] if rel else None, "installed": have,
                      "satisfied": bool(have and version_ok(have, op, need)), "need": f"{op} {need}" if op else "",
                      "error": err if not full else (None if rel else "нет версии для вашей игры")}
            order.append(n)
            if kind == "optional":
                continue  # у необязательных — только первый уровень, иначе дерево разрастается до сотни модов
            for d in ((rel or {}).get("info_json") or {}).get("dependencies", []):
                p = parse_dep(d)
                if not p or p["name"] in BUILTIN_MODS:
                    continue
                if p["kind"] == "incompatible":
                    if p["name"] in installed:  # конфликты — только у самого мода и обязательных зависимостей
                        conflicts.append({"name": p["name"], "by": n})
                    continue
                if p["kind"] == "hidden":
                    continue
                child_kind = "optional" if (p["kind"] == "optional" or kind == "optional") else "required"
                if p["name"] in out:  # уже есть; обязательность сильнее
                    if child_kind == "required" and out[p["name"]]["kind"] == "optional":
                        out[p["name"]]["kind"] = "required"
                    continue
                nxt.append((p["name"], None, n, child_kind, p["op"], p["version"]))
        # если мод встречается и как обязательный, и как необязательный — берём обязательный
        merged = {}
        for x in nxt:
            if x[0] not in merged or (x[3] == "required" and merged[x[0]][3] == "optional"):
                merged[x[0]] = x
        level = list(merged.values())
    return {"mods": [out[n] for n in order], "conflicts": conflicts}


def _safe_full(n):
    try:
        return portal_full(n), None
    except urllib.error.HTTPError as e:
        return None, "нет на портале" if e.code == 404 else f"ошибка портала {e.code}"
    except Exception as e:
        return None, str(e)


def deps_from_file(file_name):
    try:
        info = _read_info_from_zip(os.path.join(CFG["mods_dir"], file_name))
        return (info or {}).get("dependencies", [])
    except Exception:
        return []


def resolve_install(name, version=None, seen=None, installed=None):
    """Возвращает список (name, release) для установки: сам мод + недостающие зависимости."""
    seen = seen if seen is not None else set()
    installed = installed if installed is not None else {m["name"]: m["version"] for m in scan_mods()}
    if name in seen or name in BUILTIN_MODS:
        return []
    seen.add(name)
    full = portal_full(name)
    rels = compatible_releases(full)
    if version:
        rels = [r for r in full.get("releases", []) if r["version"] == version] or rels
    if not rels:
        raise RuntimeError(f"У «{name}» нет версии для Factorio {', '.join(CFG['factorio_versions'])}")
    rel = rels[0]
    plan = [(name, rel)]
    for d in rel.get("info_json", {}).get("dependencies", []):
        p = parse_dep(d)
        if not p or p["name"] in BUILTIN_MODS:
            continue
        want = p["kind"] in ("required", "nolink") or (p["kind"] == "optional" and CFG.get("install_optional_deps"))
        if not want:
            continue
        have = installed.get(p["name"])
        if have and version_ok(have, p["op"], p["version"]):
            continue
        try:
            plan += resolve_install(p["name"], None, seen, installed)
        except Exception:
            if p["kind"] != "optional":
                raise
    return plan


def download_release(job, name, rel, dest_dir=None):
    """Скачать релиз. dest_dir=None — установить в папку модов игры; иначе просто сохранить zip в dest_dir."""
    if not CFG.get("username") or not CFG.get("token"):
        raise RuntimeError("Нет логина/токена factorio.com — укажите их в «Настройках»")
    install = dest_dir is None
    mods_dir = CFG["mods_dir"] if install else dest_dir
    os.makedirs(mods_dir, exist_ok=True)
    if not install and os.path.isfile(os.path.join(mods_dir, rel["file_name"])):
        job.update(version=rel["version"])
        return "exists"
    q = urllib.parse.urlencode({"username": CFG["username"], "token": CFG["token"]})
    url = f"{PORTAL}{rel['download_url']}?{q}"
    target = os.path.join(mods_dir, rel["file_name"])
    part = target + ".part"
    job.update(state="downloading", message=f"Скачивание {rel['file_name']}", version=rel["version"])
    sha = hashlib.sha1()
    try:
        with http_get(url, timeout=60) as r:
            ctype = r.headers.get("Content-Type", "")
            if "html" in ctype:
                raise RuntimeError("Портал вернул страницу входа — проверьте логин и токен")
            total = int(r.headers.get("Content-Length") or 0)
            got = 0
            with open(part, "wb") as f:
                while True:
                    if CANCEL.is_set():
                        raise Cancelled()
                    chunk = r.read(65536)
                    if not chunk:
                        break
                    f.write(chunk)
                    sha.update(chunk)
                    got += len(chunk)
                    job["progress"] = got / total if total else 0
                    job["message"] = f"Скачивание {rel['file_name']} — {got / 1048576:.1f} МБ"
    except urllib.error.HTTPError as e:
        if os.path.exists(part):
            os.remove(part)
        if e.code in (401, 403):
            raise AuthError("Портал отказал в скачивании (403): логин или токен factorio.com недействителен. "
                            "Возьмите новый токен на factorio.com/profile и вставьте его в «Настройках».")
        raise
    except Exception:
        if os.path.exists(part):
            os.remove(part)
        raise
    if rel.get("sha1") and sha.hexdigest() != rel["sha1"]:
        os.remove(part)
        raise RuntimeError("Контрольная сумма SHA1 не совпала — файл повреждён")
    if not install:  # скачивание в отдельную папку: игру и mod-list.json не трогаем
        os.replace(part, target)
        return "saved"
    job.update(state="installing", message="Установка", progress=1.0)
    # удалить старые версии этого мода
    if not CFG.get("keep_old_versions"):
        for entry in os.listdir(mods_dir):
            full = os.path.join(mods_dir, entry)
            if entry.lower().endswith(".zip") and entry != rel["file_name"] and os.path.isfile(full):
                if re.fullmatch(re.escape(name) + r"_\d+\.\d+\.\d+\.zip", entry):
                    try:
                        os.remove(full)
                    except OSError:
                        pass
    os.replace(part, target)
    with lock:
        states = read_mod_list()
        if name not in states:
            states[name] = True
            write_mod_list(states)


def copy_installed(job):
    """Скачивание в папку: если эта версия мода уже есть в папке модов игры — копируем zip оттуда.
    Версия не указана → берём установленную. True — скопировано (или уже было в папке)."""
    rec = next((m for m in scan_mods() if m["name"] == job["name"] and m["kind"] == "zip"), None)
    if not rec or (job.get("version") and job["version"] != rec["version"]):
        return False
    src = os.path.join(CFG["mods_dir"], rec["file"])
    dest_dir = job["dest"]
    os.makedirs(dest_dir, exist_ok=True)
    target = os.path.join(dest_dir, rec["file"])
    job.update(version=rec["version"])
    if os.path.isfile(target) and os.path.getsize(target) == os.path.getsize(src):
        job.update(state="done", progress=1.0, message="Уже есть в папке: " + rec["file"])
        return True
    job.update(state="downloading", message="Копирование из папки модов: " + rec["file"], progress=0.0)
    total, got, part = os.path.getsize(src) or 1, 0, target + ".part"
    try:
        with open(src, "rb") as fi, open(part, "wb") as fo:
            while True:
                if CANCEL.is_set():
                    raise Cancelled()
                chunk = fi.read(1 << 20)
                if not chunk:
                    break
                fo.write(chunk)
                got += len(chunk)
                job["progress"] = got / total
        os.replace(part, target)
    except BaseException:
        if os.path.exists(part):
            os.remove(part)
        raise
    job.update(state="done", progress=1.0, message="Скопировано из папки модов: " + rec["file"])
    return True


def run_job(job):
    try:
        if job["kind"] == "download" and copy_installed(job):
            return  # нужная версия уже лежит в папке модов игры — скопировали, портал не нужен
        if not CFG.get("username") or not CFG.get("token"):
            raise RuntimeError("Нет логина/токена factorio.com — укажите их в «Настройках»")
        if job["kind"] in ("install", "update"):
            job.update(state="resolving", message="Поиск версии на портале")
            rel = pick_release(job["name"], job.get("version") if job["kind"] == "install" else None)
            cur = next((m for m in scan_mods() if m["name"] == job["name"]), None)
            if job["kind"] == "update" and cur and vtuple(rel["version"]) <= vtuple(cur["version"]):
                job.update(state="skipped", message="Уже последняя версия", progress=1.0)
                return
            if job["kind"] == "install" and cur and cur["version"] == rel["version"]:
                job.update(state="skipped", message="Уже установлен", progress=1.0)
                return
            download_release(job, job["name"], rel)
            # зависимости читаем из скачанного файла — без лишних запросов к порталу
            # (если пользователь сам выбрал зависимости в окне установки — ничего не добавляем)
            if not job.get("no_deps"):
                queue_missing_deps(deps_from_file(rel["file_name"]), job["name"])
        elif job["kind"] == "download":
            # скачать zip в выбранную папку, не устанавливая в игру
            job.update(state="resolving", message="Поиск версии на портале")
            rel = pick_release(job["name"], job.get("version"))
            res = download_release(job, job["name"], rel, dest_dir=job["dest"])
            job.update(state="done", progress=1.0,
                       message=("Уже есть в папке: " if res == "exists" else "Сохранено: ") + rel["file_name"])
            return
        elif job["kind"] == "install_resolved":
            download_release(job, job["name"], job["_rel"])
        job.update(state="done", message=f"Готово: {job['name']} {job.get('version') or ''}".strip(), progress=1.0)
    except Cancelled:
        job.update(state="cancelled", message="Отменено")
    except AuthError as e:
        job.update(state="error", message=str(e))
        with _job_cv:  # остальная очередь тоже упрётся в 403 — останавливаем её сразу
            for jid in _job_queue:
                JOBS[jid].update(state="cancelled", message="Остановлено: нет доступа к порталу")
                BATCH["done"] += 1
            _job_queue.clear()
            BATCH["after"] = None
            BATCH["auth_error"] = str(e)
    except Exception as e:
        if not isinstance(e, RuntimeError):
            traceback.print_exc()
        job.update(state="error", message=str(e))
    finally:
        job.pop("_rel", None)


def _next_job():
    """Следующая задача из очереди; мод, который уже качается в другом потоке, пропускаем — дойдём до него позже."""
    busy = {JOBS[j]["name"] for j in BATCH["running"] if j in JOBS}
    for i, jid in enumerate(_job_queue):
        if jid not in JOBS or JOBS[jid]["name"] not in busy:
            return _job_queue.pop(i)
    return None


def job_worker():
    while True:
        with _job_cv:
            while True:
                jid = _job_queue and _next_job()
                if jid:
                    break
                _job_cv.wait()
            job = JOBS.get(jid)
            BATCH["running"].append(jid)
            # началась партия загрузок — сразу берём версии всей очереди. Замок занимаем, пока очередь
            # ещё у нас: другие потоки в get_releases дождутся общего запроса, а не пойдут на портал сами
            first = len(BATCH["running"]) == 1 and _prefetch_lock.acquire(blocking=False)
        if first:
            try:
                _prefetch_releases()
            finally:
                _prefetch_lock.release()
        if job:
            run_job(job)
        after = None
        with _job_cv:
            BATCH["running"].remove(jid)
            BATCH["done"] += 1
            if job and job["state"] == "error":
                BATCH["errors"] += 1
            if not BATCH["running"]:
                CANCEL.clear()  # отмена действует, пока не остановятся все текущие загрузки
            if not _job_queue and not BATCH["running"] and BATCH["after"]:
                after, BATCH["after"] = BATCH["after"], None
            _job_cv.notify_all()  # освободился мод — другой поток может взять пропущенную задачу
        if after:  # действие после загрузок, например запуск игры с модпаком
            try:
                after()
            except Exception:
                traceback.print_exc()


# ---------------------------------------------------------------- actions
def delete_mod(name):
    d = CFG["mods_dir"]
    removed = []
    for rec in scan_mods():
        if rec["name"] != name:
            continue
        if rec["kind"] == "builtin":
            raise RuntimeError("Встроенные моды игры удалить нельзя")
        for f in [rec["file"]] + rec.get("other_files", []):
            full = os.path.join(d, f)
            if os.path.isdir(full):
                shutil.rmtree(full)
            elif os.path.isfile(full):
                os.remove(full)
            removed.append(f)
    with lock:
        states = read_mod_list()
        if name in states:
            del states[name]
            write_mod_list(states)
    return removed


def set_enabled(names, enabled):
    with lock:
        states = read_mod_list()
        for rec in scan_mods():
            states.setdefault(rec["name"], True)
        for n in names:
            if n != "base":  # base всегда включён
                states[n] = bool(enabled)
        write_mod_list(states)


def factorio_running():
    if os.name != "nt":
        return False
    try:
        out = subprocess.run(["tasklist", "/FI", "IMAGENAME eq factorio.exe", "/NH"],
                             capture_output=True, text=True, timeout=5,
                             creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0)).stdout
        return "factorio.exe" in out.lower()
    except Exception:
        return False


def open_path(p):
    if os.name == "nt":
        os.startfile(p)
    elif sys.platform == "darwin":
        subprocess.Popen(["open", p])
    else:
        subprocess.Popen(["xdg-open", p])


def launch_game():
    if factorio_running():
        raise RuntimeError("Factorio уже запущен — закройте игру, чтобы применить моды")
    gd = CFG.get("game_dir") or ""
    exe = os.path.join(gd, "bin", "x64", "factorio.exe")
    if os.path.isfile(exe):
        subprocess.Popen([exe], cwd=os.path.dirname(exe))
        return True
    if "steamapps" in gd.lower():
        open_path("steam://rungameid/427520")
        return True
    raise RuntimeError("Не найден factorio.exe — укажите папку игры в «Настройках»")


# ---------------------------------------------------------------- modpacks
PACKS_PATH = os.path.join(APP_DIR, "modpacks.json")
DLC_MODS = ["space-age", "quality", "elevated-rails", "recycler"]


def load_packs():
    data = read_json(PACKS_PATH, {}) or {}
    return data.get("packs", [])


def save_packs(packs):
    write_json(PACKS_PATH, {"packs": packs})


def current_enabled():
    states = read_mod_list()
    names = {m["name"] for m in scan_mods() if states.get(m["name"], True)}
    names |= {n for n in DLC_MODS if states.get(n, True)}
    names.discard("base")
    return sorted(names, key=str.lower)


def pack_status(pack):
    installed = {m["name"] for m in scan_mods()}
    missing = [n for n in pack["mods"] if n not in installed and n not in BUILTIN_MODS]
    return dict(pack, missing=missing)


def save_pack(name, mods, old_name=None, description=""):
    name = (name or "").strip()
    if not name:
        raise RuntimeError("Укажите название модпака")
    packs = load_packs()
    if old_name != name and any(p["name"] == name for p in packs):
        raise RuntimeError(f"Модпак «{name}» уже есть")
    prev = next((p for p in packs if p["name"] == (old_name or name)), None)
    pack = {"name": name, "description": description, "mods": sorted(set(mods), key=str.lower),
            "created": prev["created"] if prev else time.time(), "updated": time.time()}
    packs = [p for p in packs if p["name"] != (old_name or name)] + [pack]
    save_packs(sorted(packs, key=lambda p: p["name"].lower()))
    return pack


def delete_pack(name):
    save_packs([p for p in load_packs() if p["name"] != name])


def apply_pack(name):
    """Включить в mod-list.json ровно моды модпака (остальные — отключить)."""
    pack = next((p for p in load_packs() if p["name"] == name), None)
    if not pack:
        raise RuntimeError("Модпак не найден")
    want = set(pack["mods"])
    with lock:
        states = read_mod_list()
        for m in scan_mods():
            states[m["name"]] = m["name"] in want or m["name"] == "base"
        for n in DLC_MODS:
            states[n] = n in want
        write_mod_list(states)
        CFG["active_pack"] = name
        save_config()
    return pack


def launch_pack(name, download_missing=True):
    if factorio_running():
        raise RuntimeError("Factorio уже запущен — закройте игру")
    pack = pack_status(next((p for p in load_packs() if p["name"] == name), None) or {"name": name, "mods": []})
    if pack["missing"] and download_missing:
        for n in pack["missing"]:
            new_job("install", n)
        with _job_cv:
            BATCH["after"] = lambda: (apply_pack(name), launch_game())
        return {"queued": pack["missing"]}
    apply_pack(name)
    launch_game()
    return {"queued": []}


# ---------------------------------------------------------------- HTTP
class Handler(BaseHTTPRequestHandler):
    server_version = "FMM/1.0"

    def log_message(self, fmt, *args):
        pass

    def _send(self, code, body, ctype="application/json; charset=utf-8", extra=None):
        if isinstance(body, (dict, list)):
            body = json.dumps(body, ensure_ascii=False).encode("utf-8")
        elif isinstance(body, str):
            body = body.encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        if "Cache-Control" not in (extra or {}):
            self.send_header("Cache-Control", "no-store")
        for k, v in (extra or {}).items():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(body)

    def _body(self):
        n = int(self.headers.get("Content-Length") or 0)
        if not n:
            return {}
        return json.loads(self.rfile.read(n).decode("utf-8"))

    def _check_origin(self):
        # защита от запросов со сторонних сайтов
        origin = self.headers.get("Origin")
        host = self.headers.get("Host", "")
        if origin and urllib.parse.urlparse(origin).netloc != host:
            return False
        return host.split(":")[0] in ("127.0.0.1", "localhost")

    def do_GET(self):
        try:
            if not self._check_origin():
                return self._send(403, {"error": "forbidden"})
            u = urllib.parse.urlparse(self.path)
            qs = urllib.parse.parse_qs(u.query)
            p = u.path
            if p in ("/", "/index.html"):
                with open(os.path.join(RES_DIR, "index.html"), "rb") as f:
                    return self._send(200, f.read(), "text/html; charset=utf-8")
            if p.startswith("/i18n/"):
                name = os.path.basename(p)
                fp = os.path.join(RES_DIR, "i18n", name)
                if re.fullmatch(r"[a-z]{2}(-[A-Z]{2})?\.json", name) and os.path.isfile(fp):
                    with open(fp, "rb") as f:
                        return self._send(200, f.read(), "application/json; charset=utf-8")
                return self._send(404, {"error": "no such language"})
            if p.startswith("/game/"):
                # звуки и спрайты из установленной игры (только чтение, только graphics/sound)
                rel = urllib.parse.unquote(p[len("/game/"):])
                if not re.fullmatch(r"(core|base)/(graphics|sound)/[A-Za-z0-9_\-/]+\.(png|jpg|ogg)", rel) or ".." in rel:
                    return self._send(404, {"error": "not found"})
                fp = os.path.join(CFG.get("game_dir") or "", "data", *rel.split("/"))
                if not os.path.isfile(fp):
                    return self._send(404, {"error": "no game asset"})
                ct = {"png": "image/png", "jpg": "image/jpeg", "ogg": "audio/ogg"}[rel.rsplit(".", 1)[1]]
                with open(fp, "rb") as f:
                    return self._send(200, f.read(), ct, {"Cache-Control": "max-age=86400"})
            if p.startswith("/gui/"):
                # спрайты и шрифты интерфейса прямо из установленной игры пользователя
                core = os.path.join(CFG.get("game_dir") or "", "data", "core")
                if p == "/gui/atlas.png":
                    fp, ct = os.path.join(core, "graphics", "gui-new.png"), "image/png"
                elif p == "/gui/background.jpg":  # картинка фона главного меню игры
                    fp, ct = os.path.join(core, "graphics", "background-image.jpg"), "image/jpeg"
                else:
                    name = os.path.basename(p)
                    if not re.fullmatch(r"(Lilittium|TitilliumWeb)-(Regular|Bold|SemiBold)\.ttf", name):
                        return self._send(404, {"error": "not found"})
                    fp, ct = os.path.join(core, "fonts", name), "font/ttf"
                if not os.path.isfile(fp):
                    return self._send(404, {"error": "no game asset"})
                with open(fp, "rb") as f:
                    return self._send(200, f.read(), ct)
            if p == "/api/state":
                return self._send(200, {"config": public_config(), "mods": scan_mods(),
                                        "mods_dir_exists": os.path.isdir(CFG["mods_dir"]),
                                        "factorio_running": factorio_running()})
            if p == "/api/jobs":
                return self._send(200, jobs_snapshot())
            if p == "/api/packs":
                return self._send(200, {"packs": [pack_status(x) for x in load_packs()],
                                        "active": CFG.get("active_pack"), "current": current_enabled()})
            if p == "/api/portal/info":
                # лёгкая карточка мода, как в игре: без списка изменений, полного описания, FAQ и галереи
                name = qs.get("name", [""])[0]
                full = portal_full(name)
                comp = compatible_releases(full)
                keep = ("name", "title", "summary", "owner", "homepage", "source_url", "thumbnail", "downloads_count",
                        "category", "tags", "requires_space_age", "deprecated")
                info = {k: full.get(k) for k in keep}
                cv = comp[0]["version"] if comp else None
                rels = full.get("releases", [])
                newest = max(rels, key=lambda r: vtuple(r.get("version", "0")), default={}).get("version")
                # зависимости нужны только у версии, которую покажем (подходящей или самой новой) — так в разы меньше данных
                info["releases"] = [{"version": r.get("version"), "released_at": (r.get("released_at") or "")[:10],
                                     "info_json": dict({"factorio_version": (r.get("info_json") or {}).get("factorio_version")},
                                                       **({"dependencies": (r.get("info_json") or {}).get("dependencies", [])}
                                                          if r.get("version") in (cv, newest) else {}))}
                                    for r in rels]
                info["compatible_version"] = cv
                return self._send(200, info)
            if p == "/api/portal/gsearch":
                lst = lambda k: [x for x in qs.get(k, [""])[0].split(",") if x]
                try:
                    return self._send(200, game_search(
                        q=qs.get("q", [""])[0], page=int(qs.get("page", ["1"])[0]), sort=qs.get("sort", ["relevancy"])[0],
                        version=qs.get("fv", [""])[0], cat_in=lst("cin"), cat_out=lst("cout"), tag_in=lst("tin"),
                        tag_out=lst("tout"), exp_in=lst("ein"), exp_out=lst("eout"),
                        bookmarks=qs.get("bm", ["0"])[0] == "1", deprecated=qs.get("dep", ["0"])[0] == "1"))
                except RuntimeError as e:
                    return self._send(409 if str(e) == "no-token" else 502, {"error": str(e)})
            if p == "/api/deps_tree":
                return self._send(200, dependency_tree(qs.get("name", [""])[0], qs.get("version", [""])[0] or None))
            if p == "/api/changelog":
                name = qs.get("name", [""])[0]
                text = ""
                try:
                    text = portal_full(name).get("changelog") or ""
                except Exception:
                    pass
                return self._send(200, {"changelog": text or local_changelog(name)})
            if p == "/api/thumb":
                data = thumb_bytes(qs.get("name", [""])[0])
                if data:
                    return self._send(200, data, "image/png")
                return self._send(404, {"error": "no thumb"})
            if p == "/api/portal/search":
                split = lambda k: [x for x in qs.get(k, [""])[0].split(",") if x]
                return self._send(200, search_portal(
                    qs.get("q", [""])[0], qs.get("fv", [""])[0], qs.get("sort", ["downloads"])[0],
                    int(qs.get("page", ["1"])[0]), cats_in=split("cin"), cats_out=split("cout"),
                    hide_installed=qs.get("hide", ["0"])[0] == "1"))
            if p == "/api/portal/mod":
                name = qs.get("name", [""])[0]
                full = portal_full(name)
                comp = compatible_releases(full)
                full = dict(full)
                full["compatible_version"] = comp[0]["version"] if comp else None
                full.pop("changelog", None) if qs.get("nochangelog") else None
                return self._send(200, full)
            return self._send(404, {"error": "not found"})
        except urllib.error.HTTPError as e:
            return self._send(502, {"error": f"Портал: {e.code} {e.reason}"})
        except Exception as e:
            traceback.print_exc()
            return self._send(500, {"error": str(e)})

    def do_POST(self):
        try:
            if not self._check_origin():
                return self._send(403, {"error": "forbidden"})
            p = urllib.parse.urlparse(self.path).path
            b = self._body()
            if p == "/api/check_updates":
                return self._send(200, check_updates())
            if p == "/api/update":
                for n in b.get("names", []):
                    new_job("update", n)
                return self._send(200, {"ok": True})
            if p == "/api/install":
                j = new_job("install", b["name"], b.get("version"))
                if "deps" in b:  # пользователь сам выбрал зависимости в окне установки
                    j["no_deps"] = True
                    for d in b["deps"]:
                        dj = new_job("install", d["name"], d.get("version"), auto=True)
                        dj["no_deps"] = True
                        dj["message"] = f"Зависимость для {b['name']}"
                return self._send(200, {"ok": True})
            if p == "/api/download_to":
                dest = (b.get("dir") or "").strip()
                if not dest or not os.path.isabs(dest):
                    return self._send(400, {"error": "Выберите папку для скачивания"})
                if os.path.normcase(os.path.normpath(dest)) == os.path.normcase(os.path.normpath(CFG["mods_dir"])):
                    return self._send(400, {"error": "Это папка модов игры — для установки используйте «Установить»"})
                os.makedirs(dest, exist_ok=True)
                for m in b.get("mods", []):
                    j = new_job("download", m["name"], m.get("version"))
                    j["dest"] = dest
                    j["message"] = "В очереди (в папку)"
                return self._send(200, {"ok": True, "count": len(b.get("mods", []))})
                return self._send(200, {"ok": True})
            if p == "/api/enable":
                set_enabled(b.get("names", []), b.get("enabled", True))
                return self._send(200, {"ok": True})
            if p == "/api/delete":
                return self._send(200, {"removed": delete_mod(b["name"])})
            if p == "/api/apply_states":
                with lock:
                    states = read_mod_list()
                    for n, v in (b.get("states") or {}).items():
                        if n != "base":  # base всегда включён
                            states[n] = bool(v)
                    write_mod_list(states)
                    CFG.pop("active_pack", None)
                return self._send(200, {"ok": True})
            if p == "/api/jobs/clear":
                clear_finished_jobs()
                return self._send(200, {"ok": True})
            if p == "/api/jobs/cancel":
                cancel_jobs()
                return self._send(200, {"ok": True})
            if p == "/api/packs/save":
                pk = save_pack(b.get("name"), b.get("mods") or [], b.get("old_name"), b.get("description", ""))
                return self._send(200, pk)
            if p == "/api/packs/delete":
                delete_pack(b["name"])
                return self._send(200, {"ok": True})
            if p == "/api/packs/apply":
                apply_pack(b["name"])
                return self._send(200, {"ok": True})
            if p == "/api/packs/launch":
                return self._send(200, launch_pack(b["name"], b.get("download_missing", True)))
            if p == "/api/settings":
                if b.get("background") in ("off", "image", "live"):
                    CFG["background"] = b["background"]
                if (b.get("lang") in FACTORIO_LOCALE or b.get("lang") == "auto") and b["lang"] != CFG.get("lang"):
                    CFG["lang"] = b["lang"]
                    set_mod_language(effective_lang())
                if "sound" in b:
                    CFG["sound"] = bool(b["sound"])
                if "volume" in b:
                    CFG["volume"] = max(0, min(100, int(b["volume"])))
                for k in ("mods_dir", "data_dir", "game_dir", "keep_old_versions", "install_optional_deps"):
                    if k in b:
                        CFG[k] = b[k]
                if b.get("username") is not None and b.get("username") != CFG.get("username"):
                    CFG["username"] = b["username"]
                    CFG.pop("credentials_from_game", None)
                if b.get("token"):
                    CFG["token"] = b["token"].strip()
                    CFG.pop("credentials_from_game", None)
                if b.get("clear_token"):
                    CFG["token"] = ""
                    CFG.pop("credentials_from_game", None)
                if "factorio_versions" in b:
                    CFG["factorio_versions"] = [v.strip() for v in b["factorio_versions"] if v.strip()]
                load_credentials(CFG)
                save_config()
                return self._send(200, public_config())
            if p == "/api/detect":
                gd = b.get("game_dir") or None
                v, gd = detect_game_version(gd)
                if not gd:
                    v, gd = detect_game_version()
                data_dir = detect_data_dir(gd) if gd else None
                return self._send(200, {"version": v, "game_dir": gd, "data_dir": data_dir,
                                        "mods_dir": os.path.join(data_dir, "mods") if data_dir else None,
                                        "detect_log": DETECT_LOG})
            if p == "/api/browse":
                return self._send(200, {"path": pick_folder(b.get("initial") or "")})
            if p == "/api/portal/refresh":
                items = portal_list(force=True)
                return self._send(200, {"count": len(items)})
            if p == "/api/open":
                what = b.get("what")
                path = {"mods": CFG["mods_dir"], "game": CFG.get("game_dir") or "",
                        "data": CFG.get("data_dir") or DEFAULT_DATA_DIR}.get(what)
                if what == "url":
                    webbrowser.open(f"{PORTAL}/mod/{urllib.parse.quote(b['name'])}")
                elif what == "ext" and re.match(r"^https?://", b.get("url", "")):
                    webbrowser.open(b["url"])
                elif path and os.path.exists(path):
                    open_path(path)
                return self._send(200, {"ok": True})
            if p == "/api/launch":
                launch_game()
                return self._send(200, {"ok": True})
            if p == "/api/shutdown":
                self._send(200, {"ok": True})
                threading.Thread(target=lambda: (time.sleep(0.3), os._exit(0)), daemon=True).start()
                return
            return self._send(404, {"error": "not found"})
        except urllib.error.HTTPError as e:
            return self._send(502, {"error": f"Портал: {e.code} {e.reason}"})
        except Exception as e:
            traceback.print_exc()
            return self._send(500, {"error": str(e)})


def pick_folder(initial=""):
    """Системный диалог выбора папки."""
    code = ("import tkinter as t,tkinter.filedialog as f,sys;r=t.Tk();r.withdraw();"
            "r.attributes('-topmost',True);"
            "p=f.askdirectory(initialdir=sys.argv[1] or None,title='Выберите папку');"
            "sys.stdout.write(p or '')")
    try:
        out = subprocess.run([sys.executable, "-c", code, initial], capture_output=True,
                             text=True, encoding="utf-8", timeout=600).stdout.strip()
        return os.path.normpath(out) if out else ""
    except Exception:
        return ""


def find_app_browser():
    cands = [
        os.path.expandvars(r"%ProgramFiles(x86)%\Microsoft\Edge\Application\msedge.exe"),
        os.path.expandvars(r"%ProgramFiles%\Microsoft\Edge\Application\msedge.exe"),
        os.path.expandvars(r"%ProgramFiles%\Google\Chrome\Application\chrome.exe"),
        os.path.expandvars(r"%ProgramFiles(x86)%\Google\Chrome\Application\chrome.exe"),
        os.path.expandvars(r"%LocalAppData%\Google\Chrome\Application\chrome.exe"),
    ]
    for c in cands:
        if os.path.isfile(c):
            return c
    return None


def free_port(preferred=27420):
    for port in [preferred] + list(range(preferred + 1, preferred + 40)):
        with socket.socket() as s:
            try:
                s.bind(("127.0.0.1", port))
                return port
            except OSError:
                continue
    return 0


def _arg(name, default=None):
    if name in sys.argv:
        i = sys.argv.index(name)
        if i + 1 < len(sys.argv):
            return sys.argv[i + 1]
    return default


def _parent_watchdog(pid):
    """Серверный процесс: если окно (родитель) исчезло — завершаемся, чтобы не висеть в фоне."""
    try:
        import ctypes
        k32 = ctypes.windll.kernel32
        h = k32.OpenProcess(0x00100000, False, int(pid))  # SYNCHRONIZE
        if not h:
            return
        while True:
            if k32.WaitForSingleObject(h, 3000) == 0:  # процесс окна завершился
                os._exit(0)
    except Exception:
        traceback.print_exc()


def hard_exit(code=0):
    """Завершить процесс сразу. os._exit()/обычный выход выгружают DLL Chromium (QtWebEngine), и те падают
    с «Исключение Fail Fast». TerminateProcess завершает без выгрузки — всё нужное к этому моменту уже сохранено."""
    for s in (sys.stdout, sys.stderr):
        try:
            s.flush()
        except Exception:
            pass
    if os.name == "nt":
        import ctypes
        from ctypes import wintypes
        k = ctypes.windll.kernel32
        k.GetCurrentProcess.restype = wintypes.HANDLE  # без этого 64-битный дескриптор обрезается и вызов не срабатывает
        k.TerminateProcess.argtypes = (wintypes.HANDLE, wintypes.UINT)
        if not k.TerminateProcess(k.GetCurrentProcess(), code):
            print("TerminateProcess failed", ctypes.GetLastError(), flush=True)
    os._exit(code)


def run_app():
    """Обычный запуск: окно программы и сервер — в РАЗНЫХ процессах.
    Если держать их в одном, окно WebView2 перехватывает Python и сервер замирает — программа «зависает»."""
    port = free_port()
    cmd = ([sys.executable] if FROZEN else [sys.executable, os.path.abspath(__file__)]) + \
          ["--server", "--port", str(port), "--parent", str(os.getpid())]
    server = subprocess.Popen(cmd, cwd=APP_DIR, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    url = f"http://127.0.0.1:{port}/"
    for _ in range(150):  # ждём сервер до ~15 с
        try:
            with urllib.request.urlopen(url + "api/jobs", timeout=1):
                break
        except Exception:
            if server.poll() is not None:
                break
            time.sleep(0.1)
    def bye():
        server.kill()
        hard_exit()
    ok = run_window(url, bye)
    if ok:
        server.kill()
        os._exit(0)
    # окна нет (нет WebView2/pywebview) — открываем в браузере, сервер уже работает
    b = find_app_browser()
    if b:
        profile = os.path.join(APP_DIR, "cache", "browser-profile")
        subprocess.Popen([b, f"--app={url}", f"--user-data-dir={profile}", "--start-maximized", "--no-first-run"])
    else:
        webbrowser.open(url)
    server.wait()


def main():
    for s in (sys.stdout, sys.stderr):
        try:
            s.reconfigure(encoding="utf-8", errors="replace")
        except Exception:
            pass
    if "--uninstall" in sys.argv:
        return uninstall()
    if not any(a in sys.argv for a in ("--server", "--no-browser", "--browser")):
        return run_app()
    set_mod_language(effective_lang())
    _load_scan_cache()
    port = int(_arg("--port", 0)) or free_port()
    if _arg("--parent"):
        threading.Thread(target=_parent_watchdog, args=(_arg("--parent"),), daemon=True).start()
    srv =ThreadingHTTPServer(("127.0.0.1", port), Handler)
    port = srv.server_address[1]
    for _ in range(DOWNLOAD_WORKERS):
        threading.Thread(target=job_worker, daemon=True).start()
    url = f"http://127.0.0.1:{port}/"
    print(f"Factorio Mod Manager: {url}")

    if "--no-browser" in sys.argv or "--server" in sys.argv:  # только сервер (отдельный процесс)
        try:
            srv.serve_forever()
        except KeyboardInterrupt:
            pass
        return

    threading.Thread(target=srv.serve_forever, daemon=True).start()
    # запасной путь (--browser): открываем в браузере, сервер в этом же процессе
    b = find_app_browser()
    if b:
        profile = os.path.join(APP_DIR, "cache", "browser-profile")
        subprocess.Popen([b, f"--app={url}", f"--user-data-dir={profile}", "--start-maximized", "--no-first-run"])
    else:
        webbrowser.open(url)
    print("Закройте это окно или нажмите «Выход» в интерфейсе, чтобы выйти.")
    try:
        while True:
            time.sleep(3600)
    except KeyboardInterrupt:
        pass


UNINSTALL_KEY = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\FactorioModManager"


def _shell_folder(name, default):
    try:
        import winreg
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER,
                            r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders") as k:
            return os.path.expandvars(winreg.QueryValueEx(k, name)[0])
    except OSError:
        return default


def desktop_dir():
    return _shell_folder("Desktop", os.path.join(os.path.expanduser("~"), "Desktop"))


def start_menu_dir():
    return os.path.join(_shell_folder("Programs", os.path.join(os.environ.get("APPDATA", ""),
                                      "Microsoft", "Windows", "Start Menu", "Programs")))


def uninstall():
    """Удаление установленной программы (запускается из «Параметры → Приложения»)."""
    from PyQt6.QtWidgets import QApplication, QMessageBox
    app = QApplication(sys.argv[:1])
    ru = system_lang() in ("ru", "uk")
    Yes, No = QMessageBox.StandardButton.Yes, QMessageBox.StandardButton.No
    if QMessageBox.question(None, APP_NAME, "Удалить Factorio Mod Manager?" if ru else "Uninstall Factorio Mod Manager?",
                            Yes | No, No) != Yes:
        return
    drop_data = QMessageBox.question(
        None, APP_NAME,
        ("Удалить и настройки (токен factorio.com, модпаки, кэш)?\nСами моды Factorio не удаляются." if ru else
         "Also remove settings (factorio.com token, modpacks, cache)?\nYour Factorio mods are not touched."),
        Yes | No, No) == Yes
    subprocess.run(["taskkill", "/F", "/IM", "FactorioModManager.exe", "/FI", f"PID ne {os.getpid()}"],
                   capture_output=True, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    import winreg
    install_dir = ""
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, UNINSTALL_KEY) as k:
            install_dir = winreg.QueryValueEx(k, "InstallLocation")[0]
    except OSError:
        pass
    for lnk in (os.path.join(start_menu_dir(), APP_NAME + ".lnk"), os.path.join(desktop_dir(), APP_NAME + ".lnk")):
        try:
            os.remove(lnk)
        except OSError:
            pass
    try:
        winreg.DeleteKey(winreg.HKEY_CURRENT_USER, UNINSTALL_KEY)
    except OSError:
        pass
    data_dir = os.path.join(os.environ.get("APPDATA", ""), "FactorioModManager")
    if drop_data and os.path.isdir(data_dir):
        shutil.rmtree(data_dir, ignore_errors=True)
    QMessageBox.information(None, APP_NAME, "Программа удалена." if ru else "The program has been removed.")
    # сам себя exe удалить не может — папку программы удалит cmd через пару секунд после выхода.
    # Только если это и есть папка установки (не портативная копия с config.json рядом).
    same = install_dir and os.path.normcase(os.path.normpath(install_dir)) == os.path.normcase(os.path.normpath(EXE_DIR))
    portable = os.path.exists(os.path.join(EXE_DIR, "config.json")) or os.path.exists(os.path.join(EXE_DIR, "portable.txt"))
    if FROZEN and same and not portable and os.path.isfile(os.path.join(EXE_DIR, "FactorioModManager.exe")):
        # перед удалением ещё раз проверяем, что программу не поставили заново (иначе снесли бы новую установку)
        subprocess.Popen(f'cmd /c ping 127.0.0.1 -n 3 >nul & reg query "HKCU\\{UNINSTALL_KEY}" >nul 2>&1 || rmdir /s /q "{EXE_DIR}"',
                         creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0) | 0x00000008, close_fds=True)  # DETACHED
    os._exit(0)


def run_window(url, on_exit=None):
    """Окно программы на Qt (PyQt6 + QtWebEngine, тот же Chromium) — без рамки, без браузера.
    False — если Qt недоступен (тогда откроемся в браузере)."""
    try:
        from PyQt6.QtCore import Qt, QUrl, QObject, pyqtSlot, QFile, QIODevice
        from PyQt6.QtGui import QIcon, QColor
        from PyQt6.QtWidgets import QApplication, QMainWindow, QFileDialog
        from PyQt6.QtWebEngineWidgets import QWebEngineView
        from PyQt6.QtWebEngineCore import QWebEngineProfile, QWebEnginePage, QWebEngineScript
        from PyQt6.QtWebChannel import QWebChannel
    except ImportError:
        print("PyQt6 не установлен — открываю в браузере")
        return False

    app = QApplication(sys.argv[:1])
    app.setApplicationName("Factorio Mod Manager")
    win = QMainWindow()
    win.setWindowTitle("Factorio Mod Manager")
    win.setWindowFlags(Qt.WindowType.Window | Qt.WindowType.FramelessWindowHint)  # без системной рамки
    win.setMinimumSize(900, 600)
    for ico in (os.path.join(RES_DIR, "fmm.ico"), os.path.join(APP_DIR, "build_assets", "fmm.ico")):
        if os.path.isfile(ico):
            win.setWindowIcon(QIcon(ico))
            app.setWindowIcon(QIcon(ico))
            break

    # постоянный профиль: localStorage (позиция окна «Моды» и т. п.) сохраняется между запусками
    storage = os.path.join(APP_DIR, "cache", "qtweb")
    os.makedirs(storage, exist_ok=True)
    profile = QWebEngineProfile("fmm", win)
    profile.setPersistentStoragePath(storage)
    profile.setCachePath(os.path.join(storage, "cache"))
    view = QWebEngineView(win)
    page = QWebEnginePage(profile, view)
    page.setBackgroundColor(QColor("#1a1919"))
    view.setPage(page)
    win.setCentralWidget(view)

    state = {"max": True, "normal": None}

    from PyQt6.QtCore import QRect

    def work_rect():
        """Рабочая область без панели задач. Qt для окна без рамки отдаёт весь экран — спрашиваем Windows."""
        try:
            import ctypes
            from ctypes import wintypes
            r = wintypes.RECT()
            if ctypes.windll.user32.SystemParametersInfoW(0x0030, 0, ctypes.byref(r), 0):  # SPI_GETWORKAREA
                k = win.screen().devicePixelRatio() or 1  # физические пиксели → логические
                return QRect(int(r.left / k), int(r.top / k), int((r.right - r.left) / k), int((r.bottom - r.top) / k))
        except Exception:
            pass
        return win.screen().availableGeometry()

    def fill_work_area():  # «развёрнуто» = рабочая область без панели задач (окно без рамки иначе закрывает её)
        if win.isMaximized() or win.isMinimized():
            win.showNormal()
        win.setGeometry(work_rect())
        state["max"] = True

    class Bridge(QObject):
        """Кнопки окна из интерфейса: window.fmmWin.*"""
        @pyqtSlot()
        def minimize(self):
            win.showMinimized()

        @pyqtSlot()
        def toggleMaximize(self):
            if state["max"]:
                scr = work_rect()
                w, h = min(1280, scr.width() - 80), min(800, scr.height() - 60)
                win.setGeometry(state["normal"] or (scr.x() + (scr.width() - w) // 2), *( [] if state["normal"] else [scr.y() + (scr.height() - h) // 2, w, h]))
                state["max"] = False
            else:
                state["normal"] = win.geometry()
                fill_work_area()

        @pyqtSlot()
        def startMove(self):  # системное перетаскивание: прилипание к краям, другие мониторы
            if state["max"]:  # из «развёрнутого» сначала восстановить размер
                self.toggleMaximize()
            h = win.windowHandle()
            if h is not None:
                h.startSystemMove()

        @pyqtSlot()
        def close(self):
            app.quit()

        @pyqtSlot(str, str, result=str)
        def pickFolder(self, initial, title):
            path = QFileDialog.getExistingDirectory(win, title or "Select folder", initial or "")
            return os.path.normpath(path) if path else ""

    bridge = Bridge(win)
    channel = QWebChannel(page)
    channel.registerObject("fmm", bridge)
    page.setWebChannel(channel)

    # подключаем мост к странице: window.fmmWin + событие fmmready
    f = QFile(":/qtwebchannel/qwebchannel.js")
    if f.open(QIODevice.OpenModeFlag.ReadOnly):
        js = bytes(f.readAll()).decode("utf-8")
        f.close()
        js += ("\nnew QWebChannel(qt.webChannelTransport, function(ch){ window.fmmWin = ch.objects.fmm;"
               " window.dispatchEvent(new Event('fmmready')); });")
        script = QWebEngineScript()
        script.setName("fmm-bridge")
        script.setSourceCode(js)
        script.setInjectionPoint(QWebEngineScript.InjectionPoint.DocumentReady)
        script.setWorldId(QWebEngineScript.ScriptWorldId.MainWorld)
        script.setRunsOnSubFrames(False)
        page.scripts().insert(script)

    # ссылки «открыть в браузере» уходят через сервер (webbrowser), а новые окна внутри не открываем
    page.newWindowRequested.connect(lambda req: webbrowser.open(req.requestedUrl().toString()))

    view.load(QUrl(url))
    win.show()
    fill_work_area()
    win.raise_()
    win.activateWindow()
    app.exec()
    # Сразу завершаем процесс: любое разрушение QtWebEngine при выходе (сборщиком мусора, os._exit, выгрузкой DLL)
    # роняет Chromium с «Исключение Fail Fast».
    if on_exit:
        on_exit()  # выходим сразу, не давая сборщику мусора разрушать Qt дальше
    return True


if __name__ == "__main__":
    main()
