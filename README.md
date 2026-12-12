# fuzix (CLI)

[English](./README.md) | [Русский](./README_RU.md)

`fuzix` is a modern, native CLI developer tool and SDK for developing, compiling, and testing applications for **FUZIX OS**.

The CLI is available for macOS Apple Silicon and Linux x86-64/ARM64. The standard SDK includes FCC for Z80 and 8080, GNU Make, FUZIX headers and libraries, `ucp`, and the `cpmsim` disk images. The Motorola SDK uses a separate `m68k-elf-gcc` toolchain.

---

## 📦 Installation

For offline use, download the main archive and every SDK archive linked in the same release description. Extract all of them into one directory and run the included `./fuzix`. The archives together contain every published revision for the host, source kits, bundled cross-tools, emulators and disk images. Where a board needs a locally installed compiler, install it before going offline. [macOS ARM64](https://github.com/notKitory/fuzix-sh/releases/tag/sdk-full-v1-darwin-arm64) · [Linux x86-64](https://github.com/notKitory/fuzix-sh/releases/tag/sdk-full-v1-linux-amd64) · [Linux ARM64](https://github.com/notKitory/fuzix-sh/releases/tag/sdk-full-v1-linux-arm64)

The standalone CLI downloads the host catalog and the components requested by each command. For example, `targets` reads metadata, `build` fetches the selected SDK and compiler, and `test` also fetches the emulator and its media. Successfully installed components are usable offline from `~/.fuzix`. [Standalone CLI](https://github.com/notKitory/fuzix-sh/releases/tag/prebuilt-latest)

### Homebrew and source

```bash
brew tap notkitory/fuzix-sh https://github.com/notKitory/fuzix-sh.git
brew install notkitory/fuzix-sh/fuzix
```

Install from a local checkout.

```bash
cargo install --locked --path .
```

Homebrew builds the pinned source snapshot. For a new stable CLI release, update the source URL, SHA-256 and version in the formula. [Homebrew formula](Formula/fuzix.rb)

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
fuzix test --fuzix v0.4 --platform z80pack hello.c
```

Set `platform = "z80pack"` and `fuzix = "v0.4"` under `[target]` to save this selection. Use a full FUZIX commit hash for an exact revision. `master` selects the most recent catalogued mainline commit and `latest` selects the most recent available SDK for the board and host. The CLI prints the commit it used. The versioned Make path supplies `CC`, `FUZIX_CC`, `FUZIX_CPU` and `FUZIX_ROOT`. Put Make objects and binaries under `$(FUZIX_BUILD_DIR)` to keep them separate by board and revision.

`bundled` means a prebuilt compiler is included, `local` means a compatible compiler must be on `PATH`, and `unavailable` includes the build failure or missing upstream recipe. Use `--from-source` to prepare the SDK on your machine with Python 3.10+, Bash, GNU Make, a host C compiler and the required cross-tools. Set `FUZIX_TOOLCHAIN_BIN` to use a specific tools directory.

Historical Z80 SDKs marked `local` use SDCC. Their source kits include the Z80 library for the historical calling convention. When preparing a kit from an upstream checkout with a current SDCC, set `FUZIX_SDCC_LIBDIR` to the directory containing an ABI 0 `z80.lib`.

The workflow indexes upstream tags and updates `master` when SDK inputs change. Run the workflow manually with `revision` to replace SDKs at an existing tag or commit. Failed boards keep their working packages. Use `refresh_native` to rebuild the base packages, Motorola compiler and emulators. `FUZIX_SDK_REPO=owner/repo` selects the registry of a fork. [SDK and package workflow](.github/workflows/prebuilt.yml)

Each host is published independently. A parallel Linux job cross-compiles the macOS ARM64 CLI and bundles it with the published Mac SDKs and emulators. [macOS fallback package](https://github.com/notKitory/fuzix-sh/releases/tag/sdk-full-v1-darwin-arm64-cross)

With a versioned target, `test` checks that the board and revision match the boot image. The bundled test images use `v0.4`. For another revision, set `[disk].fuzix` to the tag or exact commit used to build your image and set `[disk].root_image`. For `cpmsim` also set `[disk].boot_image`, and for 68K Nano set `[emulators].rom` to the matching ROM.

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

## Migrating from the Docker wrapper

The `fuzix.sh` wrapper is retired. Install the native CLI and run `fuzix init` in your project to create its configuration. Set the CPU and emulator to match your target.

| Old command | Native CLI |
| --- | --- |
| `./fuzix.sh compile hello.c` | `fuzix build hello.c` |
| `./fuzix.sh cp app /bin/app` | `fuzix disk cp --mode 755 app /bin/app` |
| `./fuzix.sh make target` | `fuzix build --make target` |
| `./fuzix.sh make-test` | Run `fuzix build --make`, `fuzix disk cp --mode 755 app /bin/app`, then `fuzix run /bin/app`. |
| `./fuzix.sh test`, `run`, `shell` | `fuzix test`, `fuzix run`, `fuzix shell` |

If your old project has files in `.fuzix-sh/images/`, back up its disks before migrating. For compatible CP/M Simulator images, set `[disk].boot_image` to the saved `boot.dsk` and `[disk].root_image` to the saved `hd-fuzix.dsk`. Set `[disk].fuzix` to their actual revision when using a versioned target.

---

## 🤝 Contributing

Contributions and Pull Requests are welcome on [GitHub](https://github.com/notKitory/fuzix-sh)!
