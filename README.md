# fuzix (CLI)

[English](./README.md) | [Русский](./README_RU.md)

`fuzix` is a modern, native CLI developer tool and SDK for developing, compiling, and testing applications for **FUZIX OS**.

The CLI is available for macOS Apple Silicon and Linux x86-64/ARM64. The standard SDK includes FCC for Z80 and 8080, GNU Make, FUZIX headers and libraries, `ucp`, and the `cpmsim` disk images. The Motorola SDK uses a separate `m68k-elf-gcc` toolchain.

---

## 📦 Installation

Download `fuzix-cli-<platform>.tar.gz` and unpack the `fuzix` binary into a directory on `PATH`. The installed CLI needs no Docker, Rust, or host C compiler. [GitHub Releases](https://github.com/notKitory/fuzix-sh/releases/tag/prebuilt-latest)

The CLI downloads SDK packages on demand from the `prebuilt-latest` release and caches them under `~/.fuzix/sdk-packages`. `fuzix-sdk-<platform>.tar.gz` supplies FCC, GNU Make and the disk tools. `fuzix-sdk-m68k-<platform>.tar.gz` supplies GCC, binutils and the FUZIX libraries for Motorola 68k. The selected emulator is downloaded separately on first launch. Commands can run offline once the required packages are cached.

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
This generates `fuzix.toml` and a template `hello.c` for Z80 and `cpmsim`. To develop on 68K Nano, use `fuzix init --name my-app --cpu 68020` instead.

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
Enter `0` at `bootdev:` for `cpmsim`, or `1` for 68K Nano. Log in as `root`. Press `Ctrl-]` or type `shutdown` to exit the emulator.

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
cpu = "z80"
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
| `z80` / `cpmsim` | Default target. Build C programs with FCC, copy them to the image, and run them. |
| `8080` / `cpmsim` | Build and run programs using the Intel 8080 instruction set. |
| `68000`, `68010`, `68020` / `68knano` | Build with the Motorola SDK, copy files to the first partition, and run programs. At `bootdev:`, enter `1`. |
| `v68` | Experimental. The bundled image boots interactively with `b` at `>` and `2` at `bootdev:`. Automated execution remains incomplete. |
| `tiny68k` | Experimental. The boot and development workflow is unverified. |
| Other EmulatorKit targets | Listed for reference. The prebuilt release does not include their emulators or images. |

`fuzix run` and `fuzix test` return the guest command's exit status. Put CLI options before the guest command or source path.

---

## 🤝 Contributing

Contributions and Pull Requests are welcome on [GitHub](https://github.com/notKitory/fuzix-sh)!
