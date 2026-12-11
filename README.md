# fuzix (CLI)

[English](./README.md) | [Русский](./README_RU.md)

`fuzix` is a modern, native CLI developer tool and SDK for developing, compiling, and testing applications for **FUZIX OS**.

The CLI is available for macOS Apple Silicon and Linux x86-64/ARM64. The standard SDK includes FCC for Z80 and 8080, GNU Make, FUZIX headers and libraries, `ucp`, and the `cpmsim` disk images. The Motorola SDK uses a separate `m68k-elf-gcc` toolchain.

---

## 📦 Installation

Download `fuzix-full-<host>-<digest>.tar.gz`, extract it into a directory and run the included `./fuzix`. The archive includes the available SDK revisions, bundled compilers, source kits, emulators and disk images. Keep the extracted files beside the executable for offline use. [macOS ARM64](https://github.com/notKitory/fuzix-sh/releases/tag/sdk-full-v1-darwin-arm64) · [Linux x86-64](https://github.com/notKitory/fuzix-sh/releases/tag/sdk-full-v1-linux-amd64) · [Linux ARM64](https://github.com/notKitory/fuzix-sh/releases/tag/sdk-full-v1-linux-arm64)

If you install just the CLI, the first command that needs the SDK downloads the same full archive for your host and stores it under `~/.fuzix/full-sdk`. The CLI reuses the cache offline and checks the package index for updates. [Standalone CLI](https://github.com/notKitory/fuzix-sh/releases/tag/prebuilt-latest)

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
| `fuzix targets [--fuzix REV]` | Lists boards and SDK availability for a FUZIX revision. |
| `fuzix test [source.c]` | Automatically compiles, injects binary into disk image, and runs test. |
| `fuzix run <cmd> [args...]` | Runs a command inside the FUZIX emulator and captures output. |
| `fuzix shell` | Opens an interactive PTY terminal session with the emulator. |
| `fuzix disk cp <host> <fuzix>` | Injects a host file into the FUZIX root disk image (via `ucp`). |
| `fuzix disk ls [path]` | Lists files on the FUZIX disk image (default: `/bin`). |
| `fuzix emulators` | Lists supported emulators and boards from EmulatorKit. |

### Versioned SDKs

```sh
fuzix targets --fuzix v0.4
fuzix build --fuzix v0.4 --platform z80pack hello.c
fuzix build --fuzix v0.4 --platform z80pack --make
```

Set `platform = "z80pack"` and `fuzix = "v0.4"` under `[target]` to save this selection. Use a full FUZIX commit hash for an exact revision. `master` selects the most recent catalogued mainline commit and `latest` selects the most recent available SDK for the board and host. The CLI prints the commit it used. The Make path supplies `CC`, `FUZIX_CC`, `FUZIX_CPU` and `FUZIX_ROOT`.

`bundled` means a prebuilt compiler is included, `local` means a compatible compiler must be on `PATH`, and `unavailable` includes the build failure or missing upstream recipe. Use `--from-source` to prepare the SDK on your machine with Python 3.10+, Bash, GNU Make, a host C compiler and the required cross-tools. Set `FUZIX_TOOLCHAIN_BIN` to use a specific tools directory.

Historical Z80 SDKs marked `local` use SDCC. Their source kits include the Z80 library for the historical calling convention. When preparing a kit from an upstream checkout with a current SDCC, set `FUZIX_SDCC_LIBDIR` to the directory containing an ABI 0 `z80.lib`.

The workflow indexes every upstream tag and builds once per commit when tags share a SHA. After the initial `master` snapshot, it updates the SDK for commits that change platform code, headers, runtimes or build rules. It records availability for each board and host and includes the published revisions in each host's complete package. `FUZIX_SDK_REPO=owner/repo` selects the registry of a fork. Versioned SDKs compile applications. `fuzix test` uses the fixed emulator images. [SDK and package workflow](.github/workflows/prebuilt.yml)

Each host is published independently. A parallel Linux job cross-compiles the macOS ARM64 CLI and bundles it with the latest published Mac SDKs and emulators. The native macOS job builds and verifies those components. The CLI selects the archive with the newer SDK catalog and prefers the native archive when catalog and run number match. [macOS fallback package](https://github.com/notKitory/fuzix-sh/releases/tag/sdk-full-v1-darwin-arm64-cross)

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
| `68000`, `68010`, `68020` / `68knano` | Build with the Motorola SDK, copy files to the first partition, and run programs. In `shell`, enter `1` at `bootdev:`. |
| `v68` | `fuzix run` boots the bundled FUZIX 0.1 image and runs its existing commands. In `shell`, enter `b` at `>` and `2` at `bootdev:`. The bundled image requires programs built for its original ABI. |
| `tiny68k` | `fuzix run` and `fuzix test` boot the FUZIX 0.4 IDE image automatically. In `shell`, enter `1` at `bootdev:` and press Enter to keep the default date and time. |
| `rc2014`, `rcbus-z80`, `rcbus-z180` | FUZIX 0.4 on Easy-Z80, RCBus Z80 with Zilog KIO, and SC126, respectively. `run` and `test` select disk `2` in RomWBW and partition `1` at `bootdev:`. Programs use the Z80 SDK on all three. |
| `rcbus-6502` | FUZIX 0.4 on RCBus 6502. `test` selects the versioned SDK for `rcbus-6502` and requires cc65 on `PATH`. |
| `mini68k` | FUZIX 0.4 from the Mini68K IDE image. Set `rom = "/path/to/mini10.3.bin"` in `[emulators]` to use your BIOS 10.3. |
| `swt6809`, `altair8080` | Listed for reference. The prebuilt release has no compatible FUZIX images for these machines. |

Get the BIOS separately for Mini68K. [Mini68K BIOS 10.3](https://github.com/danwerner21/mini68k/blob/f5c4838cd95953ff51d5a3336f2595e4035fd87a/bios/bios-10.3/mini10.3.bin)

`fuzix run` and `fuzix test` return the guest command's exit status. Put CLI options before the guest command or source path.

---

## 🤝 Contributing

Contributions and Pull Requests are welcome on [GitHub](https://github.com/notKitory/fuzix-sh)!
