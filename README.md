# Factorio Mod Manager

Менеджер модов для **Factorio**, работающий вне игры: включение и отключение модов, обновление, поиск и установка с портала [mods.factorio.com](https://mods.factorio.com), модпаки, несколько версий игры на одном компьютере и запуск игры с нужным набором модов. Интерфейс повторяет окно «Моды» из самой игры.

*English summary [below](#english).*

![Управление модами](docs/manage.png)

## Возможности

- **Управление** — список установленных модов как в игре: включение и отключение, «включить/отключить все», сортировка, поиск. При включении мода автоматически включаются его обязательные зависимости. Базовый мод (`base`) всегда включён.
- **Просмотр и установка** — поиск по порталу как в игре: категории, теги, Space Age, сортировка, описание и список изменений. Установка вместе с зависимостями (с выбором, какие ставить) или скачивание в отдельную папку без установки.
- **Обновления** — проверка всех модов разом и обновление выбранных. Загружаются три мода одновременно, а версии всей очереди запрашиваются у портала одним запросом.
- **Модпаки как в Factorio** — модпак — это обычный мод `имя_версия.zip` без кода: только `info.json` со списком зависимостей и иконка. Игра понимает его сама: его можно положить в папку модов, отдать другу или выложить на портал. Подробнее — [ниже](#модпаки).
- **Несколько версий Factorio** — программа находит все установки игры (например, 2.0 из Steam и портативную 1.1) и переключается между ними в один клик: «Factorio 2.0 (Steam) ▾» в шапке окна.
- Сама находит игру и папку модов. Где именно ищет — в разделе [«Игра не нашлась?»](#игра-не-нашлась).
- Окно без рамки с игровым фоном, шрифтами и звуками (берутся из установленной игры).
- Языки: русский, English, українська, Deutsch, polski, español. По умолчанию — язык системы, а если его нет — английский.

## Скриншоты

| Просмотр и установка | Обновления |
|---|---|
| ![Просмотр и установка](docs/browse.png) | ![Обновления](docs/updates.png) |
| **Модпаки** | **Настройки** |
| ![Модпаки](docs/packs.png) | ![Настройки](docs/settings.png) |

## Какие системы поддерживаются

| Система | Состояние |
|---|---|
| **Windows 10 и 11** | Основная платформа, проверено. Окно — системный Microsoft Edge WebView2 (он уже есть в Windows 10 и 11). |
| **Linux** | Код готов (пути `~/.factorio`, Steam и Flatpak-Steam, `~/.config`), но сборка ещё **не проверялась**. Окно — WebKitGTK. |
| **macOS 10.15+** | Код готов (`factorio.app`, Steam в `~/Library/Application Support/Steam`), сборка проверяется в GitHub Actions, но на Mac программа ещё **не запускалась**. Одна сборка для Apple Silicon и Intel. Окно — системный WKWebView. |

**macOS:** программа не подписана сертификатом Apple, поэтому при первом запуске macOS скажет, что не может проверить разработчика. Откройте её правым щелчком → «Открыть» (или «Системные настройки» → «Конфиденциальность и безопасность» → «Всё равно открыть»).

Если WebView2 удалён из системы, программа откроется в браузере и подскажет, где взять [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/).

## Установка

Скачайте `Factorio Mod Manager_x.y.z_x64-setup.exe` со страницы релизов и запустите. Права администратора не нужны: программа ставится только для текущего пользователя, создаёт ярлык и появляется в «Параметры → Приложения», откуда её можно удалить.

Настройки, токен, список установок и кэш хранятся в `%APPDATA%\FactorioModManager` (в Linux — `~/.config/FactorioModManager`, в macOS — `~/Library/Application Support/FactorioModManager`) и сохраняются при обновлении. Формат `config.json` тот же, что у прежней версии на Python, поэтому настройки переносятся сами.

**Обновление со старой версии (Python + Qt):** установщик сам удалит её файлы, ярлыки и запись в «Приложениях». Настройки, токен и модпаки остаются, а старые модпаки можно превратить в архивы одной кнопкой во вкладке «Модпаки».

**Портативный режим:** если рядом с `FactorioModManager.exe` лежит `config.json` или пустой файл `portable.txt`, все данные хранятся в папке программы.

### Учётная запись factorio.com

Для скачивания модов нужны имя пользователя и **токен** (не пароль). Если вы входили в аккаунт в игре, программа сама возьмёт их из `player-data.json`. Иначе укажите их в настройках; токен есть на [factorio.com/profile](https://factorio.com/profile). Токен хранится только на вашем компьютере и отправляется только на mods.factorio.com.

Если портал отвечает «логин или токен недействителен (403)» — токен устарел: возьмите новый на factorio.com/profile и вставьте его в «Настройках».

## Игра не нашлась?

Программа ищет папку игры в таком порядке:

1. **Запущенная игра** — путь берётся из процесса `factorio.exe` (в Linux и macOS — `factorio`). Самый надёжный способ: запустите игру и откройте программу.
2. **Steam** — путь к Steam берётся из реестра (`HKCU\Software\Valve\Steam` → `SteamPath`, `HKLM\...\Valve\Steam` → `InstallPath`), затем читаются все библиотеки из `steamapps\libraryfolders.vdf`. Поэтому Steam на любом диске находится сам. В Linux — `~/.steam/steam`, `~/.local/share/Steam` и Flatpak; в macOS — `~/Library/Application Support/Steam`.
3. **Версии не из Steam** (factorio.com, GOG) — по записям об установленных программах в реестре (`...\CurrentVersion\Uninstall`).
4. **Стандартные папки** — `C:\Program Files\Factorio`, `D:\SteamLibrary\...` и т. п. В macOS — `/Applications/factorio.app`.

Папка игры — та, где лежат `bin\x64\factorio.exe` и `data\base\info.json`. В macOS это `factorio.app/Contents` (там `MacOS/factorio` и `data`). Папку модов программа определяет по `config-path.cfg` и `config.ini` игры, обычно это `%APPDATA%\Factorio\mods`.

**Что делать, если не нашлась:**

- При первом запуске откроется окно «Игра не найдена»: нажмите «Обзор» и укажите папку игры. В этом же окне есть список «Где искали» — по нему видно, чего не хватило.
- Или откройте «Настройки» → «Папка игры» → «Обзор» / «Найти».
- Моды из папки модов работают и без папки игры. Папка игры нужна для кнопки «Запустить», встроенных модов (Space Age и др.), картинок и звуков.
- Если не помогло — пришлите `fmm.log` из папки настроек (`%APPDATA%\FactorioModManager`): там записано, где программа искала игру.

## Несколько версий Factorio

Щелчок по «Factorio 2.0 (…) ▾» в шапке окна открывает список установок: выбрать, переименовать, убрать из списка (файлы не удаляются), добавить установку вручную.

- При переключении меняются список модов, фильтр портала, проверка обновлений и кнопка «Запустить».
- Загрузки помнят свою установку: мод, поставленный в очередь для 1.1, попадёт в папку модов 1.1, даже если вы уже переключились на 2.0.
- Если такой же zip мода уже есть у другой установки, он копируется, а не скачивается заново.
- **У каждой версии должна быть своя папка модов.** По умолчанию все версии пишут в общую `%APPDATA%\Factorio` и мешают друг другу — программа об этом предупредит. Версию с factorio.com можно сделать портативной: в `config-path.cfg` рядом с игрой — `use-system-read-write-data-directories=false`, тогда моды лежат внутри папки игры.

## Модпаки

Модпак — обычный мод Factorio без кода:

```
my-pack_1.0.0.zip
└── my-pack_1.0.0/
    ├── info.json        ← название, автор, версия Factorio, зависимости
    └── thumbnail.png    ← иконка
```

- **Создать из включённых** — форма с названием, внутренним именем (латиницей, подставляется само), описанием, версией Factorio и иконкой (любая картинка обрезается до 144×144, можно взять иконку мода). Для каждого мода выбирается вид зависимости (обязательная, `?` необязательная, `(?)` скрытая) и версия (не ниже, ровно, любая). Встроенные дополнения тоже записываются — так видно, нужен ли паку DLC.
- **Автор** пака — `ник, FactorioModManager`. Ник — ваш: из «Настроек» → «Ник автора модпаков», а если его нет — имя пользователя factorio.com.
- **Изменить** — версия пака растёт (`1.0.0` → `1.0.1`), старый архив удаляется.
- **Применить** — включает пак и всё, что ему нужно (с вложенными зависимостями), остальное выключает и предлагает скачать недостающее.
- **Запустить** — сам выбирает установку игры нужной версии, применяет пак, докачивает недостающее и запускает игру.
- **Импорт zip** — пак (свой, чужой или с портала) кладётся в папку модов установки подходящей версии. **Сохранить как…** — копия архива, чтобы отдать другу.
- Старые модпаки (из прежней версии программы) показываются с пометкой «старый формат» и превращаются в архивы одной кнопкой.

## Сборка из исходников

Программа написана на **Rust** с [Tauri 2](https://tauri.app): локальный HTTP-сервер (моды, `mod-list.json`, портал, очередь загрузок, модпаки) и окно на системном WebView. Интерфейс — один `index.html`, он и переводы вшиваются в exe. Размер release-сборки — около 6–7 МБ.

### Windows

Нужны:
- [Rust](https://rustup.rs) (stable);
- компилятор C и `windres` — либо **Visual Studio Build Tools** (C++) для `x86_64-pc-windows-msvc`, либо **MinGW-w64** (например, [WinLibs](https://winlibs.com)) в `PATH` для `x86_64-pc-windows-gnu`.

```powershell
.\build.ps1            # release-exe: src-tauri\target\release\FactorioModManager.exe
.\build.ps1 -Installer # и установщик: src-tauri\target\release\bundle\nsis\*-setup.exe
```

Для установщика нужен Tauri CLI: `cargo install tauri-cli --version "^2" --locked`. NSIS он скачает сам.

Для отладки без окна: `FactorioModManager.exe --server` (только сервер, адрес в консоли) или `--browser` (открыть в браузере). Переменная `FMM_APP_DIR` задаёт отдельную папку настроек — удобно, чтобы не трогать свои.

### macOS (не проверялось)

Нужны Xcode Command Line Tools (`xcode-select --install`) и Rust. Универсальная сборка для Apple Silicon и Intel:

```bash
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo install tauri-cli --version "^2" --locked
cd src-tauri && cargo tauri build --target universal-apple-darwin --bundles app,dmg
```

### Linux (не проверялось)

```bash
sudo apt install libwebkit2gtk-4.1-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev
cd src-tauri && cargo build --release
```

## Как это устроено

| Путь | Что внутри |
|---|---|
| `src-tauri/src/main.rs` | Запуск: сервер, окно Tauri, запасной вариант через браузер, журнал `fmm.log`. |
| `src-tauri/src/detect.rs` | Поиск игры и всех её установок. |
| `src-tauri/src/installs.rs` | Несколько установок Factorio. |
| `src-tauri/src/mods.rs` | Сканирование модов, локализация названий, `mod-list.json`. |
| `src-tauri/src/portal.rs` | mods.factorio.com: поиск, карточки, обновления, дерево зависимостей. |
| `src-tauri/src/jobs.rs` | Очередь загрузок. |
| `src-tauri/src/packs.rs` | Модпаки-архивы и запуск игры. |
| `src-tauri/src/server.rs` | HTTP API для интерфейса. |
| `src-tauri/windows/hooks.nsh` | Установщик: удаление старой версии на Python при обновлении. |
| `build.ps1` | Сборка exe и установщика. |
| `index.html` | Весь интерфейс — один файл HTML/CSS/JS. |
| `i18n/*.json` | Переводы; собираются из `build_assets/i18n_table.py` скриптом `make_i18n.py`. |

Программа меняет только `mod-list.json` в папке модов (при первом изменении делается копия `mod-list.json.fmm-backup`) и добавляет или удаляет zip-файлы модов. Пока Factorio запущена, изменения вступят в силу после перезапуска игры.

## Графика и шрифты игры

Репозиторий **не содержит** файлов Factorio. Фон, шрифты (Lilittium, Titillium Web), иконки и звуки программа читает во время работы из **вашей установленной игры**. Если игра не найдена, используются стандартные шрифты и фон.

## Благодарности

Игровой вид интерфейса (фаски кнопок, панелей, вкладок, полей и чекбоксов чистым CSS) основан на рецептах из проекта [atyrode/factorio-gui-web-editor](https://github.com/atyrode/factorio-gui-web-editor).

## Лицензия

[GNU General Public License v3.0](LICENSE) (GPL-3.0-or-later).

Программу можно свободно использовать, изучать, изменять и распространять, но изменённые версии тоже должны распространяться под GPL-3.0 с открытым исходным кодом.

Factorio — товарный знак Wube Software. Этот проект не связан с Wube Software и не одобрен ею. Все игровые ресурсы принадлежат их правообладателям.

---

## English

**Factorio Mod Manager** is a standalone mod manager for Factorio with a UI modelled on the in-game Mods window. Enable/disable mods (required dependencies get enabled automatically, `base` always stays on), check and install updates (three downloads at once), browse and install mods from mods.factorio.com with dependencies, and launch the game with the right set of mods. It finds every Factorio install on the computer (e.g. Steam 2.0 and a portable 1.1) and switches between them in one click. Modpacks are real Factorio mods — `name_version.zip` with only `info.json` and an icon — so the game understands them and they can be shared or uploaded to the portal; the author field is `<your nickname>, FactorioModManager`. The game's fonts, background and sounds are used at runtime (no game assets are shipped). Translated into English, Russian, Ukrainian, German, Polish and Spanish.

- **Platforms:** Windows 10/11 (WebView2). Linux (WebKitGTK) and macOS 10.15+ (WKWebView, universal Apple Silicon + Intel) are built in GitHub Actions but not tested on real machines yet. The macOS app is not signed by Apple: open it with right-click → Open the first time.
- **Install:** run the `*-setup.exe` from Releases (per-user, no admin rights).
- **Game not found?** The app looks at the running `factorio.exe`, Steam libraries (Steam path from the registry), the Uninstall registry keys (factorio.com, GOG) and common folders. If that fails, pick the folder in the "Game not found" dialog or in Settings; `fmm.log` in `%APPDATA%\FactorioModManager` lists where it looked.
- **Build:** Rust + Tauri 2. `.\build.ps1` builds the exe, `.\build.ps1 -Installer` the NSIS installer (needs `cargo install tauri-cli`). See the Russian section above for toolchain details.
- Downloading from the portal needs your factorio.com username and token (taken from the game's `player-data.json` when available). The token stays on your computer.

The game-style CSS (bevelled buttons, panels, tabs, inputs, checkboxes) is based on recipes from [atyrode/factorio-gui-web-editor](https://github.com/atyrode/factorio-gui-web-editor).

Licensed under the [GNU GPL v3.0](LICENSE) (GPL-3.0-or-later). Factorio is a trademark of Wube Software; this project is not affiliated with or endorsed by Wube Software.
