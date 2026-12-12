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
    "6502": (3, None), "65c816": (3, 3), "6809": (4, None), "r2k": (5, None),
    "super8": (5, 0), "8086": (8, None), "8070": (10, 0),
}
LEGACY_EXEC16 = {"z80": (0xC3, 0x18), "ez80_z80": (0x18,), "6502": (0x4C,), "6809": (0x7E,)}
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
        if not settings:
            # amstradnc declares the same CPU in nc100/ and nc200/.
            variants = [dict(CPU_SETTING.findall(path.read_text(errors="replace")))
                        for path in directory.glob("*/target.mk")]
            if variants and all(item == variants[0] for item in variants):
                settings = variants[0]
        if not settings and name == "genie-eg64":
            # v0.2rc2 selects the Z80 library directly in its linker file.
            linker = directory / "fuzix.lnk"
            if linker.is_file() and "-l z80" in linker.read_text().splitlines():
                settings = {"CPU": "z80"}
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


def rules_for(source, user_cpu, env):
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
            if user_cpu == "65c816" and "cc65c816" in rules:
                rules = rules.replace("cc65c816", "fcc -m65c816").replace("as65c816", "fcc -m65c816")
            if user_cpu == "65c816" and "fcc -m65c816" in rules:
                # The two kernels have different fixed load pages and no relocation slot in crt0.
                rules += "\nifeq ($(TARGET),rcbus-65c816)\nSDK_65C816_LOAD = 8192\n"
                rules += "CRT0 = $(ROOT)/Library/libs/crt0_65c816_2000.o\n"
                rules += "else ifeq ($(TARGET),v65c816)\nSDK_65C816_LOAD = 256\nendif\n"
            if user_cpu in ("armm0", "armm4"):
                # FUZIX provides libc and declares bool itself on older revisions.
                rules += "\nCFLAGS += -ffreestanding -std=gnu11\n"
            if user_cpu == "riscv32":
                for prefix in ("riscv-unknown-elf-", "riscv64-unknown-elf-", "riscv64-elf-"):
                    if shutil.which(prefix + "gcc", path=env["PATH"]):
                        rules = rules.replace("riscv-unknown-elf-", prefix)
                        break
                rules += "\nCFLAGS += -std=gnu11\n"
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
    if "static int relocatable" in original:
        patched = patched.replace('if (strcmp(platform, "-zx128") == 0) {',
                                  'if (strcmp(platform, "-zx128") == 0) {\n    relocatable = 0;')
        # v0.3 names the fixed-address link output program.ihx too.
        if 'extendname("",relocmap(undotslash(rootname), pass), "ihx")' in original:
            patched = patched.replace('add_argument(target);',
                                      'add_argument(extendname("", rootname, "ihx"));')
    else:
        # v0.2rc2 has no relocator. binman needs the same page as the linker.
        patched = patched.replace('add_argument("--code-loc");', '''add_argument("--code-loc");
    const char *board = getenv("FUZIX_PLATFORM");
    if (board && !strcmp(board, "px4plus"))
        progbase = 0x6000;
    if (board && (!strcmp(board, "trs80m1") || !strcmp(board, "genie-eg64")))
        progbase = 0x8000;''')
    # SDCC 4.6 renamed its eZ80 port. Keep the upstream library and crt0 names.
    patched = patched.replace('add_option("-m", cpu?cpu:"z80");',
                              'add_option("-m", cpu && !strcmp(cpu, "ez80_z80") && getenv("FUZIX_SDCC_EZ80")'
                              ' ? "ez80" : (cpu ? cpu : "z80"));')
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


def legacy_cc65_configs(source, libs):
    template = libs / "ld65-v65c816.cfg"
    if not template.is_file():
        return
    for board in ("appleiie", "v65c816-big"):
        config = source / f"Kernel/platform-{board}/config.h"
        target = libs / f"ld65-{board}.cfg"
        if target.exists() or not config.is_file():
            continue
        # These ports share crt0_6502.s, which writes the linked load page into FZX1.
        bounds = re.findall(r"^#define\s+PROG(LOAD|TOP)\s+(0x[\da-fA-F]+)\b", config.read_text(), re.M)
        if len(bounds) != 2 or {key for key, _ in bounds} != {"LOAD", "TOP"}:
            continue
        memory = {key: int(value, 16) for key, value in bounds}
        start, top = memory["LOAD"], memory["TOP"]
        if 0 < start < top <= 0x10000 and start % 256 == 0:
            layout = "start = $0100, size = $FB00"
            text = template.read_text()
            if text.count(layout) == 1:
                target.write_text(text.replace(layout, f"start = ${start:04X}, size = ${top - start:04X}"))


