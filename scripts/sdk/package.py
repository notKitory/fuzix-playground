#!/usr/bin/env python3
"""Package the application runtimes of one upstream FUZIX revision."""

import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
SCHEMA = 1
NAME = re.compile(r"[A-Za-z0-9+_.-]+")
CPU_SETTING = re.compile(r"^\s*(?:export\s+)?(CPU|USERCPU)\s*[:?+]?=\s*([\w-]+)\s*(?:#.*)?$", re.M)
LOAD = re.compile(r"^[ \t]*#[ \t]*define[ \t]+PROGLOAD[ \t]+([^\n/]+)", re.M)
EXEC16 = {
    "8080": (1, 0), "8085": (1, 1), "z80": (1, 2), "ez80_z80": (1, 2),
    "6800": (2, None), "6803": (2, None), "6303": (2, None), "68hc11": (2, None),
    "6502": (3, None), "65c816": (3, None), "6809": (4, None), "r2k": (5, None),
    "super8": (5, 0), "8086": (8, None), "8070": (10, 0),
}
LEGACY_EXEC16 = {"z80": (0xC3, 0x18), "6502": (0x4C,), "6809": (0x7E,)}
LEGACY_RULE = re.compile(r"^\s*(ROOT|PLATFORM|CC|CFLAGS|ASM|AS|LINKER|LINKER_OPT|LINKER_TAIL|LIBGCCDIR|CRT0|ELF2FUZIX)\s*[:?+]?=")


class Unavailable(Exception):
    pass


