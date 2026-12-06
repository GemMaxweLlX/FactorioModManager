# Factorio Mod Manager

Менеджер модов для **Factorio**, работающий вне игры: включение и отключение модов, обновление, поиск и установка с портала [mods.factorio.com](https://mods.factorio.com), модпаки и запуск игры с ними. Интерфейс повторяет окно «Моды» из самой игры.

*English summary [below](#english).*

![Управление модами](docs/manage.png)

## Возможности

- **Управление** — список установленных модов как в игре: включение/отключение, «включить/отключить все» (базовый мод не выключается), сортировка по названию и по включённым, поиск. При включении мода автоматически включаются его обязательные зависимости.
- **Просмотр и установка** — поиск по порталу модов как в игре: категории, теги, фильтр по дополнению Space Age, сортировка, описание и список изменений. Установка мода вместе с зависимостями (с выбором, какие ставить) или скачивание в отдельную папку без установки — уже скачанные моды при этом копируются из папки модов, а не загружаются заново.
- **Обновления** — проверка всех модов разом и обновление выбранных; очередь идёт в порядке списка, у каждого мода виден прогресс.
- **Модпаки** — наборы модов: создать из включённых, применить, запустить Factorio с модпаком, импорт/экспорт.
- Сама находит папку игры и папку модов (Steam-библиотеки, `config-path.cfg`, `config.ini`), в том числе нестандартную.
- Окно без рамки с игровым фоном, шрифтами и звуками (берутся из установленной игры), перетаскиваемые окна.
- Языки: русский, English, українська, Deutsch, polski, español. По умолчанию — язык системы, если его нет — английский.

## Скриншоты

| Просмотр и установка | Обновления |
|---|---|
| ![Просмотр и установка](docs/browse.png) | ![Обновления](docs/updates.png) |
| **Модпаки** | **Настройки** |
| ![Модпаки](docs/packs.png) | ![Настройки](docs/settings.png) |

## Установка

Скачайте `FactorioModManager-Setup.exe` со страницы релизов и запустите. Права администратора не нужны: программа ставится в `%LOCALAPPDATA%\Programs\Factorio Mod Manager` (папку можно выбрать), создаёт ярлыки и появляется в «Параметры → Приложения», откуда её можно удалить.

Настройки, токен и модпаки хранятся в `%APPDATA%\FactorioModManager` и сохраняются при обновлении.

**Портативный режим:** если рядом с `FactorioModManager.exe` лежит `config.json` или пустой файл `portable.txt`, все данные хранятся в папке программы.

### Учётная запись factorio.com

Для скачивания модов с портала нужны имя пользователя и **токен** (не пароль). Если вы входили в аккаунт в игре, программа сама возьмёт их из `player-data.json`. Иначе — укажите в настройках; токен есть на [factorio.com/profile](https://factorio.com/profile). Токен хранится только на вашем компьютере и отправляется только на mods.factorio.com.

## Запуск из исходников

Нужен Python 3.9+ (Windows).

```powershell
py -3 -m pip install -r requirements.txt
py -3 app.py
```

Или просто `run.bat`. Без PyQt6 сервер всё равно работает (только стандартная библиотека Python), а интерфейс откроется в Edge/Chrome или браузере по умолчанию.

### Сборка `.exe` и установщика

```powershell
.\build.bat
```

Результат: `FactorioModManager.exe` + папка `_internal` (портативная версия) и `FactorioModManager-Setup.exe` (установщик).

## Как это устроено

| Файл | Что внутри |
|---|---|
| `app.py` | Локальный HTTP-сервер (сканирование модов, `mod-list.json`, портал, очередь загрузок, модпаки) и окно на Qt (PyQt6 + QtWebEngine). Окно и сервер работают в разных процессах. |
| `index.html` | Весь интерфейс — один файл HTML/CSS/JS. |
| `i18n/*.json` | Переводы интерфейса; собираются из `build_assets/i18n_table.py` скриптом `make_i18n.py`. |
| `build_assets/setup_app.py` | Установщик (tkinter), внутрь собирается `app.zip` с программой. |
| `build_assets/prune.py` | Убирает из сборки лишние модули Qt (с ~520 до ~340 МБ). |

Программа меняет только `mod-list.json` в папке модов (при первом изменении делается копия `mod-list.json.fmm-backup`) и добавляет/удаляет zip-файлы модов. Пока Factorio запущена, изменения вступят в силу после перезапуска игры.

## Графика и шрифты игры

Репозиторий **не содержит** файлов Factorio. Фон, шрифты (Lilittium, Titillium Web), иконки и звуки программа читает во время работы из **вашей установленной игры**. Если игра не найдена, используются стандартные шрифты и фон.

## Благодарности

Игровой вид интерфейса (фаски кнопок, панелей, вкладок, полей и чекбоксов чистым CSS) основан на рецептах из проекта [atyrode/factorio-gui-web-editor](https://github.com/atyrode/factorio-gui-web-editor).

## Лицензия

[GNU General Public License v3.0](LICENSE) (GPL-3.0-or-later).

Программу можно свободно использовать, изучать, изменять и распространять, но изменённые версии тоже должны распространяться под GPL-3.0 с открытым исходным кодом. Сборка `.exe` включает PyQt6 и Qt WebEngine, которые сами распространяются под GPL-3.0.

Factorio — товарный знак Wube Software. Этот проект не связан с Wube Software и не одобрен ею. Все игровые ресурсы принадлежат их правообладателям.

---

## English

**Factorio Mod Manager** is a standalone mod manager for Factorio with a UI modelled on the in-game Mods window. Enable/disable mods (required dependencies get enabled automatically), check and install updates, browse and install mods from mods.factorio.com with dependencies, build modpacks and launch the game with them. It auto-detects the game and mods folders, uses the game's own fonts, background and sounds at runtime (no game assets are shipped), and is translated into English, Russian, Ukrainian, German, Polish and Spanish.

- **Install:** run `FactorioModManager-Setup.exe` from Releases (no admin rights needed).
- **From source:** `py -3 -m pip install -r requirements.txt`, then `py -3 app.py`.
- **Build:** `build.bat` produces the portable build and the installer.
- Downloading from the portal needs your factorio.com username and token (taken from the game's `player-data.json` when available). The token stays on your computer.

The game-style CSS (bevelled buttons, panels, tabs, inputs, checkboxes) is based on recipes from [atyrode/factorio-gui-web-editor](https://github.com/atyrode/factorio-gui-web-editor).

Licensed under the [GNU GPL v3.0](LICENSE) (GPL-3.0-or-later). Factorio is a trademark of Wube Software; this project is not affiliated with or endorsed by Wube Software.
