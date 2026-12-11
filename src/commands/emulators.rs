use crate::config::TargetConfig;
use colored::Colorize;

struct EmulatorInfo {
    name: &'static str,
    cpu: &'static str,
    description: &'static str,
}

const EMULATORS: &[EmulatorInfo] = &[
    EmulatorInfo {
        name: "cpmsim",
        cpu: "8080 / Z80 (8-bit)",
        description: "z80pack simulator (Z80 by default, also supports 8080 builds)",
    },
    EmulatorInfo {
        name: "68knano",
        cpu: "68000 / 68010 / 68020",
        description: "68K Nano single-board computer (Motorola GCC SDK)",
    },
    EmulatorInfo {
        name: "v68",
        cpu: "68000 (32-bit)",
        description: "Virtual68 platform (experimental)",
    },
    EmulatorInfo {
        name: "tiny68k",
        cpu: "68000 (32-bit)",
        description: "Tiny68K single-board computer (experimental)",
    },
    EmulatorInfo {
        name: "mini68k",
        cpu: "68000 (32-bit)",
        description: "Mini68K SBC with CompactFlash (requires BIOS 10.3)",
    },
    EmulatorInfo {
        name: "rc2014",
        cpu: "Z80 (8-bit)",
        description: "RC2014-compatible Easy-Z80 with RomWBW",
    },
    EmulatorInfo {
        name: "rcbus-z80",
        cpu: "Z80 (8-bit)",
        description: "RCBus Z80 with Zilog KIO and RomWBW",
    },
    EmulatorInfo {
        name: "rcbus-z180",
        cpu: "Z180 (8/16-bit)",
        description: "SC126 configuration with Z180 and RomWBW",
    },
    EmulatorInfo {
        name: "swt6809",
        cpu: "6809 (8/16-bit)",
        description: "SWTPC 6809 computer system",
    },
    EmulatorInfo {
        name: "rcbus-6502",
        cpu: "6502 (8-bit)",
        description: "RCBus 6502 processor system",
    },
    EmulatorInfo {
        name: "altair8080",
        cpu: "8080 (8-bit)",
        description: "MITS Altair 8800 S-100 system",
    },
];

pub fn execute() {
    println!("{}", "Emulators and targets".bold());
    println!("{:<14} {:<20} {:<14} {}", "EMULATOR".cyan(), "CPU".yellow(), "PACKAGE", "DESCRIPTION".white());
    println!("{}", "─".repeat(86));

    for emu in EMULATORS {
        let package = match emu.name {
            "cpmsim" | "68knano" | "v68" | "rc2014" | "rcbus-z80" | "rcbus-z180" | "rcbus-6502" | "mini68k" => "included",
            "tiny68k" => "optional",
            _ => "not included",
        };
        println!("{:<14} {:<20} {:<14} {}", emu.name.bold(), emu.cpu, package, emu.description);
    }

    let target = TargetConfig::default();
    println!("\nDefaults in fuzix.toml:");
    println!("  {}", "[target]".cyan());
    println!("  emulator = \"{}\"", target.emulator);
    println!("  cpu = \"{}\"", target.cpu);
}
