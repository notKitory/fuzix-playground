# fuzix (CLI)

[English](./README.md) | [Русский](./README_RU.md)

`fuzix` — современная нативная консольная утилита и SDK для разработки, компиляции и тестирования приложений под операционную систему **FUZIX OS**.

CLI доступен для macOS Apple Silicon и Linux x86-64/ARM64. Стандартный SDK включает FCC для Z80 и 8080, GNU Make, заголовки и библиотеки FUZIX, `ucp` и образы для `cpmsim`. SDK для Motorola использует отдельный кросс-компилятор `m68k-elf-gcc`.

---

## 📦 Установка

Скачайте `fuzix-full-<хост>-<хэш>.tar.gz`, распакуйте в отдельный каталог и запустите `./fuzix`. В архиве находятся доступные ревизии SDK, готовые компиляторы, исходники SDK, эмуляторы и образы дисков. Для работы офлайн оставьте распакованные файлы рядом с утилитой. [macOS ARM64](https://github.com/notKitory/fuzix-sh/releases/tag/sdk-full-v1-darwin-arm64) · [Linux x86-64](https://github.com/notKitory/fuzix-sh/releases/tag/sdk-full-v1-linux-amd64) · [Linux ARM64](https://github.com/notKitory/fuzix-sh/releases/tag/sdk-full-v1-linux-arm64)

При установке только CLI первая команда, которой нужен SDK, скачивает тот же полный архив для вашего хоста и сохраняет его в `~/.fuzix/full-sdk`. Следующие команды используют кэш, в том числе офлайн. При подключении к сети CLI проверяет индекс обновлений. [Отдельный CLI](https://github.com/notKitory/fuzix-sh/releases/tag/prebuilt-latest)

### Из исходников

```bash
cargo install --path .
```

Для сборки CLI из исходников архив SDK не требуется.

---

## 🛠 Быстрый старт

### 1. Создание нового проекта
```bash
fuzix init --name my-app
```
Команда создаст `fuzix.toml` и шаблонный `hello.c` для Z80 и `cpmsim`. Для разработки под 68K Nano укажите `fuzix init --name my-app --cpu 68020`.

### 2. Сборка C-программы
```bash
fuzix build hello.c
```

### 3. Автоматизированное тестирование (Сборка + Инжект + Запуск)
```bash
fuzix test hello.c arg1 arg2
```

### 4. Интерактивная консоль (FUZIX Shell)
```bash
fuzix shell
```
На запрос `bootdev:` введите `0` для `cpmsim` или `1` для 68K Nano. Войдите как `root`. Для выхода нажмите `Ctrl-]` или введите `shutdown`.

---

## 📋 Список команд

| Команда | Описание |
| --- | --- |
| `fuzix init` | Инициализирует новый FUZIX-проект и создает `fuzix.toml`. |
| `fuzix build [source.c]` | Компилирует C-файл или запускает `make` в нативном FUZIX тулчейне. |
| `fuzix targets [--fuzix REV]` | Показывает платы и доступность SDK для выбранной ревизии FUZIX. |
| `fuzix test [source.c]` | Автоматически собирает C-файл, копирует его на диск и выполняет тест. |
| `fuzix run <cmd> [args...]` | Запускает команду внутри эмулятора FUZIX и возвращает вывод. |
| `fuzix shell` | Открывает интерактивную сессию терминала с эмулятором через PTY. |
| `fuzix disk cp <host> <fuzix>` | Записывает локальный файл на образ диска FUZIX (через `ucp`). |
| `fuzix disk ls [path]` | Просматривает файлы на диске FUZIX (по умолчанию `/bin`). |
| `fuzix emulators` | Выводит список поддерживаемых эмуляторов и плат из EmulatorKit. |

### SDK для разных версий FUZIX

```sh
fuzix targets --fuzix v0.4
fuzix build --fuzix v0.4 --platform z80pack hello.c
fuzix build --fuzix v0.4 --platform z80pack --make
```

Чтобы сохранить выбор, добавьте `platform = "z80pack"` и `fuzix = "v0.4"` в секцию `[target]`. Для точной ревизии укажите полный SHA коммита. `master` выбирает последний обработанный коммит основной ветки, а `latest` — последний доступный SDK для платы и хоста. CLI выводит SHA, использованный при сборке. Для Make передаются переменные `CC`, `FUZIX_CC`, `FUZIX_CPU` и `FUZIX_ROOT`.

Статус `bundled` означает, что есть готовый компилятор. Для `local` нужен совместимый компилятор в `PATH`. При `unavailable` команда показывает причину. С `--from-source` можно подготовить SDK локально. Для этого нужны Python 3.10+, Bash, GNU Make, системный C-компилятор и кросс-инструменты для нужной цели. Через `FUZIX_TOOLCHAIN_BIN` можно указать каталог с этими инструментами.

Исторические SDK для Z80 со статусом `local` используют SDCC. В их комплекты исходников входит библиотека Z80 для старого соглашения о вызовах. При сборке SDK из дерева upstream с современным SDCC укажите в `FUZIX_SDCC_LIBDIR` каталог с `z80.lib` для ABI 0.

Workflow добавляет в каталог все теги upstream. Теги с одним SHA используют один SDK. После первого снимка `master` SDK обновляется при изменении кода платформ, заголовков, рантаймов или правил сборки. Workflow записывает доступность каждой платы и включает опубликованные ревизии в полный пакет хоста. Для каталога форка укажите `FUZIX_SDK_REPO=owner/repo`. SDK с выбором версии предназначены для компиляции приложений. Команда `fuzix test` использует фиксированные образы эмуляторов. [Workflow сборки и публикации](.github/workflows/prebuilt.yml)

Каждый хост публикуется независимо. Параллельная сборка на Linux компилирует CLI для macOS ARM64 и добавляет его в архив с последними опубликованными SDK и эмуляторами Mac. Нативное задание macOS продолжает собирать и проверять эти компоненты. CLI выбирает архив с более свежими SDK, а при равных ревизии SDK и номере прогона предпочитает нативный. [Резервный пакет для Mac](https://github.com/notKitory/fuzix-sh/releases/tag/sdk-full-v1-darwin-arm64-cross)

---

## ⚙️ Конфигурация (`fuzix.toml`)

Все настройки проекта хранятся в файле `fuzix.toml` в корне:

```toml
[project]
name = "my-app"
version = "0.1.0"
source = "hello.c"

[target]
cpu = "z80"
emulator = "cpmsim"
timeout = 45

[disk]
boot_image = ".fuzix/images/boot.dsk"
# root_image = ".fuzix/images/cpmsim-root.dsk"  # необязательное переопределение

[emulators]
repo = "notKitory/fuzix-sh"
release = "latest"
```

`[emulators]` задаёт источник пакетов эмуляторов. В старых проектах CLI также распознаёт прежнее имя секции `[toolchain]`.

---

## Поддержка эмуляторов и целей

| Цель | Доступный сценарий |
| --- | --- |
| `z80` / `cpmsim` | Цель по умолчанию. Сборка C-программ через FCC, копирование в образ и запуск. |
| `8080` / `cpmsim` | Сборка и запуск программ с набором команд Intel 8080. |
| `68000`, `68010`, `68020` / `68knano` | Сборка через SDK для Motorola, копирование в первый раздел образа и запуск. В `shell` введите `1` на запрос `bootdev:`. |
| `v68` | `fuzix run` автоматически загружает комплектный образ FUZIX 0.1 и запускает команды из него. В `shell` введите `b` на запрос `>` и `2` на `bootdev:`. Для этого образа нужны программы, собранные под его исходный ABI. |
| `tiny68k` | `fuzix run` и `fuzix test` автоматически загружают IDE-образ FUZIX 0.4. В `shell` введите `1` на `bootdev:` и нажмите Enter, чтобы оставить дату и время по умолчанию. |
| `rc2014`, `rcbus-z80`, `rcbus-z180` | FUZIX 0.4 на Easy-Z80, RCBus Z80 с Zilog KIO и SC126 соответственно. `run` и `test` выбирают диск `2` в RomWBW и раздел `1` на `bootdev:`. Все три используют SDK для Z80. |
| `rcbus-6502` | FUZIX 0.4 на RCBus 6502. `test` использует версионный SDK для `rcbus-6502` и требует cc65 в `PATH`. |
| `mini68k` | FUZIX 0.4 с IDE-образа Mini68K. Укажите `rom = "/путь/к/mini10.3.bin"` в `[emulators]`, чтобы использовать свой BIOS 10.3. |
| `swt6809`, `altair8080` | Справочные записи. В релизе отсутствуют совместимые образы FUZIX для этих машин. |

BIOS для Mini68K скачивается отдельно. [Mini68K BIOS 10.3](https://github.com/danwerner21/mini68k/blob/f5c4838cd95953ff51d5a3336f2595e4035fd87a/bios/bios-10.3/mini10.3.bin)

`fuzix run` и `fuzix test` возвращают код завершения гостевой команды. Флаги CLI указывайте перед гостевой командой или путём к исходнику.

---

## 🤝 Разработка

Будем рады вашим предложениям и Pull Request'ам в [GitHub репозитории](https://github.com/notKitory/fuzix-sh)!