def prepare_zx128(source, libs, work, env):
    # This port enters the kernel at 0xfff7 instead of using the Z80 RST vector.
    # Keep the ordinary c.lib intact for other boards sharing this sysroot.
    startup = source / "Library/libs/crt0-zx128.s"
    syscall = source / "Library/libs/fuzix/syscall-zx128.s"
    if not startup.is_file() or not syscall.is_file():
        raise Unavailable("The ZX128 port lacks its fixed-address startup or syscall stub")
    command(["sdasz80", "-o", libs / "crt0-zx128.rel", startup], cwd=work, env=env)
    command(["sdasz80", "-o", "syscall.rel", syscall], cwd=work, env=env)
    archive = libs / "c-zx128.lib"
    shutil.copy2(libs / "c.lib", archive)
    command(["sdar", "rs", archive, "syscall.rel"], cwd=work, env=env)


def ez80_library(archive, work, env):
    # SDCC 4.6 compares the full port name and calling convention at link time.
    # Reindex the ABI 0 archive after updating the option records in its .rel members.
    members = work / "ez80-members"
    members.mkdir()
    command(["sdar", "x", archive], cwd=members, env=env)
    objects = sorted(members.glob("*.rel"))
    if not objects:
        raise Unavailable("The eZ80 support library has no SDCC objects")
    for path in objects:
        data = path.read_bytes()
        path.write_bytes(data.replace(b"\nO -mez80_z80\n", b"\nO -mez80 sdcccall(0)\n"))
    command(["sdar", "rcs", archive.name, *(path.name for path in objects)], cwd=members, env=env)
    return members


def prepare_riscv_linker(dest, library, compiler, work, env):
    linker = dest / "link/ldriscv32"
    script = linker.read_text().replace("riscv-unknown-elf-", compiler.removesuffix("gcc"))
    script = script.replace("elf32lriscv_ilp32", "elf32lriscv")
    linker.write_text(script.replace("#!/bin/bash\n", "#!/bin/bash\nset -e\n", 1))
    # Older converters double-count the 32-byte stub area, overread the last
    # aligned block and write the text before rebasing it. Keep the relocation
    # records in place and rewrite the corrected body after the final header.
    converter = library / "tools/riscv32toaout.c"
    text = converter.read_text()
    if "hdr.a_text += 0x20;" in text:
        text = text.replace("hdr.a_text += 0x20;", "")
        text = text.replace("Loading %d bytes", "Loading %zu bytes")
        text = text.replace("malloc(len + 0x20)", "calloc(1, hdr.a_text + hdr.a_data)")
        text = text.replace("bsize - hdr.a_data", "bsize - dsize")
        text = text.replace("if (tsize == 0 || dsize == 0 || hdr.a_entry == 0)",
                            "if (tsize < 0x1020 || dusize < tsize || dsize < dusize || bsize < dsize || !hdr.a_entry)")
        text = text.replace("fclose(o);", """if (fwrite(b0, hdr.a_text + hdr.a_data, 1, o) != 1)
        return 1;
    fclose(o);""")
        patched = work / converter.name
        patched.write_text(text)
        command([env.get("HOSTCC", "cc"), "-o", dest / "tools/riscv32toaout", patched], env=env)


