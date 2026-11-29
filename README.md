# fuzix (CLI)

[English](./README.md) | [Русский](./README_RU.md)

`fuzix` is a modern, native CLI developer tool and SDK for developing, compiling, and testing applications for **FUZIX OS**.

The CLI is available for macOS Apple Silicon and Linux x86-64/ARM64. The SDK includes FCC, GNU Make, FUZIX headers and libraries, `ucp`, and the default 8080 disk images.

---

## 📦 Installation

Download `fuzix-cli-<platform>.tar.gz` and unpack the `fuzix` binary into a directory on `PATH`. The installed CLI needs no Docker, Rust, or host C compiler. [GitHub Releases](https://github.com/notKitory/fuzix-sh/releases/tag/prebuilt-latest)

On the first `build`, `disk`, or `test`, the `fuzix` binary downloads `fuzix-sdk-<platform>.tar.gz` from the `prebuilt-latest` release and extracts it into `~/.fuzix/sdk-packages`. `run` and `shell` also fetch the SDK if they need the default `cpmsim` disk images. The selected emulator is downloaded separately on first launch. Commands can run offline once the required packages are cached.

### From source

```bash
cargo install --path .
```

Building the CLI from source does not require the SDK archive.

---

## 🛠 Quickstart

### 1. Initialize a new project
```bash
fuzix init --name my-app
```
This generates `fuzix.toml` and a template `hello.c`.

### 2. Build C source
```bash
fuzix build hello.c
```

### 3. Automated Testing (Build + Disk Inject + Run)
```bash
fuzix test hello.c arg1 arg2
```

### 4. Interactive Console (FUZIX Shell)
```bash
fuzix shell
```
For the default image, enter `0` at `bootdev:` and log in as `root`. Press `Ctrl-]` or type `shutdown` to exit the emulator.

---

## 📋 Commands

| Command | Description |
| --- | --- |
| `fuzix init` | Initializes a new FUZIX project and creates `fuzix.toml`. |
| `fuzix build [source.c]` | Compiles a C source file or invokes `make` with native FUZIX toolchain. |
| `fuzix test [source.c]` | Automatically compiles, injects binary into disk image, and runs test. |
| `fuzix run <cmd> [args...]` | Runs a command inside the FUZIX emulator and captures output. |
| `fuzix shell` | Opens an interactive PTY terminal session with the emulator. |
| `fuzix disk cp <host> <fuzix>` | Injects a host file into the FUZIX root disk image (via `ucp`). |
| `fuzix disk ls [path]` | Lists files on the FUZIX disk image (default: `/bin`). |
| `fuzix emulators` | Lists supported emulators and boards from EmulatorKit. |

---

## ⚙️ Configuration (`fuzix.toml`)

Project configuration is stored in `fuzix.toml`:

```toml
[project]
name = "my-app"
version = "0.1.0"
source = "hello.c"

[target]
cpu = "8080"
emulator = "cpmsim"
timeout = 45

[disk]
boot_image = ".fuzix/images/boot.dsk"
# root_image = ".fuzix/images/cpmsim-root.dsk"  # optional override

[emulators]
repo = "notKitory/fuzix-sh"
release = "latest"
```

`[emulators]` selects the emulator package source. Existing projects can keep the old `[toolchain]` section name.

---

## Emulator and target support

| Target | Available workflow |
| --- | --- |
| `8080` / `cpmsim` | Default SDK target. Build C programs, list and copy files on the image, run programs, or open an interactive shell. |
| `68000` / `68knano` | Run commands already present in the guest or open an interactive shell when the emulator is included. At `bootdev:` in an interactive session, enter `1`. The IDE image requires different disk tools, and the bundle has no 68000 C runtime. |
| `v68` | Experimental. The bundled image boots interactively with `b` at `>` and `2` at `bootdev:`. Automated execution remains incomplete. |
| `tiny68k` | Experimental. The boot and development workflow is unverified. |
| Other EmulatorKit targets | Listed for reference. The prebuilt release does not include their emulators or images. |

`fuzix run` and `fuzix test` return the guest command's exit status. Put CLI options before the guest command or source path.

---

## 🤝 Contributing

Contributions and Pull Requests are welcome on [GitHub](https://github.com/notKitory/fuzix-sh)!