def command(args, *, cwd=None, env=None):
    result = subprocess.run(args, cwd=cwd, env=env, text=True,
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    print(result.stdout, end="", flush=True)
    if result.returncode:
        for line in result.stdout.splitlines():
            if re.search(r"\berror(?:\s+\d+)?:|Unknown symbol|undefined reference|not found|"
                         r"No such file or directory|No rule to make target|"
                         r"Conflicting sdcc options", line, re.I):
                raise Unavailable(line.strip())
        raise Unavailable(f"{Path(args[0]).name} exited with status {result.returncode}")
    return result.stdout


def write_json(path, value):
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")


def inventory(source):
    platforms = {}
    for directory in sorted((source / "Kernel").glob("platform-*")) + sorted(
        (source / "Kernel" / "platform").glob("platform-*")
    ):
        if not directory.is_dir():
            continue
        name = directory.name.removeprefix("platform-")
        if not NAME.fullmatch(name) or name in (".", ".."):
            raise ValueError(f"Invalid upstream board name {name!r}")
        target = directory / "target.mk"
        settings = dict(CPU_SETTING.findall(target.read_text(errors="replace"))) if target.is_file() else {}
        if not settings:
            # Some historical ports selected a CPU in a board Makefile.
            makefile = directory / "Makefile"
            if makefile.is_file():
                settings = dict(CPU_SETTING.findall(makefile.read_text(errors="replace")))
        config = directory / "config.h"
        loads = sorted({value.strip() for value in LOAD.findall(config.read_text(errors="replace"))}) if config.is_file() else []
        cpu = settings.get("CPU")
        platforms[name] = {"cpu": cpu, "user_cpu": settings.get("USERCPU", cpu), "progload": loads}
    return platforms


def archive_directory(source, archive, entries=None, compresslevel=9):
    def normalize(entry):
        entry.uid = entry.gid = 0
        entry.uname = entry.gname = ""
        entry.mtime = 0
        return entry

    with archive.open("wb") as output, gzip.GzipFile(filename="", mode="wb", fileobj=output,
                                                     mtime=0, compresslevel=compresslevel) as compressed:
        with tarfile.open(fileobj=compressed, mode="w") as tar:
            for item in sorted(source.iterdir()) if entries is None else entries:
                tar.add(item, arcname=item.relative_to(source), filter=normalize)


def digest(path):
    hashed = hashlib.sha256()
    with path.open("rb") as archive:
        for block in iter(lambda: archive.read(1024 * 1024), b""):
            hashed.update(block)
    return hashed.hexdigest()


def environment(tools):
    env = os.environ.copy()
    if tools:
        root = tools.resolve() / "toolchain"
        env["FUZIX_BUNDLED_TOOLS"] = str(tools.resolve())
        env["PATH"] = os.pathsep.join([str(root / "bin"), str(root / "m68k" / "bin"), env["PATH"]])
        if (root / "bin" / "fcc").is_file():
            env["FUZIX_FCC_BIN"] = str(root / "bin")
            env["FUZIX_FCC_LIB"] = str(root / "lib")
    if env.get("FUZIX_TOOLCHAIN_BIN"):
        binary = Path(env["FUZIX_TOOLCHAIN_BIN"]).resolve()
        env["FUZIX_TOOLCHAIN_BIN"] = str(binary)
        env["PATH"] = os.pathsep.join([str(binary), env["PATH"]])
        if (binary / "fcc").is_file() and (binary.parent / "lib").is_dir():
            env["FUZIX_FCC_BIN"] = str(binary)
            env["FUZIX_FCC_LIB"] = str(binary.parent / "lib")
    return env


def build_host_helpers(source, env, make):
    library = source / "Library"
    makefile = library / "Makefile"
    if makefile.is_file():
        lines = makefile.read_text(errors="replace")
        helpers = sorted(set(re.findall(r"^(tools/[\w-]+):", lines, re.M)))
        if helpers:
            try:
                command([make, "-k", "-C", library, *helpers], env=env)
            except Unavailable:
                # Individual runtimes still build when their own helpers succeeded.
                pass
    if (source / "Standalone/elf2aout.c").is_file():
        try:
            command([make, "-C", source / "Standalone", "elf2aout"], env=env)
        except Unavailable:
            pass


def rules_for(source, user_cpu):
    for directory in ("Target", "Applications"):
        candidate = source / directory / f"rules.{user_cpu}"
        if candidate.is_file():
            rules = candidate.read_text()
            if directory == "Applications" and user_cpu == "8085" and "Library/link/ld8085" in rules:
                # The older linker scans archives in order. exit.o can pull in the earlier atexit.o.
                rules += "\nLINKER_TAIL += -lc8085\n"
            if user_cpu == "super8":
                # FCC's size optimizer emits immediate-push helpers absent from libsuper8.
                rules = rules.replace(" -Os", " -O")
            if user_cpu == "armm0":
                # FUZIX provides libc. Use GCC's own stdint.h without pulling in Newlib headers.
                rules += "\nCFLAGS += -ffreestanding\n"
            return rules
    candidate = source / "Applications/util" / f"Makefile.{user_cpu}"
    if candidate.is_file():
        text = re.sub(r"\\\n[ \t]*", " ", candidate.read_text())
        declarations = [line for line in text.splitlines() if LEGACY_RULE.match(line)]
        variables = {LEGACY_RULE.match(line)[1] for line in declarations}
        if {"CC", "LINKER", "CRT0"} <= variables:
            if user_cpu == "6502" and "LINKER_TAIL" not in variables:
                # The old util Makefile put libc directly in its link recipes.
                declarations.append("LINKER_TAIL = c6502.lib")
            return "\n".join(declarations).replace("../../Library", "$(FUZIX_ROOT)/Library") + "\n"
    return None


def prepare_sdcc(source, directory, env):
    original = (source / "Library/tools/fcc.c").read_text()
    patched, changed = re.subn(r'FCC_DIR\s+("[^"\n]+")', r'fuzix_sdk_path(\1)', original)
    # Leave the unused macro alone and redirect every path in the driver.
    patched = re.sub(r"^#define\s+fuzix_sdk_path\([^\n]+\n", "", patched, flags=re.M)
    if changed < 2:
        raise Unavailable("The historical SDCC driver uses an unknown runtime layout")
    patched = patched.replace(
        'add_argument("sdcc");',
        'add_argument("sdcc");\n'
        '    if (getenv("FUZIX_SDCCCALL0")) {\n'
        '        add_argument("--sdcccall");\n'
        '        add_argument("0");\n'
        '    }',
        1,
    )
    # FUZIX 0.2 used -r to opt in. Later drivers already default to relocation.
    patched = patched.replace("static int relocatable = 0;", "static int relocatable = 1;")
    patched = patched.replace("_exit(0);", "_exit(127);")
    replacement = """
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
static const char *fuzix_sdk_path(const char *suffix)
{
    const char *root = getenv("FUZIX_SDCC_ROOT");
    if (!root)
        exit(1);
    size_t size = strlen(root) + strlen(suffix) + 1;
    char *path = malloc(size);
    if (!path)
        exit(1);
    snprintf(path, size, "%s%s", root, suffix);
    return path;
}
"""
    driver_source = directory / "fcc-sdcc.c"
    driver_source.write_text(replacement + patched)
    driver = directory / "fcc-sdcc"
    command([env.get("HOSTCC", "cc"), "-o", driver, driver_source], env=env)
    return driver


def prepare_runtime(source, sdk, directory, runtime_cpu, env, make, mode, compiler):
    library = source / "Library"
    makefile = library / "libs" / f"Makefile.{runtime_cpu}"
    if not makefile.is_file():
        raise Unavailable(f"No upstream libc recipe for {runtime_cpu}")
    work = directory / runtime_cpu
    work.mkdir()
    for name in ("Applications", "Kernel", "Standalone", "Target", "Tools", "version.mk"):
        if (source / name).exists():
            (work / name).symlink_to(source / name)
    shutil.copytree(library, work / "Library", symlinks=True)
    runtime_makefile = work / "Library/libs" / makefile.name
    if runtime_cpu == "8070":
        stub = runtime_makefile.parent / "fuzix8070/syscall.s"
        if not stub.is_file():
            stub.parent.mkdir(exist_ok=True)
            shutil.copy2(HERE / "syscall-8070.s", stub)
            runtime_makefile.write_text(runtime_makefile.read_text().replace("mkstemps.c mntent.o", "mkstemps.c mntent.c"))
    if runtime_cpu == "super8":
        runtime_makefile.write_text(runtime_makefile.read_text().replace(" -Os", " -O"))
    for header in ("userstructs.h", "drivewire.h"):
        exported = source / "Kernel/include" / header
        if exported.is_file():
            include = work / "Library/include/sys"
            include.mkdir(exist_ok=True)
            shutil.copy2(exported, include / header)
    profile_env = {**env, "FUZIX_ROOT": str(work), "CPU": runtime_cpu, "USERCPU": runtime_cpu}
    assignments = []
    if mode == "sdcc-z80":
        driver = prepare_sdcc(source, work, env)
        tools = work / "Library/tools"
        helpers = ["binman"]
        if (source / "Library/tools/relocbin.c").is_file():
            helpers.append("relocbin")
        for name in helpers:
            if not (tools / name).is_file():
                raise Unavailable(f"The historical SDCC runtime needs {name}")
        (work / "Library/bin").symlink_to("tools")
        profile_env["FUZIX_SDCC_ROOT"] = str(work / "Library")
        profile_env["FUZIX_CCOPTS"] = "-O2"
        help_output = subprocess.run(["sdcc", "--help"], env=env, capture_output=True, text=True)
        modern = "--sdcccall" in help_output.stdout + help_output.stderr
        legacy_sdcc = HERE.parent.parent / "sdcc-abi0"
        libdir = env.get("FUZIX_SDCC_LIBDIR")
        if not libdir and (legacy_sdcc / "z80.lib").is_file():
            libdir = legacy_sdcc
        if not libdir and not modern:
            search = command(["sdcc", "-mz80", "--print-search-dirs"], env=env)
            libdirs = search.partition("libdir:\n")[2].partition("libpath:\n")[0].splitlines()
            libdir = next((path for path in libdirs if path and (Path(path) / "z80.lib").is_file()), None)
        if not libdir or not (Path(libdir) / "z80.lib").is_file():
            raise Unavailable("Set FUZIX_SDCC_LIBDIR to the directory containing an SDCC ABI 0 z80.lib")
        libdir = Path(libdir).resolve()
        if b"sdcccall(1)" in (libdir / "z80.lib").read_bytes():
            raise Unavailable(f"{libdir / 'z80.lib'} uses SDCC ABI 1, but this SDK requires ABI 0")
        profile_env["FUZIX_SDCC_LIBDIR"] = str(libdir)
        libclean = tools / "libclean"
        script = libclean.read_text().replace('$(../../Kernel/tools/findsdcc $CPU)', '"$FUZIX_SDCC_LIBDIR"')
        libclean.write_text(script.replace('$LIBZ80/$CPU.lib', '"$LIBZ80/$CPU.lib"').replace('-d $LIBZ80', '-d "$LIBZ80"'))
        if modern:
            profile_env["FUZIX_SDCCCALL0"] = "1"
            # Modern SDCC can fail in global CSE on the historical tzset.c with -O2 and ABI 0.
            with runtime_makefile.open("a") as recipe:
                recipe.write("\ntzset.rel: FUZIX_CCOPTS += -Wc,--nogcse\n")
        assignments.append(f"CC={driver} -mz80")
    elif compiler == "m68k-elf-gcc":
        # GCC 15+ defaults to C23, whereas the FUZIX library still uses old declarations.
        assignments.append("CC=m68k-elf-gcc -std=gnu11")
    elif runtime_cpu == "armm0" and compiler == "arm-none-eabi-gcc":
        assignments.append("CC=arm-none-eabi-gcc -ffreestanding")
    elif runtime_cpu == "riscv32" and compiler.startswith("riscv") and compiler.endswith("-gcc"):
        # Older library makefiles use a different toolchain prefix from the application rules.
        assignments.extend((f"CC={compiler}", f"AR={compiler.removesuffix('gcc')}ar"))
    command([make, "-C", work / "Library/libs", "-f", makefile.name, *assignments], env=profile_env)

    root = sdk / "sysroots" / runtime_cpu
    dest = root / "Library"
    dest.mkdir(parents=True)
    shutil.copytree(work / "Library/include", dest / "include", ignore_dangling_symlinks=True)
    if (library / "link").is_dir():
        shutil.copytree(library / "link", dest / "link", ignore_dangling_symlinks=True)
    linker = dest / "link/ld8085"
    if runtime_cpu == "8085" and linker.is_file() and not (source / "Target/rules.8085").is_file():
        # Older FCC padded to 0x100. Current FCC writes the header at the start.
        padded = 'dd if="$TARGET".b1 of="$TARGET" bs=256 skip=1'
        script = linker.read_text().replace(padded, '''if [[ $(od -An -tx1 -N2 "$TARGET.b1" | tr -d '[:space:]') == a880 ]]; then
    mv -- "$TARGET.b1" "$TARGET"
else
    ''' + padded + '''
fi''')
        linker.write_text(script)
    (dest / "libs").mkdir()
    for path in (work / "Library/libs").iterdir():
        if path.is_file() and path.suffix in (".a", ".lib", ".o", ".rel", ".cfg", ".ld", ".link"):
            shutil.copy2(path, dest / "libs" / path.name)
    # The historic TinyGL board directory and its application linker script differ in name.
    legacy_tgl = dest / "libs/ld65-tgl65.cfg"
    tgl = dest / "libs/ld65-tgl6502.cfg"
    if runtime_cpu == "6502" and legacy_tgl.is_file() and not tgl.exists():
        tgl.symlink_to(legacy_tgl.name)
    if not any(
        path.is_file() and path.suffix in (".a", ".lib")
        for path in (dest / "libs").glob("*")
    ):
        raise Unavailable(f"The {runtime_cpu} recipe produced no C runtime library")
    for path in library.glob("*.ld"):
        shutil.copy2(path, dest)
    (dest / "tools").mkdir()
    for path in (library / "tools").iterdir():
        if path.is_file() and os.access(path, os.X_OK) and path.suffix == "":
            shutil.copy2(path, dest / "tools")
    if mode == "sdcc-z80":
        shutil.copy2(driver, dest / "tools")
        (dest / "bin").symlink_to("tools")
        (dest / "lib").symlink_to("libs")
        for name in ("copyright", "source.txt"):
            notice = libdir / name
            if notice.is_file():
                shutil.copy2(notice, root / f"sdcc-{name}")
    (root / "Standalone").mkdir()
    converter = source / "Standalone/elf2aout"
    if converter.is_file():
        shutil.copy2(converter, root / "Standalone")
    shutil.copy2(HERE / "recipe.mk", root / "recipe.mk")


def validate_program(program, info, compiler, legacy_exec16):
    data = program.read_bytes()[:32]
    if len(data) < 16:
        raise Unavailable("The linker produced an empty or truncated executable")
    cpu = info["user_cpu"]
    if legacy_exec16 and cpu in LEGACY_EXEC16:
        if data[0] not in LEGACY_EXEC16[cpu] or data[3:7] != b"FZX1":
            raise Unavailable(f"The executable header does not match the historical {cpu} FUZIX ABI")
        base = data[7] << 8
    elif cpu in EXEC16:
        architecture, features = EXEC16[cpu]
        if data[:2] not in (b"\xa8\x80", b"\x80\xa8") or data[2] != architecture:
            raise Unavailable(f"The executable header does not match the {cpu} FUZIX ABI")
        if features is not None and data[3] != features:
            raise Unavailable(f"The executable declares incompatible {cpu} CPU features")
        base = data[4] << 8
    elif cpu == "armm0" and (data[:6] != b"\x7fELF\x01\x01" or data[18:20] != b"\x28\x00"):
        raise Unavailable("The Pico application linker did not produce a 32-bit ARM ELF")
    elif cpu == "68000" and data[:2] != b"\x03\xd0" and not (
        compiler == "m68k-uclinux-gcc" and data.startswith(b"bFLT")
    ):
        raise Unavailable("The Motorola linker did not produce a FUZIX executable")
    else:
        return

    loads = {
        int(load.rstrip("uUlL"), 16) for load in info["progload"]
        if re.fullmatch(r"0[xX][\da-fA-F]+[uUlL]*", load)
    }
    if loads and base and loads != {base}:
        raise Unavailable(f"Executable base {base:#06x} does not match PROGLOAD " +
                          "/".join(f"{load:#06x}" for load in sorted(loads)))


def uses_bundled_fcc_z80(info, availability):
    return (info.get("user_cpu") == "z80" and availability.get("status") == "bundled"
            and availability.get("detail") == "fcc")


def package(source, commit, host, tools, output, make, board=None, retry_from=None, refresh_z80=False):
    if refresh_z80 and (not tools or not (tools / "ldz80-rescan").is_file()):
        raise Unavailable("Refreshing the Z80 SDK requires FCC with archive rescanning enabled")
    version = {"schema": SCHEMA, "commit": commit, "host": host, "targets": inventory(source)}
    if not version["targets"]:
        raise ValueError("No FUZIX platform directories found")
    if board is not None:
        if board not in version["targets"]:
            raise ValueError(f"Board {board!r} does not exist in this revision")
        version["targets"] = {board: version["targets"][board]}
    env = environment(tools)
    output.mkdir(parents=True, exist_ok=True)
    version["m68k_compiler"] = bool(tools and (tools / "toolchain/m68k/bin/m68k-elf-gcc").is_file())
    if retry_from:
        previous = json.loads(retry_from.read_text())
        if previous["commit"] != commit:
            raise ValueError("Retry manifest has a different FUZIX commit")
        for name, info in list(version["targets"].items()):
            availability = previous["targets"].get(name, {}).get("hosts", {}).get(host, {})
            if availability.get("status") in ("bundled", "local") and not (
                refresh_z80 and uses_bundled_fcc_z80(info, availability)
            ):
                del version["targets"][name]
    if not version["targets"]:
        write_json(output / f"report-{host}.json", version)
        return
    build_host_helpers(source, env, make)
    loader = source / "Kernel/syscall_exec16.c"
    legacy_exec16 = loader.is_file() and "'F' || *p++ != 'Z' || *p++ != 'X'" in loader.read_text()
    fcc_v04 = (source / "Library/libs/crt0_8080.s").is_file() and (source / "Library/tools/binman85.c").is_file()

    with tempfile.TemporaryDirectory(prefix="fuzix-sdk-", dir="/tmp") as temporary:
        work = Path(temporary)
        sdk = work / "sdk"
        for name in ("bin", "boards", "sysroots"):
            (sdk / name).mkdir(parents=True)
        shutil.copy2(HERE / "fuzix-cc", sdk / "bin")
        (sdk / "commit").write_text(commit + "\n")
        (sdk / "platform").write_text(host + "\n")
        for name in ("LICENCE", "LICENSE", "COPYING"):
            if (source / name).is_file():
                shutil.copy2(source / name, sdk)
        runtimes = {}
        recipes = {}
        for board, info in version["targets"].items():
            print(f"::group::{board} ({info['user_cpu']})", flush=True)
            profile = sdk / "boards" / board
            try:
                user_cpu = info["user_cpu"]
                if not user_cpu or not NAME.fullmatch(user_cpu):
                    raise Unavailable("The upstream platform does not declare a userspace CPU")
                rules = rules_for(source, user_cpu)
                fallback = user_cpu in ("8080", "z80") and fcc_v04 and not (source / "Target/rules.z80").is_file()
                fixed_0100 = all(load.lower().rstrip("ul") in ("0x100", "0x0100") for load in info["progload"])
                old_sdcc = user_cpu == "z80" and rules is None and (source / "Library/tools/fcc.c").is_file()
                if old_sdcc and board == "zx128":
                    raise Unavailable("The historical ZX128 port requires its own startup code and syscall stubs")
                if old_sdcc and (not fallback or not fixed_0100):
                    mode = "sdcc-z80"
                    runtime_cpu = "z80"
                elif fallback:
                    mode = "fcc-v04"
                    runtime_cpu = "8080"
                else:
                    mode = "upstream"
                    runtime_cpu = user_cpu
                if mode == "upstream" and rules is None:
                    raise Unavailable(f"No upstream application linker rules for {user_cpu}")
                probe_rules = work / "probe-rules.mk"
                probe_rules.write_text(rules or "")
                probe_env = {
                    **env, "USERCPU": user_cpu, "TARGET": board, "FUZIX_ROOT": str(source),
                    "FUZIX_SDK_MODE": mode, "FUZIX_SDK_RULES": str(probe_rules),
                }
                make_output = command([make, "-s", "-f", HERE / "recipe.mk", "sdk-compiler"], env=probe_env)
                compiler = next((line[9:] for line in make_output.splitlines() if line.startswith("FUZIX_CC=")), "")
                if not compiler:
                    raise Unavailable(f"The {user_cpu} application rules do not specify a compiler")
                compiler_path = shutil.which(compiler, path=env["PATH"])
                if not compiler_path:
                    raise Unavailable(f"No {compiler} cross-compiler on {host}")
                if runtime_cpu not in runtimes:
                    try:
                        prepare_runtime(source, sdk, work, runtime_cpu, env, make, mode, compiler)
                    except Unavailable as error:
                        runtimes[runtime_cpu] = str(error).replace(str(work), "$BUILD").replace(str(source), "$SOURCE")
                    else:
                        runtimes[runtime_cpu] = None
                if runtimes[runtime_cpu]:
                    raise Unavailable(f"Runtime {runtime_cpu}: {runtimes[runtime_cpu]}")
                root = sdk / "sysroots" / runtime_cpu
                if rules and mode == "upstream" and runtime_cpu not in recipes:
                    (root / "rules.mk").write_text(rules)
                    recipes[runtime_cpu] = rules
                profile.write_text(f"{user_cpu} {runtime_cpu} {mode}\n")
                target_env = {
                    **env, "FUZIX_PLATFORM": board, "USERCPU": user_cpu, "TARGET": board,
                    "FUZIX_ROOT": str(root), "FUZIX_SDK_MODE": mode,
                }
                example = work / "hello"
                example.unlink(missing_ok=True)
                command([sdk / "bin/fuzix-cc", HERE.parent.parent / "hello.c", "-o", example], env=target_env)
                validate_program(example, info, compiler, legacy_exec16)
                bundled = tools and Path(compiler_path).is_relative_to(tools.resolve())
                status = "bundled" if bundled else "local"
                detail = compiler if bundled else f"Install {compiler} and its matching tools, then put them on PATH"
            except Unavailable as error:
                profile.unlink(missing_ok=True)
                status = "unavailable"
                detail = str(error).replace(str(work), "$BUILD").replace(str(source), "$SOURCE")
            finally:
                print("::endgroup::", flush=True)
            info["availability"] = {"status": status, "detail": detail}
            print(f"{board}: {status} ({detail})", flush=True)

        if any((sdk / "boards").iterdir()):
            used = {profile.read_text().split()[1] for profile in (sdk / "boards").iterdir()}
            for root in (sdk / "sysroots").iterdir():
                if root.name not in used:
                    shutil.rmtree(root)
            asset = output / f"fuzix-sdk-{host}.tar.gz"
            archive_directory(sdk, asset)
            version["package"] = {"asset": asset.name}
        write_json(output / f"report-{host}.json", version)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("--commit")
    parser.add_argument("--host")
    parser.add_argument("--tools", type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--make", default=shutil.which("gmake") or "make")
    parser.add_argument("--board")
    parser.add_argument("--copy-source", action="store_true")
    parser.add_argument("--retry-from", type=Path)
    parser.add_argument("--refresh-z80", action="store_true")
    args = parser.parse_args()
    if not args.commit:
        json.dump(inventory(args.source.resolve()), sys.stdout, indent=2, sort_keys=True)
        print()
        return
    if not args.host or args.output is None:
        parser.error("--commit requires --host and --output")
    if args.copy_source:
        with tempfile.TemporaryDirectory(prefix="fuzix-source-", dir="/tmp") as temporary:
            source = Path(temporary) / "source"
            shutil.copytree(args.source.resolve(), source, symlinks=True)
            package(source, args.commit, args.host, args.tools, args.output.resolve(), args.make,
                    args.board, args.retry_from, args.refresh_z80)
    else:
        package(args.source.resolve(), args.commit, args.host, args.tools, args.output.resolve(), args.make,
                args.board, args.retry_from, args.refresh_z80)


if __name__ == "__main__":
    main()