def prepare_65c816(source, work, makefile, env):
    libs = makefile.parent
    if "cc65c816" in makefile.read_text():
        # The v0.5rc1 syscall generator invokes the former standalone driver.
        wrapper = work / "cc65c816"
        wrapper.write_text('#!/bin/sh\nexec fcc -m65c816 "$@"\n')
        wrapper.chmod(0o755)
        env = {**env, "PATH": str(work) + os.pathsep + env["PATH"]}
        # ld6502 scans each archive once. Use the same dependency order as Makefile.common.
        makefile.write_text(makefile.read_text().replace(
            "rc syslib$(PLATFORM).lib $$(cat syslib.l)",
            "rc syslib$(PLATFORM).lib `lorder65c816 $$(cat syslib.l) | tsort`"))
        # STY has no absolute,X addressing mode.
        setjmp = libs / "setjmp_65c816.s"
        setjmp.write_text(setjmp.read_text().replace("sty 2,x", "tya\n\tsta 2,x"))
        stub = libs / "fuzix65c816/syscall.s"
        if not stub.exists():
            stub.parent.mkdir(exist_ok=True)
            # FCC's Y register points to 16-bit arguments. Only the caller
            # knows how many to discard for a variadic syscall.
            body = [".65c816", ".a16", ".i16", ".code"]
            for count in range(4, 0, -1):
                body.extend([f".export __syscall{count}", f"__syscall{count}:", "iny", "iny"])
            body.extend([".export __syscall0", ".export __syscallv", "__syscall0:", "__syscallv:", "rts"])
            stub.write_text("\n".join(body) + "\n")
    include = work / "Library/include/65c816"
    if not include.exists():
        # Same 16-bit FCC data model. Use the port's own varargs and bool definitions.
        include.mkdir()
        for name in ("stdarg.h", "stdbool.h"):
            shutil.copy2(source / "Kernel/cpu-65c816" / name, include)
        for name in ("stdint.h", "stddef.h"):
            shutil.copy2(source / "Library/include/8080" / name, include)
    for path in libs.glob("crt0*_65c816.s"):
        text = path.read_text()
        if "0x90" in text and "6502 series" in text:
            text = re.sub(r"\.byte 2\s+; 6502 series", ".byte 3 ; A_6502", text)
            text = text.replace(".byte 0x90", ".byte 3").replace(".byte 1\t", ".byte >__text\t")
            text = re.sub(r"\.byte 0\s+; No ZP on 8080", ".byte __zp_size", text)
            path.write_text(text)
        # The text length includes literals between __code and __data.
        high = path.with_name(path.stem + "_2000.s")
        high.write_text(text.replace("__data-0x100", "__data-0x2000"))
        command(["fcc", "-m65c816", "-c", "-o", high.with_suffix(".o").name, high.name],
                cwd=path.parent, env=env)
    return env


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
    if runtime_cpu == "65c816" and compiler == "fcc":
        env = prepare_65c816(source, work, runtime_makefile, env)
    if runtime_cpu == "8070":
        stub = runtime_makefile.parent / "fuzix8070/syscall.s"
        if not stub.is_file():
            stub.parent.mkdir(exist_ok=True)
            shutil.copy2(HERE / "syscall-8070.s", stub)
            runtime_makefile.write_text(runtime_makefile.read_text().replace("mkstemps.c mntent.o", "mkstemps.c mntent.c"))
    if runtime_cpu == "super8":
        recipe = runtime_makefile.read_text().replace(" -Os", " -O")
        # With 32-bit doubles, math.h maps scalbln(x,n) to scalbf(x,(float)n).
        if (library / "libs/scalbf.c").is_file() and "#define scalbln(" in (library / "include/math.h").read_text():
            recipe = recipe.replace("scalbnf.c scalbln.c", "scalbnf.c scalbf.c")
        runtime_makefile.write_text(recipe)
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
        if runtime_cpu == "ez80_z80" and "/ez80/" in help_output.stdout + help_output.stderr:
            profile_env["FUZIX_SDCC_EZ80"] = "1"
        legacy_sdcc = HERE.parent.parent / "sdcc-abi0"
        libdir = env.get("FUZIX_SDCC_LIBDIR")
        archive = f"{runtime_cpu}.lib"
        if not libdir and (legacy_sdcc / archive).is_file():
            libdir = legacy_sdcc
        if not libdir and not modern:
            search = command(["sdcc", f"-m{runtime_cpu}", "--print-search-dirs"], env=env)
            libdirs = search.partition("libdir:\n")[2].partition("libpath:\n")[0].splitlines()
            libdir = next((path for path in libdirs if path and (Path(path) / archive).is_file()), None)
        if not libdir or not (Path(libdir) / archive).is_file():
            raise Unavailable(f"Set FUZIX_SDCC_LIBDIR to the directory containing an SDCC ABI 0 {archive}")
        libdir = Path(libdir).resolve()
        if b"sdcccall(1)" in (libdir / archive).read_bytes():
            raise Unavailable(f"{libdir / archive} uses SDCC ABI 1, but this SDK requires ABI 0")
        support = libdir
        if runtime_cpu == "ez80_z80" and profile_env.get("FUZIX_SDCC_EZ80"):
            support = ez80_library(libdir / archive, work, env)
        profile_env["FUZIX_SDCC_LIBDIR"] = str(support)
        libclean = tools / "libclean"
        script = libclean.read_text().replace('$(../../Kernel/tools/findsdcc $CPU)', '"$FUZIX_SDCC_LIBDIR"')
        libclean.write_text(script.replace('$LIBZ80/$CPU.lib', '"$LIBZ80/$CPU.lib"').replace('-d $LIBZ80', '-d "$LIBZ80"'))
        if modern:
            profile_env["FUZIX_SDCCCALL0"] = "1"
            # Modern SDCC can fail in global CSE on the historical tzset.c with -O2 and ABI 0.
            with runtime_makefile.open("a") as recipe:
                recipe.write("\ntzset.rel: FUZIX_CCOPTS += -Wc,--nogcse\n")
        assignments.append(f"CC={driver} -m{runtime_cpu}")
    elif compiler == "m68k-elf-gcc":
        # GCC 15+ defaults to C23, whereas the FUZIX library still uses old declarations.
        assignments.append("CC=m68k-elf-gcc -std=gnu11")
    elif runtime_cpu in ("armm0", "armm4") and compiler == "arm-none-eabi-gcc":
        # A command-line CC would also cross-compile the native syscall generator.
        with runtime_makefile.open("a") as recipe:
            recipe.write("\nCC_OPT += -ffreestanding -std=gnu11\n")
    elif runtime_cpu == "riscv32" and compiler.startswith("riscv") and compiler.endswith("-gcc"):
        # The generated syscall Makefile has its own Linux toolchain defaults.
        prefix = compiler.removesuffix("gcc")
        assignments.extend((f"CROSS_AS={compiler}", f"CROSS_AR={prefix}ar", f"CROSS_LD={prefix}ld"))
        recipe = runtime_makefile.read_text().replace("riscv-unknown-elf-", prefix)
        runtime_makefile.write_text(recipe + "\nCC_OPT += -std=gnu11\n")
        # Some revisions list two crt0 C sources which were never committed.
        if "crt0_riscv32.c" in recipe and not (runtime_makefile.parent / "crt0_riscv32.c").exists():
            assignments.append("OBJ_CRT0=")
            for name, flags in (("crt0_riscv32.o", []), ("crt0nostdio_riscv32.o", ["-DNOSTDIO"])):
                command([compiler, "-march=rv32ima", "-mabi=ilp32", *flags, "-c",
                         HERE / "crt0-riscv32.S", "-o", name], cwd=runtime_makefile.parent, env=profile_env)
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
    if runtime_cpu == "6502":
        legacy_cc65_configs(source, dest / "libs")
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
    if runtime_cpu == "riscv32":
        prepare_riscv_linker(dest, library, compiler, work, env)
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
        if cpu == "65c816":
            length = int.from_bytes(data[6:8], "little") + int.from_bytes(data[8:10], "little")
            if length != program.stat().st_size:
                raise Unavailable("The 65C816 text and data sizes do not cover the executable")
    elif cpu == "armm0" and (data[:6] != b"\x7fELF\x01\x01" or data[18:20] != b"\x28\x00"):
        raise Unavailable("The Pico application linker did not produce a 32-bit ARM ELF")
    elif cpu == "riscv32" and data[:4] != b"\x03\xf0\x01\x08":
        raise Unavailable("The RISC-V linker did not produce a FUZIX RV32 a.out")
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
                rules = rules_for(source, user_cpu, env)
                fallback = user_cpu in ("8080", "z80") and fcc_v04 and not (source / "Target/rules.z80").is_file()
                fixed_0100 = all(load.lower().rstrip("ul") in ("0x100", "0x0100") for load in info["progload"])
                # The exec16 eZ80 port includes the standard Z80 syscall entry.
                # Its dedicated eZ80 crt0 still uses the older FZX1 layout.
                lowlevel = source / "Kernel/lowlevel-ez80_z80.s"
                ez80_z80_abi = (user_cpu == "ez80_z80" and not legacy_exec16 and lowlevel.is_file()
                                and '.include "lowlevel-z80.s"' in lowlevel.read_text())
                sdcc_cpu = user_cpu == "z80" or (user_cpu == "ez80_z80" and (legacy_exec16 or ez80_z80_abi))
                old_sdcc = sdcc_cpu and rules is None and (source / "Library/tools/fcc.c").is_file()
                if old_sdcc and (not fallback or not fixed_0100):
                    mode = "sdcc-z80"
                    runtime_cpu = "z80" if ez80_z80_abi else user_cpu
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
                if mode == "sdcc-z80" and board == "zx128" and legacy_exec16:
                    prepare_zx128(source, root / "Library/libs", work, env)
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
