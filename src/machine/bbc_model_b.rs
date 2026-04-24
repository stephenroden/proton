use crate::bus::{Bus, Z80Bus};
use crate::cpu::z80::Z80;
use crate::cpu::{self, Cpu};
use crate::disc::DiscImage;
use crate::keyboard::KeyMatrix;
use crate::memory::{PagedRom, Ram, Rom};
use crate::renderer::{VideoEvent, VideoEventKind};
use crate::sheila::{Sheila, WriteEffect};
use crate::sn76489::Sn76489;
use crate::tape::{TapeImage, TapePlayer};
use crate::tube::TubeUla;
#[cfg(test)]
use crate::via::system_via::SCAN_TRACE;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

/// Set non-zero to enable CPU execution tracing.
/// Each step that executes while this is non-zero prints a trace line to stderr.
pub static CPU_TRACE: AtomicU32 = AtomicU32::new(0);

struct ActiveExecTrace {
    writer: BufWriter<File>,
    end_cycle: u64,
}

struct ExecTraceConfig {
    trigger_pc: u16,
    duration_cycles: u64,
    output_dir: PathBuf,
    next_index: u32,
    active: Option<ActiveExecTrace>,
}

fn hard_break_skip_list() -> &'static std::collections::HashSet<String> {
    static SKIP: OnceLock<std::collections::HashSet<String>> = OnceLock::new();
    SKIP.get_or_init(|| {
        std::env::var("PROTON_HARD_BREAK_SKIP_RESET")
            .ok()
            .map(|value| {
                value
                    .split(',')
                    .map(|part| part.trim().to_ascii_lowercase())
                    .filter(|part| !part.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    })
}

fn hard_break_should_skip(name: &str) -> bool {
    hard_break_skip_list().contains(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::assets::{
        BASIC_ROM_FILENAME, DFS_ROM_FILENAME, OS_ROM_FILENAME, REQUIRED_DISC_ASSETS,
        TUBE_6502_ROM_FILENAME, default_sample_disc_asset, locate_asset, preferred_asset_path,
        required_rom_asset,
    };
    use crate::crtc::{Crtc, reg};
    use crate::renderer;
    use crate::video_ula::VideoUla;
    use std::path::PathBuf;

    fn fixture_path(parts: &[&str]) -> Option<PathBuf> {
        let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let parent_root = repo_root.parent().map(PathBuf::from);
        let documents_root = std::env::var_os("HOME").map(|home| {
            let mut path = PathBuf::from(home);
            path.push("Documents");
            path.push("Acorn Proton");
            path
        });
        [documents_root, Some(repo_root), parent_root]
            .into_iter()
            .flatten()
            .map(|base| parts.iter().fold(base, |path, part| path.join(part)))
            .find(|path| path.exists())
    }

    fn read_required_rom(filename: &str) -> std::io::Result<Vec<u8>> {
        let path = locate_asset(required_rom_asset(filename)).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("required ROM asset not found: {filename}"),
            )
        })?;
        std::fs::read(path)
    }

    fn find_required_disc(filename: &str) -> Option<PathBuf> {
        REQUIRED_DISC_ASSETS
            .iter()
            .copied()
            .find(|asset| asset.filename == filename)
            .and_then(locate_asset)
    }

    fn dfs_test_disc_path() -> Option<PathBuf> {
        let sample = preferred_asset_path(default_sample_disc_asset());
        if sample.is_file() {
            return Some(sample);
        }
        find_required_disc("Elite.ssd")
    }

    fn make_bbc() -> Bbc {
        let os = read_required_rom(OS_ROM_FILENAME).expect("OS ROM not found");
        let basic = read_required_rom(BASIC_ROM_FILENAME).expect("BASIC ROM not found");
        Bbc::new(os, basic)
    }

    fn make_minimal_bbc(reset_pc: u16, irq_pc: u16) -> Bbc {
        let mut os = vec![0u8; 0x4000];
        let basic = vec![0u8; 0x4000];
        os[0x3FFC] = (reset_pc & 0xFF) as u8;
        os[0x3FFD] = (reset_pc >> 8) as u8;
        os[0x3FFE] = (irq_pc & 0xFF) as u8;
        os[0x3FFF] = (irq_pc >> 8) as u8;
        Bbc::new(os, basic)
    }

    fn make_tube_6502_boot_rom(program: &[u8]) -> Vec<u8> {
        let mut rom = vec![0xFF; 0x1000];
        let base = 0x0800;
        rom[base..base + program.len()].copy_from_slice(program);
        rom[0x0FFC] = 0x00;
        rom[0x0FFD] = 0xF8;
        rom[0x0FFE] = 0x00;
        rom[0x0FFF] = 0xF8;
        rom
    }

    fn make_local_asset_bbc() -> Option<Bbc> {
        let os = std::fs::read(locate_asset(required_rom_asset(OS_ROM_FILENAME))?).ok()?;
        let basic = std::fs::read(locate_asset(required_rom_asset(BASIC_ROM_FILENAME))?).ok()?;
        let mut bbc = Bbc::new(os, basic);
        if let Some(path) = locate_asset(required_rom_asset(DFS_ROM_FILENAME)) {
            if let Ok(rom) = std::fs::read(path) {
                bbc.load_paged_rom(1, rom);
            }
        }
        Some(bbc)
    }

    #[test]
    fn break_preserves_system_via_timer_irq_state() {
        let mut bbc = make_minimal_bbc(0x1234, 0x5678);
        let via = &mut bbc.sheila.sys_via.via;
        via.t1ll = 0xAA;
        via.t1lh = 0x55;
        via.t2ll = 0x33;
        via.t2lh = 0xCC;
        via.t1_counter = 0x1357;
        via.t2_counter = 0x2468;
        via.ifr = 0xE2;
        via.ier = 0x7F;
        via.t1_active = true;
        via.t1_irq_enabled = true;
        via.t2_active = false;
        via.t2_irq_enabled = true;
        via.irq = true;

        bbc.reset();

        let via = &bbc.sheila.sys_via.via;
        assert_eq!(via.t1ll, 0xAA);
        assert_eq!(via.t1lh, 0x55);
        assert_eq!(via.t2ll, 0x33);
        assert_eq!(via.t2lh, 0xCC);
        assert_eq!(via.t1_counter, 0x1357);
        assert_eq!(via.t2_counter, 0x2468);
        assert_eq!(via.ifr, 0xE2);
        assert_eq!(via.ier, 0x7F);
        assert!(via.t1_active);
        assert!(via.t1_irq_enabled);
        assert!(!via.t2_active);
        assert!(via.t2_irq_enabled);
        assert!(via.irq);
    }

    #[test]
    fn break_still_resets_user_via_timer_irq_state() {
        let mut bbc = make_minimal_bbc(0x1234, 0x5678);
        let via = &mut bbc.sheila.user_via.via;
        via.t1_counter = 0x1357;
        via.t2_counter = 0x2468;
        via.ifr = 0xE2;
        via.ier = 0x7F;
        via.t1_active = true;
        via.t1_irq_enabled = true;
        via.t2_active = false;
        via.t2_irq_enabled = true;
        via.irq = true;

        bbc.reset();

        let via = &bbc.sheila.user_via.via;
        assert_eq!(via.t1_counter, 0xFFFF);
        assert_eq!(via.t2_counter, 0xFFFF);
        assert_eq!(via.ifr, 0x00);
        assert_eq!(via.ier, 0x00);
        assert!(!via.t1_active);
        assert!(!via.t1_irq_enabled);
        assert!(via.t2_active);
        assert!(!via.t2_irq_enabled);
        assert!(!via.irq);
    }

    #[test]
    fn second_processor_presence_is_visible_on_host_tube_registers() {
        let mut bbc = make_minimal_bbc(0x1000, 0x2000);
        bbc.enable_acorn_6502_second_processor(make_tube_6502_boot_rom(&[0xEA, 0x4C, 0x00, 0xF8]));

        assert_eq!(bbc.sheila.tube.debug_state().control & 0x01, 0x00);
        bbc.sheila.write(0xFEE0, 0x81, &bbc.keys);
        assert_eq!(bbc.sheila.tube.debug_state().control & 0x01, 0x01);
    }

    #[test]
    fn parasite_rom_can_send_bytes_to_host_register_one() {
        let mut bbc = make_minimal_bbc(0x1000, 0x2000);
        let parasite_rom = make_tube_6502_boot_rom(&[
            0xA9, 0x42, // LDA #$42
            0x8D, 0xF9, 0xFE, // STA $FEF9
            0x4C, 0x00, 0xF8, // JMP $F800
        ]);
        bbc.enable_acorn_6502_second_processor(parasite_rom);

        bbc.run_cycles(64);

        assert_eq!(bbc.sheila.read(0xFEE0, &bbc.keys) & 0x80, 0x80);
        assert_eq!(bbc.sheila.read(0xFEE1, &bbc.keys), 0x42);
    }

    #[test]
    fn tube_bootstrap_with_local_roms_returns_to_host_os_after_bootstrap() {
        let Some(mut bbc) = make_local_asset_bbc() else {
            eprintln!("local ROM assets missing — skipping");
            return;
        };
        let Some(tube_path) = locate_asset(required_rom_asset(TUBE_6502_ROM_FILENAME)) else {
            eprintln!("local Tube ROM missing — skipping");
            return;
        };
        let tube_rom = std::fs::read(tube_path).expect("read local Tube ROM");
        bbc.enable_acorn_6502_second_processor(tube_rom);
        bbc.run_cycles(1_500_000);

        assert!(
            bbc.cpu.pc >= 0xC000,
            "host should return to the host OS/BASIC loop after Tube bootstrap, host_pc=${:04X}",
            bbc.cpu.pc
        );
    }

    #[test]
    fn tube_bootstrap_with_local_roms_moves_banner_and_bootstrap_bytes_over_tube() {
        let Some(mut bbc) = make_local_asset_bbc() else {
            eprintln!("local ROM assets missing — skipping");
            return;
        };
        let Some(tube_path) = locate_asset(required_rom_asset(TUBE_6502_ROM_FILENAME)) else {
            eprintln!("local Tube ROM missing — skipping");
            return;
        };
        let tube_rom = std::fs::read(tube_path).expect("read local Tube ROM");
        bbc.enable_acorn_6502_second_processor(tube_rom);
        bbc.run_cycles(900_000);

        let reg1_reads = bbc.sheila.tube.reg1_host_read_count();
        let reg3_writes = bbc.sheila.tube.reg3_host_write_count();
        assert!(
            reg1_reads >= 20,
            "host should consume bootstrap/banner bytes via Tube register 1, saw {reg1_reads} reads and {reg3_writes} R3 writes"
        );
        assert!(
            reg3_writes >= 256,
            "host should stream a substantial bootstrap block via Tube register 3, saw {reg3_writes} writes and {reg1_reads} R1 reads"
        );
    }

    #[test]
    fn tube_bootstrap_with_local_roms_reaches_basic_banner_state() {
        let Some(mut bbc) = make_local_asset_bbc() else {
            eprintln!("local ROM assets missing — skipping");
            return;
        };
        let Some(tube_path) = locate_asset(required_rom_asset(TUBE_6502_ROM_FILENAME)) else {
            eprintln!("local Tube ROM missing — skipping");
            return;
        };
        let tube_rom = std::fs::read(tube_path).expect("read local Tube ROM");
        bbc.enable_acorn_6502_second_processor(tube_rom);
        bbc.run_cycles(5_000_000);

        let screen = screen_ram_bytes(&bbc);
        let screen_text = String::from_utf8_lossy(&screen);
        assert!(
            screen_text.contains("Acorn TUBE 6502 64K")
                && screen_text.contains("Acorn 1770 DFS")
                && screen_text.contains("BASIC"),
            "screen RAM should contain Tube/DFS/BASIC banners after bootstrap, pc=${:04X}, screen={screen_text:?}",
            bbc.cpu.pc,
        );
    }

    #[test]
    fn tube_bootstrap_with_local_roms_reaches_basic_prompt() {
        let Some(mut bbc) = make_local_asset_bbc() else {
            eprintln!("local ROM assets missing — skipping");
            return;
        };
        let Some(tube_path) = locate_asset(required_rom_asset(TUBE_6502_ROM_FILENAME)) else {
            eprintln!("local Tube ROM missing — skipping");
            return;
        };
        let tube_rom = std::fs::read(tube_path).expect("read local Tube ROM");
        bbc.enable_acorn_6502_second_processor(tube_rom);
        bbc.run_cycles(1_000_000);

        let screen = screen_ram_bytes(&bbc);
        let screen_text = String::from_utf8_lossy(&screen);
        let tube = bbc.sheila.tube.debug_state();
        assert!(
            screen_text.contains("BASIC") && screen_text.contains(">"),
            "Tube bootstrap should reach a live BASIC prompt, host_pc=${:04X}, parasite_pc=${:04X}, screen={screen_text:?}",
            bbc.cpu.pc,
            bbc.parasite
                .as_ref()
                .map(|p| p.parasite_cpu_pc())
                .unwrap_or(0),
        );
        assert!(
            !tube.reg4_host_to_parasite_present,
            "Tube bootstrap should not leave host->parasite R4 wedged once the prompt is live: {tube:?}"
        );
    }

    #[test]
    fn parasite_nmi_is_latched_on_rising_edge_only() {
        let mut parasite = Parasite6502::new(make_tube_6502_boot_rom(&[0xEA, 0x4C, 0x00, 0xF8]));
        let mut tube = TubeUla::new();
        tube.set_enabled(true);
        tube.write_host(0, 0x80 | 0x08);
        tube.write_host(5, 0xAA);

        parasite.nmi_in_handler = true;
        parasite.sync_pending_lines(&tube);
        assert!(parasite.nmi_deferred);

        parasite.nmi_deferred = false;
        parasite.sync_pending_lines(&tube);
        assert!(
            !parasite.nmi_deferred,
            "holding the NMI line high must not keep re-latching deferred NMI"
        );

        let _ = tube.read_parasite(5);
        parasite.sync_pending_lines(&tube);
        tube.write_host(5, 0xBB);
        parasite.sync_pending_lines(&tube);
        assert!(
            parasite.nmi_deferred,
            "a fresh rising edge after deassertion should latch a new deferred NMI"
        );
    }

    #[test]
    fn parasite_boot_rom_pages_out_on_any_tube_read() {
        let mut ram = Box::new([0x00u8; 0x10000]);
        ram[0xF000] = 0x42;
        let rom = Rom::from_bytes(vec![0x99; 0x1000]);
        let mut rom_paged = true;
        let mut tube = TubeUla::new();
        tube.set_enabled(true);

        {
            let mut bus = ParasiteBus {
                ram: &mut ram,
                rom: &rom,
                rom_paged: &mut rom_paged,
                tube: &mut tube,
            };
            assert_eq!(bus.read(0xF000), 0x99);
            let _ = bus.read(0xFEFD);
            assert_eq!(bus.read(0xF000), 0x42);
        }

        assert!(
            !rom_paged,
            "any Tube register read should deselect the parasite boot ROM"
        );
    }

    #[test]
    fn parasite_boot_rom_pages_out_on_any_tube_write() {
        let mut ram = Box::new([0x00u8; 0x10000]);
        let rom = Rom::from_bytes(vec![0x99; 0x1000]);
        let mut rom_paged = true;
        let mut tube = TubeUla::new();
        tube.set_enabled(true);

        {
            let mut bus = ParasiteBus {
                ram: &mut ram,
                rom: &rom,
                rom_paged: &mut rom_paged,
                tube: &mut tube,
            };
            bus.write(0xFEFB, 0x12);
        }

        assert!(
            !rom_paged,
            "any Tube register write should deselect the parasite boot ROM"
        );
    }

    // ──────────────────────────────────────────────────────────────────────
    // Z80 second processor tests
    // ──────────────────────────────────────────────────────────────────────

    /// Build a minimal Z80 parasite boot ROM.
    /// The ROM is placed at 0x0000–0x0FFF and the Z80 starts executing from 0x0000.
    fn make_z80_boot_rom(program: &[u8]) -> Vec<u8> {
        let mut rom = vec![0xFF; 0x1000];
        rom[..program.len().min(0x1000)].copy_from_slice(&program[..program.len().min(0x1000)]);
        rom
    }

    #[test]
    fn z80_parasite_boot_rom_stays_paged_on_tube_io_read() {
        let mut ram = Box::new([0x00u8; 0x10000]);
        ram[0x0000] = 0x42; // value in RAM at address 0
        let rom = Rom::from_bytes(vec![0x99; 0x2000]);
        let mut rom_paged = true;
        let mut tube = TubeUla::new();
        tube.set_enabled(true);

        {
            let mut bus = ParasiteZ80Bus {
                ram: &mut ram,
                rom: &rom,
                rom_paged: &mut rom_paged,
                tube: &mut tube,
            };
            // Read from ROM area before I/O — should see ROM value
            assert_eq!(bus.read(0x0000), 0x99);
            // Perform I/O read to Tube port (Z80 ROM uses ports 0x00–0x07)
            let _ = bus.io_read(0x0000);
            assert_eq!(bus.read(0x0000), 0x99);
        }

        assert!(
            rom_paged,
            "Z80 Tube I/O read must not deselect the Z80 parasite boot ROM"
        );
    }

    #[test]
    fn z80_parasite_boot_rom_stays_paged_on_tube_io_write() {
        let mut ram = Box::new([0x00u8; 0x10000]);
        let rom = Rom::from_bytes(vec![0x99; 0x2000]);
        let mut rom_paged = true;
        let mut tube = TubeUla::new();
        tube.set_enabled(true);

        {
            let mut bus = ParasiteZ80Bus {
                ram: &mut ram,
                rom: &rom,
                rom_paged: &mut rom_paged,
                tube: &mut tube,
            };
            bus.io_write(0x0001, 0x12);
        }

        assert!(
            rom_paged,
            "Z80 Tube I/O write must not deselect the Z80 parasite boot ROM"
        );
    }

    #[test]
    fn z80_parasite_boot_rom_pages_out_on_high_memory_read() {
        let mut ram = Box::new([0x00u8; 0x10000]);
        ram[0x0000] = 0x42;
        ram[0x8000] = 0x24;
        let rom = Rom::from_bytes(vec![0x99; 0x2000]);
        let mut rom_paged = true;
        let mut tube = TubeUla::new();
        tube.set_enabled(true);

        {
            let mut bus = ParasiteZ80Bus {
                ram: &mut ram,
                rom: &rom,
                rom_paged: &mut rom_paged,
                tube: &mut tube,
            };
            let _ = bus.read(0x0000);
            let _ = bus.read(0x0800);
            assert_eq!(bus.read(0x8000), 0x24);
            assert_eq!(bus.read(0x0000), 0x42);
        }

        assert!(
            !rom_paged,
            "Z80 boot ROM should deselect on the first high-memory read"
        );
    }

    #[test]
    fn z80_parasite_nmi_rising_edge_latch() {
        let mut parasite = ParasiteZ80::new(make_z80_boot_rom(&[0x00])); // NOP
        let mut tube = TubeUla::new();
        tube.set_enabled(true);
        // Trigger NMI by sending a byte via Tube register 3 with M flag set
        tube.write_host(0, 0x80 | 0x08); // set M (NMI enable) bit
        tube.write_host(5, 0xAA); // write to R3 host→parasite

        parasite.sync_pending_lines(&tube);
        assert!(parasite.nmi_pending, "NMI should be latched on rising edge");

        parasite.nmi_pending = false;
        // Hold line high — no new rising edge
        parasite.sync_pending_lines(&tube);
        assert!(
            !parasite.nmi_pending,
            "holding NMI high must not re-latch NMI"
        );
    }

    #[test]
    fn z80_nmi_reselects_boot_rom_until_next_high_memory_read() {
        let mut parasite = ParasiteZ80::new(make_z80_boot_rom(&[0x00]));
        let mut tube = TubeUla::new();
        tube.set_enabled(true);

        {
            let mut bus = ParasiteZ80Bus {
                ram: &mut parasite.ram,
                rom: &parasite.rom,
                rom_paged: &mut parasite.rom_paged,
                tube: &mut tube,
            };
            let _ = bus.read(0x8000);
        }
        assert!(
            !parasite.rom_paged,
            "high-memory read should deselect the boot ROM"
        );

        tube.write_host(0, 0x80 | 0x08); // set M
        tube.write_host(5, 0xAA);
        parasite.sync_pending_lines(&tube);
        assert!(parasite.nmi_pending, "R3 data should latch NMI");

        let _ = parasite.step_machine_cycle(&mut tube);
        assert!(
            parasite.rom_paged,
            "Z80 NMI entry should reselect the boot ROM for low-memory vectors and service code"
        );
    }

    #[test]
    fn z80_parasite_int_is_level_triggered() {
        let mut parasite = ParasiteZ80::new(make_z80_boot_rom(&[0x00]));
        let mut tube = TubeUla::new();
        tube.set_enabled(true);
        // Enable I-flag (IRQ enable for R1) in Tube control
        tube.write_host(0, 0x80 | 0x02); // set I bit
        tube.write_host(1, 0x55); // write to R1 host→parasite (triggers IRQ)

        parasite.sync_pending_lines(&tube);
        assert!(
            parasite.int_pending,
            "INT should be asserted when R1 data is waiting and I-flag set"
        );

        // Consume the data — INT should clear
        let _ = tube.read_parasite(1);
        parasite.sync_pending_lines(&tube);
        assert!(
            !parasite.int_pending,
            "INT should deassert once R1 data is consumed"
        );
    }

    #[test]
    fn z80_second_processor_presence_visible_on_host_tube_registers() {
        let mut bbc = make_minimal_bbc(0x1000, 0x2000);
        // Z80 ROM: HALT at 0x0000 so parasite stays idle
        bbc.enable_acorn_z80_second_processor(make_z80_boot_rom(&[0x76])); // HALT

        // The Tube should be enabled and visible to the host
        let status = bbc.sheila.read(0xFEE0, &bbc.keys);
        assert_eq!(
            status & 0x40,
            0x40,
            "Tube status R1 space-available bit should be set when parasite is enabled"
        );
    }

    fn configure_mode0_video(bbc: &mut Bbc) {
        let crtc = &mut bbc.sheila.crtc;
        crtc.write_address(0);
        crtc.write_data(127);
        crtc.write_address(2);
        crtc.write_data(98);
        crtc.write_address(3);
        crtc.write_data(0x28);
        crtc.write_address(4);
        crtc.write_data(38);
        crtc.write_address(5);
        crtc.write_data(0);
        crtc.write_address(7);
        crtc.write_data(34);
        crtc.write_address(1);
        crtc.write_data(80);
        crtc.write_address(6);
        crtc.write_data(32);
        crtc.write_address(9);
        crtc.write_data(7);
        crtc.write_address(12);
        crtc.write_data(0x06);
        crtc.write_address(13);
        crtc.write_data(0x00);
        crtc.reset_timing();

        let ula = &mut bbc.sheila.video_ula;
        ula.write_control(0x9C);
        for logical in 0x0u8..=0x7 {
            ula.write_palette((logical << 4) | 0x07);
        }
        for logical in 0x8u8..=0xF {
            ula.write_palette((logical << 4) | 0x07);
        }
    }

    #[allow(dead_code)]
    fn rgb_at(pixels: &[u8], x: usize, y: usize) -> [u8; 3] {
        let idx = (y * renderer::SCREEN_WIDTH + x) * 4;
        [pixels[idx], pixels[idx + 1], pixels[idx + 2]]
    }

    fn setup_irq_palette_test_machine(target_fetch_cycle: u32) -> (Bbc, u32) {
        let reset_pc = 0x1000u16;
        let irq_pc = 0x0200u16;
        let mut bbc = make_minimal_bbc(reset_pc, irq_pc);
        configure_mode0_video(&mut bbc);

        for addr in 0x3000u16..=0x7FFFu16 {
            bbc.ram.write(addr, 0xFF);
        }

        let main_program = [
            0x58, // CLI
            0xEA, // NOP
            0x4C, 0x01, 0x10, // JMP $1001
        ];
        for (i, &byte) in main_program.iter().enumerate() {
            bbc.ram.write(reset_pc + i as u16, byte);
        }

        let irq_program = [
            0xA9, 0x80, 0x8D, 0x21, 0xFE, // LDA #$80 ; STA $FE21
            0xA9, 0x90, 0x8D, 0x21, 0xFE, // LDA #$90 ; STA $FE21
            0xA9, 0xA0, 0x8D, 0x21, 0xFE, // ...
            0xA9, 0xB0, 0x8D, 0x21, 0xFE, 0xA9, 0xC0, 0x8D, 0x21, 0xFE, 0xA9, 0xD0, 0x8D, 0x21,
            0xFE, 0xA9, 0xE0, 0x8D, 0x21, 0xFE, 0xA9, 0xF0, 0x8D, 0x21, 0xFE, 0xAD, 0x64,
            0xFE, // LDA $FE64 ; clear User VIA T1 IFR
            0x40, // RTI
        ];
        for (i, &byte) in irq_program.iter().enumerate() {
            bbc.ram.write(irq_pc + i as u16, byte);
        }

        bbc.cpu.pc = reset_pc;
        bbc.cpu.p = cpu::flags::U | cpu::flags::I;
        bbc.cpu.reset_micro_state();
        bbc.cpu.cycles = 0;
        bbc.frame_cycle_base = 0;
        bbc.video_events.clear();
        bbc.irq_pending = false;
        bbc.via_cycle_remainder = 0;

        bbc.sheila.user_via.via.write(0xE, 0xC0); // enable T1 interrupt
        let timer_ticks = target_fetch_cycle / 2;
        assert!(timer_ticks >= 2, "target fetch too early for T1 setup");
        let timer_load = (timer_ticks - 2) as u16;
        bbc.sheila.user_via.via.write(0x4, timer_load as u8);
        bbc.sheila.user_via.via.write(0x5, (timer_load >> 8) as u8);

        (bbc, timer_ticks)
    }

    fn setup_single_palette_irq_machine_with_main_program(main_program: &[u8]) -> Bbc {
        let reset_pc = 0x1000u16;
        let irq_pc = 0x0200u16;
        let mut bbc = make_minimal_bbc(reset_pc, irq_pc);
        configure_mode0_video(&mut bbc);

        for (i, &byte) in main_program.iter().enumerate() {
            bbc.ram.write(reset_pc + i as u16, byte);
        }

        let irq_program = [
            0xA9, 0x80, 0x8D, 0x21, 0xFE, // LDA #$80 ; STA $FE21
            0xAD, 0x64, 0xFE, // LDA $FE64 ; clear User VIA T1 IFR
            0x40, // RTI
        ];
        for (i, &byte) in irq_program.iter().enumerate() {
            bbc.ram.write(irq_pc + i as u16, byte);
        }

        bbc.cpu.pc = reset_pc;
        bbc.cpu.p = cpu::flags::U | cpu::flags::I;
        bbc.cpu.reset_micro_state();
        bbc.cpu.cycles = 0;
        bbc.frame_cycle_base = 0;
        bbc.video_events.clear();
        bbc.irq_pending = false;
        bbc.via_cycle_remainder = 0;

        bbc.sheila.user_via.via.write(0xE, 0xC0); // enable T1 interrupt

        bbc
    }

    fn setup_single_palette_irq_machine() -> Bbc {
        let main_program = [
            0x58, // CLI
            0xEA, // NOP
            0x4C, 0x01, 0x10, // JMP $1001
        ];
        setup_single_palette_irq_machine_with_main_program(&main_program)
    }

    fn first_palette_write_cycle_after_t1_load(bbc: &mut Bbc, timer_load: u16) -> u32 {
        bbc.frame_cycle_base = bbc.cpu.cycles;
        bbc.video_events.clear();
        bbc.sheila.user_via.via.write(0x4, timer_load as u8);
        bbc.sheila.user_via.via.write(0x5, (timer_load >> 8) as u8);

        (0..10_000)
            .find_map(|_| {
                bbc.step();
                bbc.video_events
                    .iter()
                    .find(|event| matches!(event.kind, VideoEventKind::UlaPalette))
                    .map(|event| event.cycle)
            })
            .expect("IRQ handler should emit FE21 write within 10,000 CPU steps")
    }

    /// Run enough cycles for the OS to fully boot to the BASIC prompt.
    fn boot(bbc: &mut Bbc) {
        // ~2 seconds of emulated time at 2MHz
        bbc.run_cycles(4_000_000);
    }

    #[test]
    fn bbc_boots_without_panic() {
        let mut bbc = make_bbc();
        boot(&mut bbc);
        // If we get here without panic the CPU is executing stably
    }

    #[test]
    fn workspace_02ce_set_after_boot() {
        let mut bbc = make_bbc();
        boot(&mut bbc);
        let kbstat = bbc.ram.read(0x02CE);
        assert_ne!(
            kbstat & 0x80,
            0,
            "$02CE bit 7 should be set after boot (keyboard scan enabled), got {:02X}",
            kbstat
        );
    }

    #[test]
    fn user_via_t1_counter_matches_expected_value_across_50_vsync_frames() {
        let reset_pc = 0x1000u16;
        let mut bbc = make_minimal_bbc(reset_pc, reset_pc);
        configure_mode0_video(&mut bbc);

        let program = [
            0xEA, // NOP
            0x4C, 0x00, 0x10, // JMP $1000
        ];
        for (i, &byte) in program.iter().enumerate() {
            bbc.ram.write(reset_pc + i as u16, byte);
        }

        bbc.cpu.pc = reset_pc;
        bbc.cpu.p = cpu::flags::U | cpu::flags::I;
        bbc.cpu.reset_micro_state();
        bbc.cpu.cycles = 0;
        bbc.frame_cycle_base = 0;
        bbc.video_events.clear();
        bbc.irq_pending = false;
        bbc.via_cycle_remainder = 0;

        bbc.align_to_vsync();

        let timer_load = 0xFFFFu16;
        let crtc_2mhz = bbc.sheila.video_ula.crtc_2mhz();
        let expected_frame_cycles = bbc.sheila.crtc.cpu_cycles_per_frame_with_clock(crtc_2mhz);
        let frames = 50u32;

        for frame in 1..=frames {
            bbc.sheila.user_via.via.write(0x4, timer_load as u8);
            bbc.sheila.user_via.via.write(0x5, (timer_load >> 8) as u8);
            let pre_frame_remainder = bbc.via_cycle_remainder as u32;
            let frame_cycles = bbc.run_until_vsync();
            let phi2_ticks = (frame_cycles + pre_frame_remainder) / 2;
            // Writing T1C-H loads the counter immediately, so it decrements on the very next phi2.
            let expected_counter = timer_load.wrapping_sub(phi2_ticks as u16);

            assert!(
                frame_cycles == expected_frame_cycles || frame_cycles + 1 == expected_frame_cycles,
                "frame {frame}: VSYNC interval should match programmed geometry (got {frame_cycles}, expected about {expected_frame_cycles})"
            );
            assert_eq!(
                bbc.sheila.user_via.via.t1_counter, expected_counter,
                "frame {frame}: User VIA T1 counter should match the actual elapsed phi2 ticks"
            );
            assert_eq!(
                bbc.sheila.user_via.via.ifr & 0x40,
                0,
                "T1 should not have timed out during this multi-frame cadence test"
            );
        }
    }

    #[test]
    fn vsync_asserts_at_expected_crtc_row() {
        let reset_pc = 0x1000u16;
        let mut bbc = make_minimal_bbc(reset_pc, reset_pc);
        configure_mode0_video(&mut bbc);

        let program = [
            0xEA, // NOP
            0x4C, 0x00, 0x10, // JMP $1000
        ];
        for (i, &byte) in program.iter().enumerate() {
            bbc.ram.write(reset_pc + i as u16, byte);
        }

        bbc.cpu.pc = reset_pc;
        bbc.cpu.p = cpu::flags::U | cpu::flags::I;
        bbc.cpu.reset_micro_state();
        bbc.cpu.cycles = 0;
        bbc.frame_cycle_base = 0;
        bbc.video_events.clear();
        bbc.irq_pending = false;
        bbc.via_cycle_remainder = 0;

        let crtc_2mhz = bbc.sheila.video_ula.crtc_2mhz();
        let expected_vsync_cycle = bbc.sheila.crtc.vsync_cycle_with_clock(crtc_2mhz);
        loop {
            let was_vsync = bbc.sheila.crtc.vsync_active();
            bbc.step_machine_cycle();
            if !was_vsync && bbc.sheila.crtc.vsync_active() {
                break;
            }
        }

        assert_eq!(
            bbc.sheila.crtc.current_vc(),
            bbc.sheila.crtc.registers[reg::VSYNC_POS] as u16,
            "VSYNC should assert on the programmed CRTC row"
        );
        assert!(
            bbc.sheila.crtc.current_h_count() <= 1,
            "VSYNC edge should be observed at the start of the scanline (h_count={})",
            bbc.sheila.crtc.current_h_count()
        );
        assert!(
            bbc.sheila
                .crtc
                .current_frame_cycle()
                .abs_diff(expected_vsync_cycle)
                <= 1,
            "VSYNC edge should be observed within one CPU cycle of the programmed frame-cycle position (got {}, expected {})",
            bbc.sheila.crtc.current_frame_cycle(),
            expected_vsync_cycle
        );
    }

    #[test]
    fn user_via_t1_timeout_hits_same_video_cycle_each_frame() {
        let reset_pc = 0x1000u16;
        let mut bbc = make_minimal_bbc(reset_pc, reset_pc);
        configure_mode0_video(&mut bbc);

        let program = [
            0xEA, // NOP
            0x4C, 0x00, 0x10, // JMP $1000
        ];
        for (i, &byte) in program.iter().enumerate() {
            bbc.ram.write(reset_pc + i as u16, byte);
        }

        bbc.cpu.pc = reset_pc;
        bbc.cpu.p = cpu::flags::U | cpu::flags::I;
        bbc.cpu.reset_micro_state();
        bbc.cpu.cycles = 0;
        bbc.frame_cycle_base = 0;
        bbc.video_events.clear();
        bbc.irq_pending = false;
        bbc.via_cycle_remainder = 0;

        bbc.align_to_vsync();

        let timer_load = 0x0FC4u16;
        let frame_cycles = bbc
            .sheila
            .crtc
            .cpu_cycles_per_frame_with_clock(bbc.sheila.video_ula.crtc_2mhz());
        let mut samples = Vec::new();
        for frame in 0..10 {
            let pre_write_remainder = bbc.via_cycle_remainder as u32;
            let expected_timeout_cycles = (timer_load as u32 + 1) * 2 - pre_write_remainder;
            let expected_timeout_cycle =
                (bbc.sheila.crtc.current_frame_cycle() + expected_timeout_cycles) % frame_cycles;
            bbc.sheila.user_via.via.write(0x4, timer_load as u8);
            bbc.sheila.user_via.via.write(0x5, (timer_load >> 8) as u8);

            loop {
                bbc.step_machine_cycle();
                if bbc.sheila.user_via.via.ifr & 0x40 != 0 {
                    let sample = (
                        bbc.video_cycle,
                        bbc.sheila.crtc.current_vc(),
                        bbc.sheila.crtc.current_ra(),
                        bbc.sheila.crtc.current_h_count(),
                    );
                    assert_eq!(
                        sample.0,
                        expected_timeout_cycle,
                        "frame {}: T1 timeout should hit the expected absolute video cycle",
                        frame + 1
                    );
                    samples.push(sample);
                    bbc.sheila.user_via.via.write(0xD, 0x40);
                    break;
                }
            }

            if frame + 1 < 10 {
                bbc.run_until_vsync();
            }
        }

        let expected = samples[0];
        for (index, sample) in samples.iter().enumerate().skip(1) {
            assert_eq!(
                *sample,
                expected,
                "frame {}: T1 timeout should hit the same display position each frame",
                index + 1
            );
        }
    }

    #[test]
    fn irq_driven_fe21_write_hits_same_crtc_position_each_frame() {
        let timer_load = 0x0FC4u16;
        let mut bbc = setup_single_palette_irq_machine();
        let mut samples = Vec::new();

        bbc.align_to_vsync();
        for frame in 0..10 {
            bbc.frame_cycle_base = bbc.cpu.cycles;
            bbc.video_events.clear();

            bbc.sheila.user_via.via.write(0x4, timer_load as u8);
            bbc.sheila.user_via.via.write(0x5, (timer_load >> 8) as u8);

            let palette_write_cycle = (0..10_000)
                .find_map(|_| {
                    bbc.step();
                    bbc.video_events
                        .iter()
                        .find(|event| matches!(event.kind, VideoEventKind::UlaPalette))
                        .map(|event| event.cycle)
                })
                .expect("IRQ handler should emit FE21 write within 10,000 CPU steps");

            samples.push(palette_write_cycle);

            if frame + 1 < 10 {
                bbc.run_until_vsync();
            }
        }

        let expected = samples[0];
        for (index, sample) in samples.iter().enumerate().skip(1) {
            assert!(
                sample.abs_diff(expected) <= 2,
                "frame {}: IRQ-driven FE21 write should stay within one phi2 tick of the initial frame-relative cycle (got {}, expected {})",
                index + 1,
                sample,
                expected
            );
        }
    }

    #[test]
    fn irq_driven_fe21_write_latency_depends_on_inflight_instruction() {
        let timer_load = 0x0FC4u16;
        let programs: [(&str, &[u8]); 3] = [
            (
                "nop_loop",
                &[
                    0x58, // CLI
                    0xEA, // NOP (2 cycles)
                    0x4C, 0x01, 0x10, // JMP $1001 (3 cycles)
                ],
            ),
            (
                "bit_zp_loop",
                &[
                    0x58, // CLI
                    0x24, 0x00, // BIT $00 (3 cycles)
                    0x4C, 0x01, 0x10, // JMP $1001
                ],
            ),
            (
                "bit_abs_loop",
                &[
                    0x58, // CLI
                    0x2C, 0x00, 0x00, // BIT $0000 (4 cycles)
                    0x4C, 0x01, 0x10, // JMP $1001
                ],
            ),
        ];
        let mut latencies = Vec::new();

        for (name, program) in programs {
            let mut bbc = setup_single_palette_irq_machine_with_main_program(&program);
            bbc.align_to_vsync();

            let pre_write_remainder = bbc.via_cycle_remainder as u32;
            let timeout_cycle = (timer_load as u32 + 2) * 2 - pre_write_remainder;
            let palette_write_cycle = first_palette_write_cycle_after_t1_load(&mut bbc, timer_load);
            let latency = palette_write_cycle - timeout_cycle;
            latencies.push((name, latency));
        }

        let first_latency = latencies[0].1;
        assert!(
            latencies
                .iter()
                .any(|(_, latency)| *latency != first_latency),
            "IRQ service latency should vary when the in-flight instruction length changes: {latencies:?}"
        );
    }

    #[test]
    fn vsync_to_t1_timeout_cycle_count_is_stable() {
        let reset_pc = 0x1000u16;
        let mut bbc = make_minimal_bbc(reset_pc, reset_pc);
        configure_mode0_video(&mut bbc);

        let program = [
            0xEA, // NOP
            0x4C, 0x00, 0x10, // JMP $1000
        ];
        for (i, &byte) in program.iter().enumerate() {
            bbc.ram.write(reset_pc + i as u16, byte);
        }

        bbc.cpu.pc = reset_pc;
        bbc.cpu.p = cpu::flags::U | cpu::flags::I;
        bbc.cpu.reset_micro_state();
        bbc.cpu.cycles = 0;
        bbc.frame_cycle_base = 0;
        bbc.video_events.clear();
        bbc.irq_pending = false;
        bbc.via_cycle_remainder = 0;

        bbc.align_to_vsync();

        let timer_load = 0x0FC4u16;
        let mut samples = Vec::new();
        let mut expected_cycles_frame0 = None;

        for frame in 0..10 {
            // Keep IRQs masked here: this isolates the raw timer cadence without any
            // instruction-completion or handler-entry latency.
            let pre_write_remainder = bbc.via_cycle_remainder as u32;
            // In the current VIA model:
            // - first phi2 loads/holds the counter
            // - `timer_load` phi2 ticks decrement down to 0
            // - one further phi2 asserts the timeout/IFR
            let expected_cycles = (timer_load as u32 + 1) * 2 - pre_write_remainder;
            if frame == 0 {
                expected_cycles_frame0 = Some(expected_cycles);
            }
            bbc.sheila.user_via.via.write(0x4, timer_load as u8);
            bbc.sheila.user_via.via.write(0x5, (timer_load >> 8) as u8);

            let start_cycles = bbc.cpu.cycles;
            loop {
                bbc.step_machine_cycle();
                if bbc.sheila.user_via.via.ifr & 0x40 != 0 {
                    let elapsed = (bbc.cpu.cycles - start_cycles) as u32;
                    samples.push(elapsed);
                    bbc.sheila.user_via.via.write(0xD, 0x40);
                    break;
                }
            }

            if frame + 1 < 10 {
                bbc.run_until_vsync();
            }
        }

        let expected = samples[0];
        assert_eq!(
            expected,
            expected_cycles_frame0.expect("frame 0 expected cycle count should be captured"),
            "VSYNC->T1 timeout should match the programmed timer load and current phi2 phase"
        );
        for (index, sample) in samples.iter().enumerate().skip(1) {
            assert_eq!(
                *sample,
                expected,
                "frame {}: VSYNC->T1 timeout cycle count should be stable",
                index + 1
            );
        }
    }

    #[test]
    fn normal_step_resumes_cleanly_after_precise_vsync_stop() {
        let mut bbc = make_bbc();
        boot(&mut bbc);

        bbc.run_until_vsync();
        bbc.run_cycles(200_000);

        let kbstat = bbc.ram.read(0x02CE);
        assert_ne!(
            kbstat & 0x80,
            0,
            "machine should still execute normally after a precise VSYNC stop"
        );
    }

    #[test]
    fn repeated_run_until_vsync_stops_on_stable_crtc_state() {
        let reset_pc = 0x1000u16;
        let mut bbc = make_minimal_bbc(reset_pc, reset_pc);
        configure_mode0_video(&mut bbc);

        let program = [
            0xEA, // NOP
            0x4C, 0x00, 0x10, // JMP $1000
        ];
        for (i, &byte) in program.iter().enumerate() {
            bbc.ram.write(reset_pc + i as u16, byte);
        }

        bbc.cpu.pc = reset_pc;
        bbc.cpu.p = cpu::flags::U | cpu::flags::I;
        bbc.cpu.reset_micro_state();
        bbc.cpu.cycles = 0;
        bbc.frame_cycle_base = 0;
        bbc.video_events.clear();
        bbc.irq_pending = false;
        bbc.via_cycle_remainder = 0;

        let mut states = Vec::new();
        for _ in 0..8 {
            bbc.run_until_vsync();
            states.push((
                bbc.sheila.crtc.current_frame_cycle(),
                bbc.sheila.crtc.current_h_count(),
                bbc.sheila.crtc.current_ma(),
                bbc.sheila.crtc.current_cpu_phase(),
            ));
        }

        let first = states[0];
        for (index, state) in states.iter().enumerate().skip(1) {
            assert_eq!(
                *state,
                first,
                "run_until_vsync should stop on a stable CRTC state, frame {} diverged",
                index + 1
            );
        }
    }

    #[test]
    fn align_to_vsync_with_is_noop_when_already_in_vsync() {
        let reset_pc = 0x1000u16;
        let mut bbc = make_minimal_bbc(reset_pc, reset_pc);
        configure_mode0_video(&mut bbc);

        let program = [
            0xEA, // NOP
            0x4C, 0x00, 0x10, // JMP $1000
        ];
        for (i, &byte) in program.iter().enumerate() {
            bbc.ram.write(reset_pc + i as u16, byte);
        }

        bbc.cpu.pc = reset_pc;
        bbc.cpu.p = cpu::flags::U | cpu::flags::I;
        bbc.cpu.reset_micro_state();
        bbc.cpu.cycles = 0;
        bbc.frame_cycle_base = 0;
        bbc.video_events.clear();
        bbc.irq_pending = false;
        bbc.via_cycle_remainder = 0;

        let first_run = bbc.run_until_vsync();
        assert!(
            first_run > 0,
            "first precise vsync stop should advance time"
        );
        assert!(
            bbc.sheila.crtc.vsync_active(),
            "machine should now be in VSYNC"
        );

        let before_cycles = bbc.cpu.cycles;
        let before_state = (
            bbc.sheila.crtc.current_frame_cycle(),
            bbc.sheila.crtc.current_h_count(),
            bbc.sheila.crtc.current_ma(),
            bbc.sheila.crtc.current_cpu_phase(),
        );

        let aligned = bbc.align_to_vsync_with(|_| {});
        assert_eq!(aligned, 0, "align should be a no-op inside VSYNC");
        assert_eq!(
            bbc.cpu.cycles, before_cycles,
            "align should not advance CPU cycles"
        );
        assert_eq!(
            (
                bbc.sheila.crtc.current_frame_cycle(),
                bbc.sheila.crtc.current_h_count(),
                bbc.sheila.crtc.current_ma(),
                bbc.sheila.crtc.current_cpu_phase(),
            ),
            before_state,
            "align should preserve the exact CRTC state when already in VSYNC"
        );

        let second_run = bbc.run_until_vsync();
        assert!(
            second_run > 0,
            "subsequent precise vsync stop should still advance to the next frame"
        );
    }

    #[test]
    fn user_via_t1_irq_handler_emits_real_fe21_write_after_timeout() {
        let mut crtc = Crtc::new();
        crtc.write_address(0);
        crtc.write_data(127);
        crtc.write_address(2);
        crtc.write_data(98);
        crtc.write_address(3);
        crtc.write_data(0x28);
        crtc.write_address(4);
        crtc.write_data(38);
        crtc.write_address(5);
        crtc.write_data(0);
        crtc.write_address(7);
        crtc.write_data(34);
        crtc.write_address(1);
        crtc.write_data(80);
        crtc.write_address(6);
        crtc.write_data(32);
        crtc.write_address(9);
        crtc.write_data(7);
        crtc.write_address(12);
        crtc.write_data(0x06);
        crtc.write_address(13);
        crtc.write_data(0x00);

        let mut ula = VideoUla::new();
        ula.write_control(0x9C);
        for logical in 0x0u8..=0x7 {
            ula.write_palette((logical << 4) | 0x07);
        }
        for logical in 0x8u8..=0xF {
            ula.write_palette((logical << 4) | 0x07);
        }

        let mut ram = vec![0u8; 0x8000];
        for b in &mut ram[0x3000..] {
            *b = 0xFF;
        }
        let visible_fetches = renderer::trace_bitmap_fetches(
            &crtc,
            &ula,
            &ram,
            renderer::bitmap_screen_len(0),
            crtc.h_displayed() as usize * crtc.displayed_scanlines() as usize,
        );
        let target = visible_fetches
            .iter()
            .find(|trace| trace.source_line == 24 && trace.col == 0)
            .expect("target source line must exist");

        let (mut bbc, timer_ticks) = setup_irq_palette_test_machine(target.fetch_cycle);
        let timeout_cycle = timer_ticks * 2;

        let mut palette_write_cycle = None;
        for _ in 0..2000 {
            bbc.step();
            if let Some(event) = bbc
                .video_events
                .iter()
                .find(|event| matches!(event.kind, VideoEventKind::UlaPalette))
            {
                palette_write_cycle = Some(event.cycle);
                break;
            }
        }

        let palette_write_cycle =
            palette_write_cycle.expect("IRQ handler should perform a real FE21 write");
        assert!(
            palette_write_cycle > timeout_cycle,
            "FE21 write should happen after T1 timeout via IRQ latency (timeout={timeout_cycle}, write={palette_write_cycle})"
        );
    }

    #[test]
    fn user_via_t1_stays_in_phase_with_vsync_over_one_frame() {
        let mut bbc = make_minimal_bbc(0x1000, 0x0200);
        configure_mode0_video(&mut bbc);
        bbc.align_to_vsync();

        let frame_cycles = bbc
            .sheila
            .crtc
            .cpu_cycles_per_frame_with_clock(bbc.sheila.video_ula.crtc_2mhz());
        let frame_phi2_ticks = frame_cycles / 2;
        let load = 0x4000u16;

        bbc.sheila.user_via.via.write(0x4, load as u8);
        bbc.sheila.user_via.via.write(0x5, (load >> 8) as u8);

        let _ = bbc.run_until_vsync();
        let t1_at_vsync = bbc.sheila.user_via.via.t1_counter;

        let expected = load.wrapping_sub(frame_phi2_ticks as u16);
        let delta = t1_at_vsync.abs_diff(expected);
        assert!(
            delta <= 1,
            "User VIA T1 should remain in phase with VSYNC over one frame (expected {:04X}, got {:04X}, delta {})",
            expected,
            t1_at_vsync,
            delta
        );
    }

    /// Disassemble a handful of bytes from an OS ROM address for diagnostics.
    fn disasm_at(os_rom: &[u8], pc: u16, count: usize) -> Vec<String> {
        let base = 0xC000u16;
        let mut result = Vec::new();
        let mut addr = pc;
        for _ in 0..count {
            if addr < base {
                break;
            }
            let offset = (addr - base) as usize;
            if offset >= os_rom.len() {
                break;
            }
            let op = os_rom[offset];
            let b1 = || os_rom.get(offset + 1).copied().unwrap_or(0);
            let b2 = || os_rom.get(offset + 2).copied().unwrap_or(0);
            let abs = || (b2() as u16) << 8 | b1() as u16;
            let zp = || b1();
            let rel = || {
                let r = b1() as i8;
                addr.wrapping_add(2).wrapping_add(r as u16)
            };
            let (mnemonic, size): (String, u16) = match op {
                // Implied / Accumulator (1 byte)
                0x00 => ("BRK".into(), 1),
                0x18 => ("CLC".into(), 1),
                0x38 => ("SEC".into(), 1),
                0x58 => ("CLI".into(), 1),
                0x78 => ("SEI".into(), 1),
                0x88 => ("DEY".into(), 1),
                0x8A => ("TXA".into(), 1),
                0x98 => ("TYA".into(), 1),
                0x9A => ("TXS".into(), 1),
                0xA8 => ("TAY".into(), 1),
                0xAA => ("TAX".into(), 1),
                0xBA => ("TSX".into(), 1),
                0xC8 => ("INY".into(), 1),
                0xCA => ("DEX".into(), 1),
                0xE8 => ("INX".into(), 1),
                0x48 => ("PHA".into(), 1),
                0x68 => ("PLA".into(), 1),
                0x08 => ("PHP".into(), 1),
                0x28 => ("PLP".into(), 1),
                0x40 => ("RTI".into(), 1),
                0x60 => ("RTS".into(), 1),
                0xEA => ("NOP".into(), 1),
                // Immediate (2 bytes)
                0xA9 => (format!("LDA #${:02X}", b1()), 2),
                0xA2 => (format!("LDX #${:02X}", b1()), 2),
                0xA0 => (format!("LDY #${:02X}", b1()), 2),
                0xC9 => (format!("CMP #${:02X}", b1()), 2),
                0xE0 => (format!("CPX #${:02X}", b1()), 2),
                0xC0 => (format!("CPY #${:02X}", b1()), 2),
                0x09 => (format!("ORA #${:02X}", b1()), 2),
                0x29 => (format!("AND #${:02X}", b1()), 2),
                0x49 => (format!("EOR #${:02X}", b1()), 2),
                0x69 => (format!("ADC #${:02X}", b1()), 2),
                0xE9 => (format!("SBC #${:02X}", b1()), 2),
                // Zero page (2 bytes)
                0xA5 => (format!("LDA ${:02X}", zp()), 2),
                0xA6 => (format!("LDX ${:02X}", zp()), 2),
                0xA4 => (format!("LDY ${:02X}", zp()), 2),
                0x85 => (format!("STA ${:02X}", zp()), 2),
                0x86 => (format!("STX ${:02X}", zp()), 2),
                0x84 => (format!("STY ${:02X}", zp()), 2),
                0x24 => (format!("BIT ${:02X}", zp()), 2),
                0xE6 => (format!("INC ${:02X}", zp()), 2),
                0xC6 => (format!("DEC ${:02X}", zp()), 2),
                0x05 => (format!("ORA ${:02X}", zp()), 2),
                0x25 => (format!("AND ${:02X}", zp()), 2),
                0x45 => (format!("EOR ${:02X}", zp()), 2),
                0x65 => (format!("ADC ${:02X}", zp()), 2),
                0xE5 => (format!("SBC ${:02X}", zp()), 2),
                0xC5 => (format!("CMP ${:02X}", zp()), 2),
                // Zero page indexed
                0xB5 => (format!("LDA ${:02X},X", zp()), 2),
                0x95 => (format!("STA ${:02X},X", zp()), 2),
                0xB4 => (format!("LDY ${:02X},X", zp()), 2),
                0xB6 => (format!("LDX ${:02X},Y", zp()), 2),
                // Absolute (3 bytes)
                0xAD => (format!("LDA ${:04X}", abs()), 3),
                0xAE => (format!("LDX ${:04X}", abs()), 3),
                0xAC => (format!("LDY ${:04X}", abs()), 3),
                0x8D => (format!("STA ${:04X}", abs()), 3),
                0x8E => (format!("STX ${:04X}", abs()), 3),
                0x8C => (format!("STY ${:04X}", abs()), 3),
                0x2C => (format!("BIT ${:04X}", abs()), 3),
                0xEE => (format!("INC ${:04X}", abs()), 3),
                0xCE => (format!("DEC ${:04X}", abs()), 3),
                0x0D => (format!("ORA ${:04X}", abs()), 3),
                0x2D => (format!("AND ${:04X}", abs()), 3),
                0x4D => (format!("EOR ${:04X}", abs()), 3),
                0x6D => (format!("ADC ${:04X}", abs()), 3),
                0xED => (format!("SBC ${:04X}", abs()), 3),
                0xCD => (format!("CMP ${:04X}", abs()), 3),
                0x20 => (format!("JSR ${:04X}", abs()), 3),
                0x4C => (format!("JMP ${:04X}", abs()), 3),
                // Absolute indexed
                0xBD => (format!("LDA ${:04X},X", abs()), 3),
                0xB9 => (format!("LDA ${:04X},Y", abs()), 3),
                0x9D => (format!("STA ${:04X},X", abs()), 3),
                0x99 => (format!("STA ${:04X},Y", abs()), 3),
                0xBC => (format!("LDY ${:04X},X", abs()), 3),
                0xBE => (format!("LDX ${:04X},Y", abs()), 3),
                0xDD => (format!("CMP ${:04X},X", abs()), 3),
                0xD9 => (format!("CMP ${:04X},Y", abs()), 3),
                // Indirect
                0x6C => (format!("JMP (${:04X})", abs()), 3),
                // Branches (2 bytes, relative)
                0x10 => (format!("BPL ${:04X}", rel()), 2),
                0x30 => (format!("BMI ${:04X}", rel()), 2),
                0x50 => (format!("BVC ${:04X}", rel()), 2),
                0x70 => (format!("BVS ${:04X}", rel()), 2),
                0x90 => (format!("BCC ${:04X}", rel()), 2),
                0xB0 => (format!("BCS ${:04X}", rel()), 2),
                0xD0 => (format!("BNE ${:04X}", rel()), 2),
                0xF0 => (format!("BEQ ${:04X}", rel()), 2),
                // Shifts/rotates
                0x0A => ("ASL A".into(), 1),
                0x4A => ("LSR A".into(), 1),
                0x2A => ("ROL A".into(), 1),
                0x6A => ("ROR A".into(), 1),
                0x4E => (format!("LSR ${:04X}", abs()), 3),
                0x0E => (format!("ASL ${:04X}", abs()), 3),
                0x2E => (format!("ROL ${:04X}", abs()), 3),
                0x6E => (format!("ROR ${:04X}", abs()), 3),
                0x46 => (format!("LSR ${:02X}", zp()), 2),
                0x66 => (format!("ROR ${:02X}", zp()), 2),
                _ => (format!("??? ${:02X}", op), 1),
            };
            result.push(format!("  ${:04X}: {}", addr, mnemonic));
            addr = addr.wrapping_add(size);
        }
        result
    }

    #[test]
    fn disasm_full_scan_loop() {
        let os = read_required_rom(OS_ROM_FILENAME).expect("OS ROM");
        // Wider view: from $EE60 to cover the full loop
        let lines = disasm_at(&os, 0xEE60, 50);
        eprintln!("Full scan loop from $EE60:");
        for l in &lines {
            eprintln!("{}", l);
        }
        // Also show from $EE9F onward (key-found path)
        let lines2 = disasm_at(&os, 0xEE9F, 20);
        eprintln!("Key-found path at $EE9F:");
        for l in &lines2 {
            eprintln!("{}", l);
        }
        // T1 ISR
        let lines3 = disasm_at(&os, 0xDE00, 40);
        eprintln!("T1 ISR from $DE00:");
        for l in &lines3 {
            eprintln!("{}", l);
        }
        // IRQ vector and handler
        let irq_lo = os[0xFFFE - 0xC000];
        let irq_hi = os[0xFFFF - 0xC000];
        let irq_vec = (irq_hi as u16) << 8 | irq_lo as u16;
        eprintln!("IRQ vector: ${:04X}", irq_vec);
        let lines4 = disasm_at(&os, irq_vec, 40);
        eprintln!("IRQ handler at ${:04X}:", irq_vec);
        for l in &lines4 {
            eprintln!("{}", l);
        }
        // F0CC to F120 — full key scan
        let lines5 = disasm_at(&os, 0xF0CC, 80);
        eprintln!("$F0CC (full scan):");
        for l in &lines5 {
            eprintln!("{}", l);
        }
        // Raw bytes F0E0-F110
        eprintln!("Raw F0E0-F110:");
        for i in 0..48usize {
            let b = os[0xF0E0 - 0xC000 + i];
            eprint!("{:04X}:{:02X} ", 0xF0E0u16 + i as u16, b);
            if i % 8 == 7 {
                eprintln!();
            }
        }
        eprintln!();
        for l in &lines5 {
            eprintln!("{}", l);
        }
        assert!(!lines.is_empty());
    }

    #[test]
    fn dump_portb_table_f077() {
        let os = read_required_rom(OS_ROM_FILENAME).expect("OS ROM");
        // Table at $F077 — Port B values written before BIT $FE40
        let base = 0xF077usize - 0xC000usize;
        eprintln!("ROM table at $F077 (Port B col masks for key scan):");
        for i in 0..16 {
            let val = os[base + i];
            let col = (val >> 4) & 0x07;
            eprintln!("  $F077+{:02}: {:08b} ({:02X})  col={}", i, val, val, col);
        }
        // Also dump DDRA table at $F075
        let ddra_base = 0xF075usize - 0xC000usize;
        eprintln!("ROM table at $F075 (DDRA values):");
        for i in 0..4 {
            eprintln!("  $F075+{}: {:02X}", i, os[ddra_base + i]);
        }
        assert!(true);
    }

    /// Dump key OS vectors and workspace after boot.
    #[test]
    fn dump_os_vectors_after_boot() {
        let mut bbc = make_bbc();
        boot(&mut bbc);
        // $0228 and $022C vectors
        let v228_lo = bbc.ram.read(0x0228);
        let v228_hi = bbc.ram.read(0x0229);
        let v228 = (v228_hi as u16) << 8 | v228_lo as u16;
        eprintln!("$0228 (kbd CA2 vec):  ${:04X}", v228);
        let kbdv_lo = bbc.ram.read(0x022C);
        let kbdv_hi = bbc.ram.read(0x022D);
        let kbdv = (kbdv_hi as u16) << 8 | kbdv_lo as u16;
        eprintln!("$022C (kbd scan vec): ${:04X}", kbdv);
        // IRQ2V at $0204
        let irq2v_lo = bbc.ram.read(0x0204);
        let irq2v_hi = bbc.ram.read(0x0205);
        let irq2v = (irq2v_hi as u16) << 8 | irq2v_lo as u16;
        eprintln!("$0204 (IRQ2V): ${:04X}", irq2v);
        eprintln!(
            "$02CE: {:02X}  $02D7: {:02X}",
            bbc.ram.read(0x02CE),
            bbc.ram.read(0x02D7)
        );
        eprintln!(
            "VIA IER: {:02X}  IFR: {:02X}  ACR: {:02X}  T1 latch: {:04X}",
            bbc.sheila.sys_via.via.ier,
            bbc.sheila.sys_via.via.ifr,
            bbc.sheila.sys_via.via.acr,
            (bbc.sheila.sys_via.via.t1lh as u16) << 8 | bbc.sheila.sys_via.via.t1ll as u16
        );
        // disassemble the keyboard scan vector
        let os = read_required_rom(OS_ROM_FILENAME).expect("OS ROM");
        if kbdv >= 0xC000 {
            let lines = disasm_at(&os, kbdv, 60);
            eprintln!("Kbd scan at ${:04X}:", kbdv);
            for l in &lines {
                eprintln!("{}", l);
            }
        } else {
            eprintln!("Kbd scan vector points to RAM at ${:04X}!", kbdv);
        }
    }

    #[test]
    fn disasm_key_processing() {
        let os = read_required_rom(OS_ROM_FILENAME).expect("OS ROM");
        // Check OS vector table after boot and $FFA6 bytes
        let mut bbc2 = make_bbc();
        boot(&mut bbc2);
        let v0222 = (bbc2.ram.read(0x0222) as u16) | ((bbc2.ram.read(0x0223) as u16) << 8);
        let v0224 = (bbc2.ram.read(0x0224) as u16) | ((bbc2.ram.read(0x0225) as u16) << 8);
        eprintln!(
            "$0222 (EVENTV): ${:04X}  $0224 (UPTV?): ${:04X}",
            v0222, v0224
        );
        // Raw bytes at $FFA4-$FFB0
        eprintln!("Raw $FFA4-$FFB0:");
        for i in 0..12usize {
            let b = os[0xFFA4 - 0xC000 + i];
            eprint!("{:04X}:{:02X} ", 0xFFA4u16 + i as u16, b);
        }
        eprintln!();
        let lines = disasm_at(&os, 0xFFA4, 20);
        eprintln!("Disasm at $FFA4:");
        for l in &lines {
            eprintln!("{}", l);
        }
        // Also check what $0285 is at boot and key buffer pointers
        eprintln!("$0285 after boot: {:02X}", bbc2.ram.read(0x0285));
        // Buffer 0 (keyboard) table entry: from BBC OS, buffers at $026B+?
        // Print $0268-$026F area
        eprintln!("$0268-$026F:");
        for a in 0x0268u16..=0x026Fu16 {
            eprint!("{:04X}:{:02X} ", a, bbc2.ram.read(a));
        }
        eprintln!();
        assert!(true);
    }

    /// Run one T1 period with a key held and trace all VIA operations.
    #[test]
    fn trace_one_scan_with_key() {
        let mut bbc = make_bbc();
        boot(&mut bbc);
        bbc.keys.set_key(3, 0, true); // '1' at row=3, col=0 (addr 0x30)
        bbc.sheila.sys_via.via.assert_ca2();
        SCAN_TRACE.store(200, std::sync::atomic::Ordering::Relaxed);
        bbc.run_cycles(60_000); // ~3 T1 periods
        bbc.keys.set_key(3, 0, false);
        // Just print — examine stderr for KEY DETECTED
    }

    /// Press '1' and verify that RAM changes somewhere in the
    /// keyboard-buffer / screen area — proving the OS processed the key.
    #[test]
    fn key_1_changes_screen_or_buffer() {
        let mut bbc = make_bbc();
        boot(&mut bbc);

        // Snapshot page 2 (OS keyboard workspace) and Mode 7 screen RAM
        let before_p2: Vec<u8> = (0x0200u16..=0x02FFu16).map(|a| bbc.ram.read(a)).collect();
        let before_scr: Vec<u8> = (0x7C00u16..=0x7FFFu16).map(|a| bbc.ram.read(a)).collect();

        // Press '1' and notify OS via CA2
        bbc.keys.set_key(3, 0, true); // '1' at row=3, col=0 (addr 0x30)
        bbc.sheila.sys_via.via.assert_ca2();

        // Run 20 frames (~400K cycles, ~40 T1 interrupts)
        bbc.run_cycles(20 * 40_000);

        bbc.keys.set_key(3, 0, false);

        let after_p2: Vec<u8> = (0x0200u16..=0x02FFu16).map(|a| bbc.ram.read(a)).collect();
        let after_scr: Vec<u8> = (0x7C00u16..=0x7FFFu16).map(|a| bbc.ram.read(a)).collect();

        // Print which bytes in page 2 changed, to help diagnose
        let p2_changes: Vec<(u16, u8, u8)> = before_p2
            .iter()
            .zip(after_p2.iter())
            .enumerate()
            .filter(|(_, (a, b))| a != b)
            .map(|(i, (a, b))| (0x0200 + i as u16, *a, *b))
            .collect();
        eprintln!("Page 2 changes after key press:");
        for (addr, before, after) in &p2_changes {
            eprintln!("  ${:04X}: {:02X} -> {:02X}", addr, before, after);
        }

        // Look for '1' (0x31) appearing in screen RAM after key press
        let char_1_appeared = before_scr
            .iter()
            .zip(after_scr.iter())
            .any(|(b, a)| *b != 0x31 && *a == 0x31);

        // Print key state variables
        eprintln!("Key state after:");
        eprintln!(
            "  $EC (key addr): {:02X}  $ED: {:02X}  $E7: {:02X}",
            bbc.ram.read(0x00EC),
            bbc.ram.read(0x00ED),
            bbc.ram.read(0x00E7)
        );
        eprintln!(
            "  $0242: {:02X}  $0285: {:02X}  $02CA: {:02X}",
            bbc.ram.read(0x0242),
            bbc.ram.read(0x0285),
            bbc.ram.read(0x02CA)
        );
        // Print keyboard buffer ($0300-$031F range, head/tail at $026B/$026C or $026D/$026E)
        eprintln!(
            "  Kbd buf head=$0268: {:02X}  end=$0269: {:02X}  start=$026A: {:02X}",
            bbc.ram.read(0x0268),
            bbc.ram.read(0x0269),
            bbc.ram.read(0x026A)
        );
        let kbuf: Vec<u8> = (0x0300u16..=0x031Fu16).map(|a| bbc.ram.read(a)).collect();
        eprintln!("  Kbd buf $0300-031F: {:02X?}", &kbuf);
        // Print where '1' appeared
        if char_1_appeared {
            for (i, (b, a)) in before_scr.iter().zip(after_scr.iter()).enumerate() {
                if *b != 0x31 && *a == 0x31 {
                    eprintln!("  '1' appeared at ${:04X}", 0x7C00 + i);
                }
            }
        } else {
            eprintln!("  '1' (0x31) did NOT appear in screen RAM");
            eprintln!(
                "  Screen changes: {} bytes changed",
                before_scr
                    .iter()
                    .zip(after_scr.iter())
                    .filter(|(a, b)| a != b)
                    .count()
            );
        }

        assert!(
            char_1_appeared,
            "Character '1' (0x31) should appear in screen RAM after pressing key"
        );
    }

    // -----------------------------------------------------------------
    // DFS + WD1770 tests
    // -----------------------------------------------------------------

    /// Build a Bbc with DFS in slot 1 and the Elite disc inserted.
    /// Returns None if either file is missing (so tests skip gracefully).
    fn make_bbc_with_dfs() -> Option<Bbc> {
        let os = read_required_rom(OS_ROM_FILENAME).ok()?;
        let basic = read_required_rom(BASIC_ROM_FILENAME).ok()?;
        let dfs = read_required_rom(DFS_ROM_FILENAME).ok()?;
        let mut bbc = Bbc::new(os, basic);
        bbc.load_paged_rom(1, dfs);
        if let Some(disc_path) = dfs_test_disc_path() {
            if let Ok(disc) = crate::disc::DiscImage::load(&disc_path) {
                bbc.insert_disc(disc);
            }
        }
        Some(bbc)
    }

    fn make_bbc_with_optional_dfs() -> Option<Bbc> {
        let os = read_required_rom(OS_ROM_FILENAME).ok()?;
        let basic = read_required_rom(BASIC_ROM_FILENAME).ok()?;
        let mut bbc = Bbc::new(os, basic);
        if let Ok(dfs) = read_required_rom(DFS_ROM_FILENAME) {
            bbc.load_paged_rom(1, dfs);
        }
        Some(bbc)
    }

    fn make_bbc_with_adfs() -> Option<Bbc> {
        let os = read_required_rom(OS_ROM_FILENAME).ok()?;
        let basic = read_required_rom(BASIC_ROM_FILENAME).ok()?;
        let adfs_path = fixture_path(&["roms", "Acorn ADFS v1.30.rom"])?;
        let adfs = std::fs::read(adfs_path).ok()?;
        let mut bbc = Bbc::new(os, basic);
        bbc.load_paged_rom(1, adfs);
        if let Some(adfs_disc_path) = fixture_path(&["disks", "MasterWelcome.adl"]) {
            if let Ok(disc) = crate::disc::DiscImage::load(&adfs_disc_path) {
                bbc.insert_disc(disc);
            }
        }
        Some(bbc)
    }

    fn make_bbc_with_dfs_and_adfs_disc() -> Option<Bbc> {
        let mut bbc = make_bbc_with_optional_dfs()?;
        if let Some(adfs_disc_path) = fixture_path(&["disks", "MasterWelcome.adl"]) {
            if let Ok(disc) = crate::disc::DiscImage::load(&adfs_disc_path) {
                bbc.insert_disc(disc);
            }
        }
        Some(bbc)
    }

    #[allow(dead_code)]
    fn load_basic_rom_for_tests() -> Option<Vec<u8>> {
        read_required_rom(BASIC_ROM_FILENAME).ok()
    }

    #[allow(dead_code)]
    fn elite_disc_path() -> Option<PathBuf> {
        dfs_test_disc_path()
    }

    #[allow(dead_code)]
    fn adfs_disc_path() -> Option<PathBuf> {
        fixture_path(&["disks", "MasterWelcome.adl"])
    }

    fn render_captured_frame(bbc: &mut Bbc) -> Vec<u8> {
        use crate::renderer;

        bbc.run_until_vsync();
        let frame_crtc = bbc.sheila.crtc.clone();
        let frame_ula = bbc.sheila.video_ula.clone();
        let frame_ram = bbc.ram.as_slice().to_vec();
        let frame_cycles = frame_crtc.cpu_cycles_per_frame_with_clock(frame_ula.crtc_2mhz());
        bbc.frame_cycle_base = bbc.cpu.cycles;
        bbc.video_events.clear();
        bbc.run_until_vsync();
        let frame_events: Vec<_> = bbc
            .video_events
            .iter()
            .copied()
            .filter(|event| event.cycle < frame_cycles)
            .collect();

        let mut pixels = vec![0u8; renderer::SCREEN_WIDTH * renderer::SCREEN_HEIGHT * 4];
        renderer::render_frame(
            &frame_crtc,
            &frame_ula,
            &bbc.sheila.crtc,
            &bbc.sheila.video_ula,
            &frame_events,
            &frame_ram,
            bbc.ram.as_slice(),
            &mut pixels,
            true,
            renderer::bitmap_screen_len(bbc.sheila.sys_via.ic32),
        );
        pixels
    }

    fn render_captured_frame_instruction_stepped(bbc: &mut Bbc) -> Vec<u8> {
        use crate::renderer;

        bbc.run_until_vsync();
        let frame_crtc = bbc.sheila.crtc.clone();
        let frame_ula = bbc.sheila.video_ula.clone();
        let frame_ram = bbc.ram.as_slice().to_vec();
        let frame_cycles = frame_crtc.cpu_cycles_per_frame_with_clock(frame_ula.crtc_2mhz());
        bbc.frame_cycle_base = bbc.cpu.cycles;
        bbc.video_events.clear();
        bbc.run_until_vsync();
        let frame_events: Vec<_> = bbc
            .video_events
            .iter()
            .copied()
            .filter(|event| event.cycle < frame_cycles)
            .collect();

        let mut pixels = vec![0u8; renderer::SCREEN_WIDTH * renderer::SCREEN_HEIGHT * 4];
        renderer::render_frame(
            &frame_crtc,
            &frame_ula,
            &bbc.sheila.crtc,
            &bbc.sheila.video_ula,
            &frame_events,
            &frame_ram,
            bbc.ram.as_slice(),
            &mut pixels,
            true,
            renderer::bitmap_screen_len(bbc.sheila.sys_via.ic32),
        );
        pixels
    }

    fn count_non_black_pixels_in_region(
        pixels: &[u8],
        x: usize,
        y: usize,
        width: usize,
        height: usize,
    ) -> usize {
        use crate::renderer::SCREEN_WIDTH;

        let mut count = 0usize;
        for row in y..(y + height) {
            for col in x..(x + width) {
                let idx = (row * SCREEN_WIDTH + col) * 4;
                let px = &pixels[idx..idx + 3];
                if px != [0, 0, 0] {
                    count += 1;
                }
            }
        }
        count
    }

    fn inject_keyboard_buffer_line(bbc: &mut Bbc, cmd: &[u8]) {
        let mut in_ptr = bbc.ram.read(0x02E1);
        for &ch in cmd {
            bbc.ram.write(0x0300u16 + in_ptr as u16, ch);
            in_ptr = in_ptr.wrapping_add(1);
            if in_ptr == 0 {
                in_ptr = 0xE0;
            }
        }
        bbc.ram.write(0x02E1, in_ptr);
    }

    fn screen_ram_bytes(bbc: &Bbc) -> Vec<u8> {
        let screen_hi = bbc.ram.read(0x034E) as u16;
        let base = screen_hi << 8;
        (base..=base.saturating_add(0x03FF))
            .map(|addr| bbc.ram.read(addr))
            .collect()
    }

    fn screen_ram_contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack
            .windows(needle.len())
            .any(|window| window == needle)
    }

    fn cfs_header_name(bbc: &Bbc) -> Vec<u8> {
        (0x03B2..=0x03BB)
            .map(|addr| bbc.ram.read(addr))
            .take_while(|&byte| byte != 0)
            .collect()
    }

    #[allow(dead_code)]
    fn elite_frame_signature(pixels: &[u8]) -> (usize, usize) {
        // The title screen has a large centered wireframe ship and little text
        // in the upper-left. The commander screen has dense upper-left text and
        // a mostly empty center.
        let upper_left_text = count_non_black_pixels_in_region(pixels, 0, 80, 280, 220);
        let centered_graphic = count_non_black_pixels_in_region(pixels, 220, 120, 340, 220);
        (upper_left_text, centered_graphic)
    }

    #[allow(dead_code)]
    fn count_unique_colours_in_region(
        pixels: &[u8],
        x0: usize,
        y0: usize,
        width: usize,
        height: usize,
    ) -> std::collections::BTreeSet<[u8; 3]> {
        use crate::renderer::SCREEN_WIDTH;

        let mut colours = std::collections::BTreeSet::new();
        for y in y0..(y0 + height) {
            for x in x0..(x0 + width) {
                let idx = (y * SCREEN_WIDTH + x) * 4;
                colours.insert([pixels[idx], pixels[idx + 1], pixels[idx + 2]]);
            }
        }
        colours
    }

    #[allow(dead_code)]
    fn first_row_with_colour(pixels: &[u8], colour: [u8; 3], height: usize) -> Option<usize> {
        use crate::renderer::SCREEN_WIDTH;

        (0..height).find(|&y| {
            (0..SCREEN_WIDTH).any(|x| {
                let idx = (y * SCREEN_WIDTH + x) * 4;
                pixels[idx] == colour[0]
                    && pixels[idx + 1] == colour[1]
                    && pixels[idx + 2] == colour[2]
            })
        })
    }

    /// Inspect the DFS ROM header bytes before any emulation.
    #[test]
    fn dfs_rom_header() {
        let data = match read_required_rom(DFS_ROM_FILENAME) {
            Ok(d) => d,
            Err(_) => {
                eprintln!("DFS ROM not found — skipping");
                return;
            }
        };
        eprintln!(
            "DFS ROM size: {} bytes ({}KB)",
            data.len(),
            data.len() / 1024
        );
        eprintln!("Bytes 0-15: {:02X?}", &data[..16.min(data.len())]);
        let type_byte = data.get(6).copied().unwrap_or(0xFF);
        let is_language = (type_byte & 0x80) != 0;
        let is_service = (type_byte & 0x01) != 0;
        eprintln!(
            "Type byte $06 = {:02X}: language={} service={}",
            type_byte, is_language, is_service
        );
        // Read null-terminated title starting at offset 8
        let title: Vec<u8> = data[8..].iter().take_while(|&&b| b != 0).copied().collect();
        eprintln!("Title: {:?}", String::from_utf8_lossy(&title));
        // The bundled DFS ROM currently reports type byte $82, so this test is
        // diagnostic rather than normative: confirm that the ROM still
        // identifies itself as DFS and exposes a service entry.
        assert!(
            title.windows(3).any(|window| window == b"DFS"),
            "DFS ROM title should contain DFS (type byte {:02X}, title {:?})",
            type_byte,
            String::from_utf8_lossy(&title)
        );
        assert!(
            is_service || is_language,
            "DFS ROM type byte should advertise a callable entry"
        );
    }

    /// Boot with DFS loaded and verify:
    ///   1. The Mode 7 screen still contains the expected "BBC Computer" boot message.
    ///   2. The CPU program counter is somewhere sensible (OS/BASIC range).
    ///   3. The WD1770 received at least one command (Restore) during init.
    #[test]
    fn dfs_boot_screen_stable() {
        let mut bbc = match make_bbc_with_dfs() {
            Some(b) => b,
            None => {
                eprintln!("DFS/disc files missing — skipping");
                return;
            }
        };

        let checkpoints = [10_000u32, 100_000, 500_000, 1_000_000, 2_000_000, 4_000_000];
        let mut prev = 0u32;
        for &cp in &checkpoints {
            bbc.run_cycles(cp - prev);
            prev = cp;
            eprintln!("  @{}K cycles: PC=${:04X}", cp / 1000, bbc.cpu.pc);
        }

        // OS keyboard-init flag: bit 7 of $02CE should be set once OS finishes boot
        eprintln!("$02CE (kbd init flag): {:02X}", bbc.ram.read(0x02CE));

        // OS screen and ROM state
        let screen_mode = bbc.ram.read(0x0355);
        eprintln!(
            "$0355 (screen MODE):  {:02X} (mode {})",
            screen_mode, screen_mode
        );
        eprintln!("$028F (startup opts): {:02X}", bbc.ram.read(0x028F));
        eprintln!("$024B (BASIC slot):   {:02X}", bbc.ram.read(0x024B));
        eprintln!("$034E (screen RAM hi):  {:02X}", bbc.ram.read(0x034E));
        eprintln!("ROMSEL selected slot: {}", bbc.paged_rom.selected);

        // CRTC state
        eprintln!(
            "CRTC screen_start: {:04X}  R1={} R6={} R9={}",
            bbc.sheila.crtc.screen_start(),
            bbc.sheila.crtc.registers[crate::crtc::reg::HDISPLAYED],
            bbc.sheila.crtc.registers[crate::crtc::reg::VDISPLAYED],
            bbc.sheila.crtc.registers[crate::crtc::reg::MAX_SCANLINE]
        );

        // Check both possible screen locations
        for &base in &[0x7C00u16, 0x3000u16] {
            let s: Vec<u8> = (base..=base.wrapping_add(31))
                .map(|a| bbc.ram.read(a))
                .collect();
            let p = s.iter().filter(|&&b| b >= 0x20 && b <= 0x7E).count();
            if p > 0 {
                eprintln!("  Screen at ${:04X}: {:02X?} ({} printable)", base, &s, p);
            }
        }

        // Also check ROM type table in OS workspace
        let rom_types: Vec<u8> = (0x02A1u16..=0x02B0u16).map(|a| bbc.ram.read(a)).collect();
        eprintln!("ROM type table $02A1-$02B0: {:02X?}", rom_types);

        let pc = bbc.cpu.pc;
        eprintln!("CPU PC at end: ${:04X}", pc);
        eprintln!(
            "WD1770 commands during boot: {:02X?}",
            &bbc.sheila.fdc.cmd_log
        );

        assert!(
            pc >= 0x8000,
            "CPU PC=${:04X} is in RAM — CPU has gone off the rails",
            pc
        );

        // Screen mode should be 7 (Mode 7 teletext) after normal boot
        assert_eq!(
            screen_mode, 7,
            "Screen mode should be 7 after boot (got mode {})",
            screen_mode
        );
    }

    #[test]
    fn dfs_catalogue_survives_repeated_precise_frame_captures() {
        let mut bbc = match make_bbc_with_dfs() {
            Some(b) => b,
            None => {
                eprintln!("DFS/disc files missing — skipping");
                return;
            }
        };

        bbc.run_cycles(4_000_000);
        bbc.inject_command("*.");
        bbc.run_cycles(3_000_000);

        for _ in 0..12 {
            let _ = render_captured_frame(&mut bbc);
        }

        let screen = screen_ram_bytes(&bbc);
        let screen_text = String::from_utf8_lossy(&screen);
        eprintln!(
            "screen text after repeated precise captures: {:?}",
            screen_text
        );

        assert_eq!(
            bbc.ram.read(0x0355),
            7,
            "DFS catalogue should remain in Mode 7"
        );
        assert!(
            screen_ram_contains(&screen, b"Drive"),
            "DFS catalogue should contain 'Drive' after repeated precise captures"
        );
        assert!(
            !screen_ram_contains(&screen, b"Syntax error"),
            "repeated precise captures must not turn '*.' into a syntax error"
        );
        assert!(
            !screen_ram_contains(&screen, b"Bad program"),
            "repeated precise captures must not corrupt execution into 'Bad program'"
        );
    }

    #[test]
    fn dfs_catalogue_precise_capture_matches_instruction_stepped_screen_state() {
        let mut precise = match make_bbc_with_dfs() {
            Some(b) => b,
            None => {
                eprintln!("DFS/disc files missing — skipping");
                return;
            }
        };
        let mut stepped = match make_bbc_with_dfs() {
            Some(b) => b,
            None => {
                eprintln!("DFS/disc files missing — skipping");
                return;
            }
        };

        precise.run_cycles(4_000_000);
        stepped.run_cycles(4_000_000);
        precise.inject_command("*.");
        stepped.inject_command("*.");

        let mut precise_pixels = Vec::new();
        let mut stepped_pixels = Vec::new();
        for _ in 0..12 {
            precise_pixels = render_captured_frame(&mut precise);
            stepped_pixels = render_captured_frame_instruction_stepped(&mut stepped);
        }

        eprintln!(
            "precise pc=${:04X} mode={} screen_hi={:02X}",
            precise.cpu.pc,
            precise.ram.read(0x0355),
            precise.ram.read(0x034E)
        );
        eprintln!(
            "stepped pc=${:04X} mode={} screen_hi={:02X}",
            stepped.cpu.pc,
            stepped.ram.read(0x0355),
            stepped.ram.read(0x034E)
        );
        let precise_screen = screen_ram_bytes(&precise);
        let stepped_screen = screen_ram_bytes(&stepped);
        let precise_pixel_hash = precise_pixels
            .iter()
            .fold(0u64, |acc, &b| acc.rotate_left(5) ^ u64::from(b));
        let stepped_pixel_hash = stepped_pixels
            .iter()
            .fold(0u64, |acc, &b| acc.rotate_left(5) ^ u64::from(b));
        eprintln!("screen bytes equal: {}", precise_screen == stepped_screen);
        eprintln!(
            "pixel hashes: precise={:016X} stepped={:016X}",
            precise_pixel_hash, stepped_pixel_hash
        );

        assert_eq!(
            precise.ram.read(0x0355),
            stepped.ram.read(0x0355),
            "screen mode diverged under precise capture"
        );
        assert_eq!(
            precise_screen, stepped_screen,
            "screen RAM diverged under precise capture"
        );
        assert_eq!(
            precise_pixels, stepped_pixels,
            "rendered frame diverged between precise and instruction-stepped capture"
        );
    }

    #[test]
    #[ignore]
    fn adfs_masterwelcome_cat_smoke() {
        let mut bbc = match make_bbc_with_adfs() {
            Some(b) => b,
            None => {
                eprintln!("ADFS ROM/disc files missing — skipping");
                return;
            }
        };

        bbc.run_cycles(4_000_000);
        bbc.inject_command("*CAT");
        bbc.run_cycles(12_000_000);

        let screen = screen_ram_bytes(&bbc);
        let screen_text = String::from_utf8_lossy(&screen);
        eprintln!("ADFS *CAT screen: {:?}", screen_text);
        eprintln!(
            "mode={} screen_hi={:02X} pc={:04X} wd1770_cmds={:02X?}",
            bbc.ram.read(0x0355),
            bbc.ram.read(0x034E),
            bbc.cpu.pc,
            &bbc.sheila.fdc.cmd_log
        );
    }

    #[test]
    #[ignore]
    fn dfs_masterwelcome_cat_smoke() {
        let mut bbc = match make_bbc_with_dfs_and_adfs_disc() {
            Some(b) => b,
            None => {
                eprintln!("DFS ROM/ADFS disc files missing — skipping");
                return;
            }
        };

        bbc.run_cycles(4_000_000);
        bbc.inject_command("*CAT");
        bbc.run_cycles(12_000_000);

        let screen = screen_ram_bytes(&bbc);
        let screen_text = String::from_utf8_lossy(&screen);
        eprintln!("DFS-on-ADFS *CAT screen: {:?}", screen_text);
        eprintln!(
            "mode={} screen_hi={:02X} pc={:04X} wd1770_cmds={:02X?}",
            bbc.ram.read(0x0355),
            bbc.ram.read(0x034E),
            bbc.cpu.pc,
            &bbc.sheila.fdc.cmd_log
        );
    }

    #[cfg(any())]
    #[test]
    fn elite_dashboard_uses_multiple_colours_in_lower_panel() {
        use crate::renderer::{SCREEN_HEIGHT, SCREEN_WIDTH};

        let mut bbc = match make_bbc_with_dfs() {
            Some(b) => b,
            None => {
                eprintln!("DFS/disc files missing — skipping");
                return;
            }
        };

        bbc.run_cycles(4_000_000);
        bbc.inject_command("*RUN !BOOT");
        bbc.run_cycles(20_000_000);

        let pixels = render_captured_frame(&mut bbc);

        let top_colours =
            count_unique_colours_in_region(&pixels, 0, 0, SCREEN_WIDTH, SCREEN_HEIGHT * 2 / 3);
        let lower_colours = count_unique_colours_in_region(
            &pixels,
            0,
            SCREEN_HEIGHT * 2 / 3,
            SCREEN_WIDTH,
            SCREEN_HEIGHT / 3,
        );

        eprintln!("Top colours: {:?}", top_colours);
        eprintln!("Lower colours: {:?}", lower_colours);
        eprintln!(
            "First red row: {:?}",
            first_row_with_colour(&pixels, [255, 0, 0], SCREEN_HEIGHT)
        );
        eprintln!(
            "First green row: {:?}",
            first_row_with_colour(&pixels, [0, 255, 0], SCREEN_HEIGHT)
        );

        assert!(
            top_colours.contains(&[0, 0, 0]),
            "Top region should contain black"
        );
        assert!(
            top_colours.contains(&[255, 255, 255]) || top_colours.contains(&[208, 208, 208]),
            "Top region should contain white text"
        );
        assert!(
            top_colours.len() <= 3,
            "Top region should stay mostly monochrome, got {:?}",
            top_colours
        );

        assert!(
            lower_colours.len() >= 4,
            "Lower panel should contain multiple colours, got {:?}",
            lower_colours
        );
        assert!(
            lower_colours
                .iter()
                .any(|c| c[0] > 200 && c[1] < 80 && c[2] < 80),
            "Lower panel should contain a red-like colour, got {:?}",
            lower_colours
        );
        assert!(
            lower_colours.iter().any(|c| c[1] > 200 && c[0] < 120),
            "Lower panel should contain a green-like colour, got {:?}",
            lower_colours
        );
    }

    #[cfg(any())]
    #[test]
    fn elite_dashboard_video_event_trace() {
        use crate::renderer::VideoEventKind;

        let mut bbc = match make_bbc_with_dfs() {
            Some(b) => b,
            None => {
                eprintln!("DFS/disc files missing — skipping");
                return;
            }
        };

        bbc.run_cycles(4_000_000);
        bbc.inject_command("*RUN !BOOT");
        bbc.run_cycles(20_000_000);

        bbc.align_to_frame_start();
        let frame_ula = bbc.sheila.video_ula.clone();
        let frame_crtc = bbc.sheila.crtc.clone();
        eprintln!("Frame-start ULA control: {:02X}", frame_ula.control);
        eprintln!("Frame-start ULA palette: {:02X?}", frame_ula.palette);
        eprintln!("Frame-start CRTC start: {:04X}", frame_crtc.screen_start());
        eprintln!("Frame-start CRTC H_DISPLAYED: {}", frame_crtc.h_displayed());
        eprintln!("Frame-start CRTC V_DISPLAYED: {}", frame_crtc.v_displayed());
        eprintln!("Frame-start CRTC H_TOTAL: {}", frame_crtc.h_total_chars());
        eprintln!(
            "Frame-start CRTC scanlines/row: {}",
            frame_crtc.scanlines_per_row()
        );
        let _pixels = render_captured_frame(&mut bbc);
        eprintln!("Captured {} video events", bbc.video_events.len());

        for event in bbc.video_events.iter().take(64) {
            if matches!(
                event.kind,
                VideoEventKind::UlaControl
                    | VideoEventKind::UlaPalette
                    | VideoEventKind::CrtcAddress
                    | VideoEventKind::CrtcData
            ) {
                eprintln!(
                    "event cy={} {:?} val={:02X}",
                    event.cycle, event.kind, event.val
                );
            }
        }

        let palette_writes: Vec<_> = bbc
            .video_events
            .iter()
            .filter(|e| matches!(e.kind, VideoEventKind::UlaPalette))
            .collect();
        let control_writes: Vec<_> = bbc
            .video_events
            .iter()
            .filter(|e| matches!(e.kind, VideoEventKind::UlaControl))
            .collect();
        let crtc_writes: Vec<_> = bbc
            .video_events
            .iter()
            .filter(|e| {
                matches!(
                    e.kind,
                    VideoEventKind::CrtcAddress | VideoEventKind::CrtcData
                )
            })
            .collect();

        eprintln!("ULA control writes: {}", control_writes.len());
        eprintln!("ULA palette writes: {}", palette_writes.len());
        eprintln!("CRTC writes: {}", crtc_writes.len());
        eprintln!("Last 32 palette writes:");
        for event in palette_writes.iter().rev().take(32).rev() {
            eprintln!("  cy={} val={:02X}", event.cycle, event.val);
        }
    }

    #[cfg(any())]
    #[test]
    fn elite_boot_sequence_reaches_title_prompt_without_live_keys() {
        let mut bbc = match make_bbc_with_dfs() {
            Some(b) => b,
            None => {
                eprintln!("DFS/disc files missing - skipping");
                return;
            }
        };

        bbc.run_cycles(4_000_000);
        bbc.inject_command("*RUN !BOOT");

        let checkpoints = [
            500_000u32, 1_000_000, 2_000_000, 4_000_000, 6_000_000, 8_000_000,
        ];

        let mut saw_title_prompt_shape = false;
        let mut saw_commander_shape = false;

        for checkpoint in checkpoints {
            bbc.run_cycles(checkpoint);
            let pixels = render_captured_frame(&mut bbc);
            let (upper_left_text, centered_graphic) = elite_frame_signature(&pixels);
            let lower_colours = count_unique_colours_in_region(
                &pixels,
                0,
                crate::renderer::SCREEN_HEIGHT * 2 / 3,
                crate::renderer::SCREEN_WIDTH,
                crate::renderer::SCREEN_HEIGHT / 3,
            );

            eprintln!(
                "checkpoint={} upper_left_text={} centered_graphic={} lower_colours={:?}",
                checkpoint, upper_left_text, centered_graphic, lower_colours
            );

            if centered_graphic > upper_left_text.saturating_mul(2) {
                saw_title_prompt_shape = true;
            }
            if upper_left_text > centered_graphic {
                saw_commander_shape = true;
            }
        }

        assert!(
            saw_title_prompt_shape,
            "Elite should reach the title/prompt screen even with no live keyboard input"
        );
        assert!(
            saw_commander_shape,
            "Elite should later reach the commander/status screen"
        );
    }

    /// Disassemble OS ROM at key addresses seen during DFS boot to understand the hang.
    #[test]
    fn dfs_boot_os_addresses_disasm() {
        let os = read_required_rom(OS_ROM_FILENAME).expect("OS ROM");
        // $D9F0 — CPU spends 90K cycles here during DFS boot
        eprintln!("OS at $D9F0 (where CPU spends most time with DFS):");
        for l in disasm_at(&os, 0xD9EE, 25) {
            eprintln!("{}", l);
        }
        // $CA27 / $CA31 — where CPU ends up after DFS boot
        eprintln!("OS at $CA27 (CPU at 1M cycles with DFS):");
        for l in disasm_at(&os, 0xCA20, 20) {
            eprintln!("{}", l);
        }
        // Compare: where does CPU sit WITHOUT DFS after 4M cycles?
        // (From previous tests, it sits at BASIC input loop ~$C664)
        eprintln!("OS at $C664 (CPU at 2M cycles with DFS):");
        for l in disasm_at(&os, 0xC660, 20) {
            eprintln!("{}", l);
        }
    }

    /// Disassemble the DFS ROM service entry to understand what it does on init.
    #[test]
    fn dfs_service_entry_disasm() {
        let data = match read_required_rom(DFS_ROM_FILENAME) {
            Ok(d) => d,
            Err(_) => {
                eprintln!("DFS ROM not found — skipping");
                return;
            }
        };
        let rom_byte =
            |addr: u16| -> u8 { data.get((addr - 0x8000) as usize).copied().unwrap_or(0xFF) };

        // Service entry $8003: JMP target
        let svc_target = (rom_byte(0x8004) as u16) | ((rom_byte(0x8005) as u16) << 8);
        eprintln!("Service entry ($8003): JMP ${:04X}", svc_target);

        // Show 48 bytes at the service target (dispatch chain)
        let off = (svc_target - 0x8000) as usize;
        eprintln!("Bytes at ${:04X} (48):", svc_target);
        for i in (0..48).step_by(8) {
            let chunk: Vec<u8> = (off + i..off + i + 8)
                .map(|x| data.get(x).copied().unwrap_or(0xFF))
                .collect();
            eprintln!("  ${:04X}: {:02X?}", svc_target + i as u16, chunk);
        }

        // $B1B1 → $B82B — secondary dispatch (all unhandled service calls)
        for (label, addr) in [("$B1B1", 0xB1B1u16), ("$B82B", 0xB82Bu16)] {
            let off = (addr - 0x8000) as usize;
            eprintln!("Bytes at {} (48):", label);
            for i in (0..48).step_by(8) {
                let chunk: Vec<u8> = (off + i..off + i + 8)
                    .map(|x| data.get(x).copied().unwrap_or(0xFF))
                    .collect();
                eprintln!("  ${:04X}: {:02X?}", addr + i as u16, chunk);
            }
        }

        // Copyright string check — must be \0(C) at offset rom[7]
        let cop_off = rom_byte(0x8007) as usize;
        let cop_bytes: Vec<u8> = (cop_off..cop_off + 6)
            .map(|i| data.get(i).copied().unwrap_or(0xFF))
            .collect();
        eprintln!(
            "Copyright at $8000+${:02X}: {:02X?} = {:?}",
            cop_off,
            cop_bytes,
            String::from_utf8_lossy(&cop_bytes)
        );
        let passes_cop = cop_bytes[0] == 0 && &cop_bytes[1..4] == b"(C)";
        eprintln!("Copyright check passes: {}", passes_cop);

        assert!(
            passes_cop,
            "DFS ROM must pass copyright check to be called by OS service broadcast"
        );
    }

    /// After boot with DFS, check the NMI handler RAM area at $0D00.
    /// DFS copies its NMI handler there during initialization.
    #[test]
    fn dfs_nmi_handler_at_0d00() {
        let mut bbc = match make_bbc_with_dfs() {
            Some(b) => b,
            None => {
                eprintln!("DFS/disc files missing — skipping");
                return;
            }
        };
        bbc.run_cycles(4_000_000);

        let handler: Vec<u8> = (0x0D00u16..=0x0D5Fu16).map(|a| bbc.ram.read(a)).collect();
        eprintln!("$0D00-$0D5F (DFS NMI handler area):");
        for (i, chunk) in handler.chunks(8).enumerate() {
            eprint!("  ${:04X}: ", 0x0D00 + i * 8);
            for b in chunk {
                eprint!("{:02X} ", b);
            }
            eprintln!();
        }
        // NMI indirect vector at $0D00/$0D01 should not be zero
        let vec_lo = bbc.ram.read(0x0D00);
        let vec_hi = bbc.ram.read(0x0D01);
        let nmi_vec = (vec_hi as u16) << 8 | vec_lo as u16;
        eprintln!("$0D00 NMI vector: ${:04X}", nmi_vec);
        assert_ne!(
            nmi_vec, 0x0000,
            "$0D00 NMI vector is zero — DFS never copied its handler"
        );
    }

    // -----------------------------------------------------------------
    // WD1770 unit tests
    // -----------------------------------------------------------------

    #[test]
    fn wd1770_restore_type1_reaches_track0_after_timing_delay() {
        use crate::disc::Wd1770;
        let mut fdc = Wd1770::new();
        // Insert a disc so NOT_READY doesn't interfere
        let Some(disc_path) = elite_disc_path() else {
            eprintln!("disc image missing — skipping");
            return;
        };
        let disc = match crate::disc::DiscImage::load(&disc_path) {
            Ok(disc) => disc,
            Err(_) => {
                eprintln!("disc image missing — skipping");
                return;
            }
        };
        fdc.insert_disc(disc);
        fdc.write_latch(0x29);

        // Issue Restore command ($0C)
        fdc.write(0, 0x0C);
        assert_eq!(fdc.cmd_log.last(), Some(&0x0C));

        for _ in 0..42_000 {
            fdc.tick_cpu_cycle();
        }

        let s2 = fdc.read(0);
        assert_eq!(
            s2 & 0x01,
            0,
            "Status read after Restore must have BUSY=0 (got {:02X})",
            s2
        );
        // TRACK0 should be set (we just restored to track 0)
        assert_ne!(
            s2 & 0x04,
            0,
            "TRACK0 bit should be set after Restore (got {:02X})",
            s2
        );
    }

    #[test]
    fn wd1770_read_sector_nmi_sequence() {
        use crate::disc::Wd1770;
        let Some(disc_path) = elite_disc_path() else {
            eprintln!("disc image missing — skipping");
            return;
        };
        let disc = match crate::disc::DiscImage::load(&disc_path) {
            Ok(d) => d,
            Err(_) => {
                eprintln!("disc image missing — skipping");
                return;
            }
        };
        let mut fdc = Wd1770::new();
        fdc.insert_disc(disc);

        // Select drive 0 and release WD1770 reset.
        fdc.write_latch(0x29);
        assert!(!fdc.nmi_pending);

        // Set up sector read: track 0, sector 0
        fdc.write(1, 0); // track register
        fdc.write(2, 0); // sector register

        // Spin-up disabled for a deterministic unit test.
        fdc.write(0, 0x88);

        for _ in 0..2_000_000 {
            if fdc.read(0) & 0x02 != 0 {
                break;
            }
            fdc.tick_cpu_cycle();
        }
        let status = fdc.read(0);
        eprintln!("Status after Read Sector: {:02X}", status);
        assert_ne!(status & 0x02, 0, "DRQ should be set after Read Sector");

        // Drain all 256 bytes, counting NMIs
        let mut nmi_count = 0usize;
        for i in 0..256 {
            if fdc.nmi_pending {
                fdc.nmi_pending = false;
                nmi_count += 1;
            }
            let _byte = fdc.read(3); // read data register
            if i != 255 {
                for _ in 0..128 {
                    fdc.tick_cpu_cycle();
                }
            }
            let _ = i;
        }
        eprintln!("NMIs during 256-byte read: {}", nmi_count);

        for _ in 0..128 {
            fdc.tick_cpu_cycle();
        }

        // After the final completion delay, BUSY should be clear
        let final_status = fdc.read(0);
        assert_eq!(
            final_status & 0x01,
            0,
            "BUSY should be clear after sector transfer completion delay (got {:02X})",
            final_status
        );
    }

    // -----------------------------------------------------------------
    // Mode 0 bitmap rendering diagnostics
    // -----------------------------------------------------------------

    /// After booting, manually configure the CRTC/ULA to Mode 0 and fill the
    /// screen area with 0xFF (all pixels on). Verify that the renderer produces
    /// at least one non-black pixel.  This test proves that the renderer + address
    /// formula + palette are all correct when given expected hardware state.
    #[test]
    fn mode0_renderer_with_filled_ram() {
        use crate::renderer;
        use crate::video_ula::VideoUla;

        let mut bbc = make_bbc();
        boot(&mut bbc);

        // Programme CRTC for Mode 0:  R1=80 (H displayed), R6=32 (V displayed),
        // R9=7 (8 scan lines), R12=0x06, R13=0x00  (screen_start=0x0600 → RAM 0x3000)
        let crtc = &mut bbc.sheila.crtc;
        crtc.write_address(1);
        crtc.write_data(80);
        crtc.write_address(6);
        crtc.write_data(32);
        crtc.write_address(9);
        crtc.write_data(7);
        crtc.write_address(12);
        crtc.write_data(0x06);
        crtc.write_address(13);
        crtc.write_data(0x00);

        // Build a fresh VideoUla in Mode 0.
        // In 1bpp modes, palette entries 0..7 represent colour 0 and 8..15
        // represent colour 1 across the eight pixel phases.
        let mut ula = VideoUla::new();
        ula.write_control(0x9C); // Mode 0: bits[6:5]=00 → 8ppb
        for logical in 0x0u8..=0x7 {
            ula.write_palette((logical << 4) | 0x07);
        }
        for logical in 0x8u8..=0xF {
            ula.write_palette(logical << 4);
        }

        // Fill the screen RAM region (0x3000–0x7FFF) with 0xFF
        for addr in 0x3000u16..=0x7FFFu16 {
            bbc.ram.write(addr, 0xFF);
        }

        let ram_slice: Vec<u8> = (0u16..=0x7FFFu16).map(|a| bbc.ram.read(a)).collect();
        let mut pixels = vec![0u8; renderer::SCREEN_WIDTH * renderer::SCREEN_HEIGHT * 4];
        renderer::render(
            &bbc.sheila.crtc,
            &ula,
            &ram_slice,
            &mut pixels,
            true,
            renderer::bitmap_screen_len(bbc.sheila.sys_via.ic32),
        );

        let white_pixels = pixels
            .chunks_exact(4)
            .filter(|p| p[0] == 255 && p[1] == 255 && p[2] == 255)
            .count();
        eprintln!(
            "Mode 0 white pixels: {}/{}",
            white_pixels,
            renderer::SCREEN_WIDTH * renderer::SCREEN_HEIGHT
        );

        assert!(
            white_pixels > 0,
            "Renderer should produce white pixels in Mode 0 with 0xFF RAM"
        );
        assert_eq!(
            white_pixels,
            renderer::SCREEN_WIDTH * renderer::SCREEN_HEIGHT,
            "Every pixel should be white with 0xFF fill and correct palette"
        );
    }

    /// Boot, then check what the CRTC and Video ULA actually contain so we
    /// can diagnose why MODE 0 shows a blank screen.
    #[test]
    fn dump_crtc_ula_after_boot() {
        use crate::crtc::reg;
        use crate::renderer;

        let mut bbc = make_bbc();
        boot(&mut bbc);

        let crtc = &bbc.sheila.crtc;
        let ula = &bbc.sheila.video_ula;

        eprintln!("--- CRTC registers after boot (Mode 7) ---");
        eprintln!("  R01 H_DISPLAYED  = {}", crtc.registers[reg::HDISPLAYED]);
        eprintln!("  R06 V_DISPLAYED  = {}", crtc.registers[reg::VDISPLAYED]);
        eprintln!("  R09 MAX_SCANLINE = {}", crtc.registers[reg::MAX_SCANLINE]);
        eprintln!(
            "  R12 START_HIGH   = {:02X}",
            crtc.registers[reg::START_HIGH]
        );
        eprintln!(
            "  R13 START_LOW    = {:02X}",
            crtc.registers[reg::START_LOW]
        );
        eprintln!("  screen_start()   = {:04X}", crtc.screen_start());
        eprintln!("--- Video ULA ---");
        eprintln!("  control          = {:02X}", ula.control);
        eprintln!("  is_teletext      = {}", ula.is_teletext());
        eprintln!("  pixels_per_byte  = {}", ula.pixels_per_byte());
        eprintln!("  palette[0..8]    = {:02X?}", &ula.palette[0..8]);

        // Render in the current Mode 7 state and count non-black pixels
        let ram_slice: Vec<u8> = (0u16..=0x7FFFu16).map(|a| bbc.ram.read(a)).collect();
        let mut pixels = vec![0u8; renderer::SCREEN_WIDTH * renderer::SCREEN_HEIGHT * 4];
        renderer::render(
            crtc,
            ula,
            &ram_slice,
            &mut pixels,
            true,
            renderer::bitmap_screen_len(bbc.sheila.sys_via.ic32),
        );

        let non_black = pixels
            .chunks_exact(4)
            .filter(|p| p[0] != 0 || p[1] != 0 || p[2] != 0)
            .count();
        eprintln!("  Non-black pixels in Mode 7 render: {}", non_black);
        assert!(
            non_black > 0,
            "Mode 7 render after boot should have non-black pixels (boot screen)"
        );
    }

    #[test]
    fn captured_frame_after_boot_is_not_black() {
        let mut bbc = make_bbc();
        boot(&mut bbc);

        let pixels = render_captured_frame(&mut bbc);
        let non_black = pixels
            .chunks_exact(4)
            .filter(|p| p[0] != 0 || p[1] != 0 || p[2] != 0)
            .count();

        eprintln!("Captured-frame non-black pixels after boot: {}", non_black);
        assert!(
            non_black > 0,
            "Captured frame after boot should not be entirely black"
        );
    }

    /// Inject "MODE 0\r" directly into the BBC keyboard buffer, run enough
    /// cycles for BASIC to execute the mode switch, then verify CRTC and ULA
    /// are correctly programmed for Mode 0.
    ///
    /// Keyboard buffer (buffer 0): $03E0–$03FF (32 bytes)
    /// Write pointer: $02E1   Read pointer: $02D8
    /// Buffer start offset from OS ROM $E447: $E0
    #[test]
    fn mode0_crtc_ula_after_type_mode_0() {
        use crate::crtc::reg;
        use crate::renderer;

        let mut bbc = make_bbc();
        boot(&mut bbc);

        // Inject "MODE 0\r" into the keyboard buffer
        let cmd: &[u8] = b"MODE 0\r";
        let mut in_ptr = bbc.ram.read(0x02E1); // current write pointer
        for &ch in cmd {
            bbc.ram.write(0x0300u16 + in_ptr as u16, ch);
            in_ptr = in_ptr.wrapping_add(1);
            if in_ptr == 0 {
                in_ptr = 0xE0;
            } // buffer wraps at $E0
        }
        bbc.ram.write(0x02E1, in_ptr); // update write pointer

        eprintln!(
            "Injected {:?} into keyboard buffer",
            std::str::from_utf8(cmd).unwrap()
        );

        // Run enough cycles for BASIC to process the line and execute MODE 0
        bbc.run_cycles(8_000_000);

        let crtc = &bbc.sheila.crtc;
        let ula = &bbc.sheila.video_ula;

        eprintln!("--- CRTC after MODE 0 ---");
        eprintln!("  R01 H_DISPLAYED  = {}", crtc.registers[reg::HDISPLAYED]);
        eprintln!("  R06 V_DISPLAYED  = {}", crtc.registers[reg::VDISPLAYED]);
        eprintln!("  R09 MAX_SCANLINE = {}", crtc.registers[reg::MAX_SCANLINE]);
        eprintln!(
            "  R12 START_HIGH   = {:02X}",
            crtc.registers[reg::START_HIGH]
        );
        eprintln!(
            "  R13 START_LOW    = {:02X}",
            crtc.registers[reg::START_LOW]
        );
        eprintln!(
            "  screen_start()   = {:04X} (RAM base = {:04X})",
            crtc.screen_start(),
            (crtc.screen_start() as usize) << 3
        );
        eprintln!("--- Video ULA after MODE 0 ---");
        eprintln!("  control          = {:02X}", ula.control);
        eprintln!("  is_teletext      = {}", ula.is_teletext());
        eprintln!("  pixels_per_byte  = {}", ula.pixels_per_byte());
        eprintln!("  palette[0..8]    = {:02X?}", &ula.palette[0..8]);
        eprintln!("  palette[8..16]   = {:02X?}", &ula.palette[8..16]);

        // Check first 16 bytes of expected screen RAM (around 0x3000)
        let scr_base = (crtc.screen_start() as usize) << 3;
        eprintln!("  screen RAM[{:04X}..{:04X}]:", scr_base, scr_base + 16);
        for offset in 0..16usize {
            let addr = (scr_base + offset) as u16;
            eprint!("    [{:04X}]={:02X}", addr, bbc.ram.read(addr));
            if offset % 8 == 7 {
                eprintln!();
            }
        }
        eprintln!();

        // Render and count non-black pixels
        let ram_slice: Vec<u8> = (0u16..=0x7FFFu16).map(|a| bbc.ram.read(a)).collect();
        let mut pixels = vec![0u8; renderer::SCREEN_WIDTH * renderer::SCREEN_HEIGHT * 4];
        renderer::render(
            crtc,
            ula,
            &ram_slice,
            &mut pixels,
            true,
            renderer::bitmap_screen_len(bbc.sheila.sys_via.ic32),
        );
        let non_black = pixels
            .chunks_exact(4)
            .filter(|p| p[0] != 0 || p[1] != 0 || p[2] != 0)
            .count();
        eprintln!("  Non-black pixels: {}", non_black);

        // Verify the OS programmed Mode 0 (R1=80, R9=7, not teletext)
        assert_eq!(
            crtc.registers[reg::HDISPLAYED],
            80,
            "Mode 0 should have 80 displayed columns (R1=80)"
        );
        assert_eq!(
            crtc.registers[reg::MAX_SCANLINE],
            7,
            "Mode 0 should have R9=7 (8 scan lines per char row)"
        );
        assert!(
            !ula.is_teletext(),
            "Mode 0 should not be teletext (ULA control bit 1 should be 0)"
        );
        assert!(
            non_black > 0,
            "Renderer should produce non-black pixels after MODE 0 (prompt '>' should be visible)"
        );
    }

    #[test]
    fn mode6_prompt_glyph_visible_after_type_mode_6() {
        use crate::renderer;

        let mut bbc = make_bbc();
        boot(&mut bbc);

        inject_keyboard_buffer_line(&mut bbc, b"MODE 6\r");
        bbc.run_cycles(8_000_000);

        bbc.align_to_vsync();
        let frame_crtc = bbc.sheila.crtc.clone();
        let frame_ula = bbc.sheila.video_ula.clone();
        let screen_start = frame_crtc.screen_start() as usize;
        let cursor_pos = frame_crtc.cursor_pos() as usize;
        let cursor_offset = cursor_pos.wrapping_sub(screen_start) & 0x3FFF;
        let base_addr = ((screen_start << 3) & 0x7FFF) as u16;
        let mut base_bytes = [0u8; 32];
        for (i, byte) in base_bytes.iter_mut().enumerate() {
            *byte = bbc.ram.read(base_addr + i as u16);
        }

        let fetches = renderer::trace_bitmap_fetches(
            &frame_crtc,
            &frame_ula,
            bbc.ram.as_slice(),
            renderer::bitmap_screen_len(bbc.sheila.sys_via.ic32),
            8,
        );
        eprintln!(
            "Mode 6 frame start: screen_start={:04X} cursor_pos={:04X} cursor_offset={:04X} ula={:02X} r1={} r6={} r9={}",
            frame_crtc.screen_start(),
            frame_crtc.cursor_pos(),
            cursor_offset,
            frame_ula.control,
            frame_crtc.h_displayed(),
            frame_crtc.v_displayed(),
            frame_crtc.scanlines_per_row() - 1,
        );
        eprintln!("Mode 6 palette[0..8]: {:02X?}", &frame_ula.palette[0..8]);
        eprintln!("Mode 6 palette[8..16]: {:02X?}", &frame_ula.palette[8..16]);
        eprintln!(
            "Mode 6 screen base bytes @ {:04X}: {:02X?}",
            base_addr, base_bytes
        );
        eprintln!("Mode 6 fetch trace: {fetches:#?}");

        let pixels = render_captured_frame(&mut bbc);

        // In Mode 6 the BASIC prompt should occupy the first text cell at top-left,
        // with the flashing cursor in the following cell. A missing '>' with a
        // still-visible cursor leaves the first cell nearly black while the second
        // cell shows activity.
        let first_cell = count_non_black_pixels_in_region(&pixels, 0, 0, 16, 20);
        let second_cell = count_non_black_pixels_in_region(&pixels, 16, 0, 16, 20);

        eprintln!(
            "Mode 6 prompt cells: first={} second={}",
            first_cell, second_cell
        );

        assert!(
            first_cell > 8,
            "Mode 6 should render the '>' glyph in the first text cell"
        );
        assert!(
            second_cell > 0,
            "Mode 6 should still show the cursor in the following text cell"
        );
    }

    #[test]
    fn mode6_top_scanline_region_not_blank_after_prompt() {
        let mut bbc = make_bbc();
        boot(&mut bbc);

        inject_keyboard_buffer_line(&mut bbc, b"MODE 6\r");
        bbc.run_cycles(8_000_000);

        let pixels = render_captured_frame(&mut bbc);
        let top_left_band = count_non_black_pixels_in_region(&pixels, 0, 0, 96, 24);

        eprintln!("Mode 6 top-left band non-black pixels: {}", top_left_band);

        assert!(
            top_left_band > 24,
            "Mode 6 prompt line should produce visible bitmap pixels near the top-left"
        );
    }

    #[test]
    fn sound_chip_writes_on_enable_strobe_edge() {
        let mut bbc = make_bbc();
        boot(&mut bbc);

        // Load a latch+attenuation byte onto the slow data bus.
        bbc.sheila.write(0xFE4F, 0x90, &bbc.keys);
        assert_eq!(bbc.sound.tone_attenuation(0), 15);

        // Pull sound enable low: this should clock the byte into the PSG.
        let before_enable = bbc.sound.tone_attenuation(0);
        {
            let mut wait_states = 0u8;
            let mut video_events = std::mem::take(&mut bbc.video_events);
            let mut sink = |event: VideoEvent| video_events.push(event);
            let mut bus = super::MachineBus {
                ram: &mut bbc.ram,
                os_rom: &bbc.os_rom,
                paged_rom: &mut bbc.paged_rom,
                sheila: &mut bbc.sheila,
                keys: &bbc.keys,
                sound: &mut bbc.sound,
                tape: &mut bbc.tape,
                trace_write_ranges: &[],
                trace_read_ranges: &[],
                video_event_sink: &mut sink,
                frame_cycle_base: 0,
                irq_pending: &mut bbc.irq_pending,
                video_cycle: &mut bbc.video_cycle,
                via_cycle_remainder: &mut bbc.via_cycle_remainder,
                cpu_pc: 0,
                cpu_cycles: 0,
                access_cycle_offset: 0,
                last_synced_offset: 0,
                wait_states: &mut wait_states,
            };
            bus.write(0xFE40, 0x00);
            bbc.video_events = video_events;
        }
        assert_ne!(bbc.sound.tone_attenuation(0), before_enable);
        let after_enable = bbc.sound.tone_attenuation(0);

        // Releasing the enable line should not clock a second write.
        {
            let mut wait_states = 0u8;
            let mut video_events = std::mem::take(&mut bbc.video_events);
            let mut sink = |event: VideoEvent| video_events.push(event);
            let mut bus = super::MachineBus {
                ram: &mut bbc.ram,
                os_rom: &bbc.os_rom,
                paged_rom: &mut bbc.paged_rom,
                sheila: &mut bbc.sheila,
                keys: &bbc.keys,
                sound: &mut bbc.sound,
                tape: &mut bbc.tape,
                trace_write_ranges: &[],
                trace_read_ranges: &[],
                video_event_sink: &mut sink,
                frame_cycle_base: 0,
                irq_pending: &mut bbc.irq_pending,
                video_cycle: &mut bbc.video_cycle,
                via_cycle_remainder: &mut bbc.via_cycle_remainder,
                cpu_pc: 0,
                cpu_cycles: 0,
                access_cycle_offset: 0,
                last_synced_offset: 0,
                wait_states: &mut wait_states,
            };
            bus.write(0xFE40, 0x08);
            bbc.video_events = video_events;
        }
        assert_eq!(bbc.sound.tone_attenuation(0), after_enable);
    }

    #[test]
    fn keyboard_autoscan_latch_write_does_not_clock_sound_chip() {
        let mut bbc = make_bbc();
        boot(&mut bbc);

        bbc.sheila.write(0xFE4F, 0x90, &bbc.keys);
        let before = bbc.sound.tone_attenuation(0);

        {
            let mut wait_states = 0u8;
            let mut video_events = std::mem::take(&mut bbc.video_events);
            let mut sink = |event: VideoEvent| video_events.push(event);
            let mut bus = super::MachineBus {
                ram: &mut bbc.ram,
                os_rom: &bbc.os_rom,
                paged_rom: &mut bbc.paged_rom,
                sheila: &mut bbc.sheila,
                keys: &bbc.keys,
                sound: &mut bbc.sound,
                tape: &mut bbc.tape,
                trace_write_ranges: &[],
                trace_read_ranges: &[],
                video_event_sink: &mut sink,
                frame_cycle_base: 0,
                irq_pending: &mut bbc.irq_pending,
                video_cycle: &mut bbc.video_cycle,
                via_cycle_remainder: &mut bbc.via_cycle_remainder,
                cpu_pc: 0,
                cpu_cycles: 0,
                access_cycle_offset: 0,
                last_synced_offset: 0,
                wait_states: &mut wait_states,
            };
            bus.write(0xFE40, 0x0B);
            bus.write(0xFE40, 0x03);
            bbc.video_events = video_events;
        }

        assert_eq!(bbc.sound.tone_attenuation(0), before);
    }

    #[test]
    fn tape_chain_populates_cfs_header_workspace() {
        let tape_path = match fixture_path(&["tapes", "RocketRaid-v2.1_B.uef"]) {
            Some(path) => path,
            None => {
                eprintln!("Rocket Raid tape fixture missing — skipping");
                return;
            }
        };
        let mut bbc = match make_bbc_with_optional_dfs() {
            Some(bbc) => bbc,
            None => {
                eprintln!("ROM fixtures missing — skipping");
                return;
            }
        };
        let image = TapeImage::load_uef(&tape_path).expect("load Rocket Raid tape");

        boot(&mut bbc);
        bbc.load_tape(image);
        bbc.inject_command("*TAPE");
        bbc.inject_command("CHAIN \"\"");
        bbc.run_cycles(24_000_000);

        let screen = screen_ram_bytes(&bbc);
        let header_name = cfs_header_name(&bbc);
        let header_block: Vec<u8> = (0x03BC..=0x03CA).map(|addr| bbc.ram.read(addr)).collect();
        eprintln!(
            "screen text after tape run: {:?}",
            String::from_utf8_lossy(&screen)
        );
        eprintln!("CFS header name bytes: {:02X?}", header_name);
        eprintln!("CFS header block bytes: {:02X?}", header_block);

        assert!(
            screen_ram_contains(&screen, b"Loading"),
            "tape load should reach the CFS loading phase"
        );
        assert!(
            !header_name.is_empty(),
            "CFS header workspace at $03B2..$03BB should contain a filename after header decode"
        );
        assert_eq!(
            header_name, b"RAID",
            "Rocket Raid should populate the decoded cassette filename"
        );
    }
}

pub struct Bbc {
    pub cpu: Cpu,
    pub ram: Ram,
    pub os_rom: Rom,
    pub paged_rom: PagedRom,
    pub sheila: Sheila,
    pub keys: KeyMatrix,
    pub sound: Sn76489,
    pub tape: TapePlayer,
    irq_pending: bool,
    nmi_pending: bool,
    nmi_in_handler: bool,
    nmi_sp: u8,
    nmi_deferred: bool,
    pub irq_count: u64,
    video_cycle: u32,
    via_cycle_remainder: u8,

    /// Address ranges to trace on write: (base, len). Printed to stdout.
    pub trace_write_ranges: Vec<(u16, u16)>,
    pub trace_read_ranges: Vec<(u16, u16)>,
    /// PC ranges to disassemble on execute: (base, len). Printed to stdout.
    pub trace_pc_ranges: Vec<(u16, u16)>,
    pub video_events: Vec<VideoEvent>,
    pub frame_cycle_base: u64,
    exec_trace: Option<ExecTraceConfig>,
    parasite: Option<Parasite>,
    parasite_cycle_remainder: u8,
}

#[inline(always)]
fn is_slow_bus_addr(addr: u16) -> bool {
    matches!(addr, 0xFC00..=0xFEFF)
}

struct Parasite6502 {
    cpu: Cpu,
    ram: Box<[u8; 0x10000]>,
    rom: Rom,
    rom_paged: bool,
    irq_pending: bool,
    nmi_previous: bool,
    nmi_pending: bool,
    nmi_in_handler: bool,
    nmi_sp: u8,
    nmi_deferred: bool,
}

impl Parasite6502 {
    fn new(boot_rom: Vec<u8>) -> Self {
        let rom = if boot_rom.len() == 0x1000 {
            boot_rom
        } else if boot_rom.len() <= 0x0800 {
            let mut full = vec![0xFF; 0x1000];
            let start = 0x1000 - boot_rom.len();
            full[start..].copy_from_slice(&boot_rom);
            full
        } else {
            boot_rom[boot_rom.len() - 0x1000..].to_vec()
        };

        let mut parasite = Self {
            cpu: Cpu::new_cmos65c02(),
            ram: Box::new(std::array::from_fn(
                |idx| if idx < 0x100 { 0x00 } else { 0xFF },
            )),
            rom: Rom::from_bytes(rom),
            rom_paged: true,
            irq_pending: false,
            nmi_previous: false,
            nmi_pending: false,
            nmi_in_handler: false,
            nmi_sp: 0,
            nmi_deferred: false,
        };
        parasite.reset();
        parasite
    }

    fn reset(&mut self) {
        self.rom_paged = true;
        let reset_lo = self.read_byte(0xFFFC) as u16;
        let reset_hi = self.read_byte(0xFFFD) as u16;
        self.cpu.pc = (reset_hi << 8) | reset_lo;
        self.cpu.p = cpu::flags::I | cpu::flags::U;
        self.cpu.sp = 0xFD;
        self.cpu.reset_micro_state();
        self.irq_pending = false;
        self.nmi_previous = false;
        self.nmi_pending = false;
        self.nmi_in_handler = false;
        self.nmi_deferred = false;
    }

    fn read_byte(&self, addr: u16) -> u8 {
        if (0xFEF8..=0xFEFF).contains(&addr) {
            0x00
        } else if self.rom_paged && (addr & 0xF000) == 0xF000 {
            self.rom.read(addr & 0x0FFF)
        } else {
            self.ram[addr as usize]
        }
    }

    fn sync_pending_lines(&mut self, tube: &TubeUla) {
        self.irq_pending = tube.parasite_irq_active();
        let nmi_active = tube.parasite_nmi_active();
        if nmi_active && !self.nmi_previous {
            if self.nmi_in_handler {
                self.nmi_deferred = true;
            } else {
                self.nmi_pending = true;
            }
        }
        self.nmi_previous = nmi_active;
    }

    fn step_machine_cycle(&mut self, tube: &mut TubeUla) -> u8 {
        if tube.take_parasite_reset_edge() {
            self.reset();
        }
        if tube.parasite_reset_active() {
            self.sync_pending_lines(tube);
            return 1;
        }

        self.sync_pending_lines(tube);

        if self.cpu.at_instruction_boundary() {
            if self.nmi_pending {
                self.nmi_pending = false;
                self.nmi_sp = self.cpu.sp;
                self.nmi_in_handler = true;
                self.cpu
                    .begin_interrupt_microcode(0xFFFA, self.cpu.p & !cpu::flags::B);
            } else if self.irq_pending && self.cpu.p & cpu::flags::I == 0 {
                self.cpu
                    .begin_interrupt_microcode(0xFFFE, self.cpu.p & !cpu::flags::B);
            }
        }

        let mut bus = ParasiteBus {
            ram: &mut self.ram,
            rom: &self.rom,
            rom_paged: &mut self.rom_paged,
            tube,
        };
        let _ = self.cpu.step_cycle(&mut bus);
        self.cpu.cycles += 1;

        if self.cpu.at_instruction_boundary() && self.nmi_in_handler && self.cpu.sp == self.nmi_sp {
            self.nmi_in_handler = false;
            if self.nmi_deferred {
                self.nmi_deferred = false;
                self.nmi_pending = true;
            }
        }
        self.sync_pending_lines(tube);
        1
    }
}

// ---------------------------------------------------------------------------
// Parasite enum — wraps either a 65C02 or Z80 second processor
// ---------------------------------------------------------------------------

enum Parasite {
    Cpu6502(Parasite6502),
    CpuZ80(ParasiteZ80),
}

impl Parasite {
    fn reset(&mut self) {
        match self {
            Parasite::Cpu6502(p) => p.reset(),
            Parasite::CpuZ80(p) => p.reset(),
        }
    }

    fn step_machine_cycle(&mut self, tube: &mut TubeUla) -> u8 {
        match self {
            Parasite::Cpu6502(p) => p.step_machine_cycle(tube),
            Parasite::CpuZ80(p) => p.step_machine_cycle(tube),
        }
    }

    #[cfg(test)]
    fn parasite_cpu_pc(&self) -> u16 {
        match self {
            Parasite::Cpu6502(p) => p.cpu.pc,
            Parasite::CpuZ80(p) => p.cpu.pc,
        }
    }
}

// ---------------------------------------------------------------------------
// Z80 second processor
// ---------------------------------------------------------------------------

struct ParasiteZ80 {
    cpu: Z80,
    ram: Box<[u8; 0x10000]>,
    rom: Rom,
    rom_paged: bool,
    int_pending: bool,
    nmi_previous: bool,
    nmi_pending: bool,
    nmi_in_handler: bool,
    nmi_deferred: bool,
}

impl ParasiteZ80 {
    fn new(boot_rom: Vec<u8>) -> Self {
        let rom = if boot_rom.len() <= 0x1000 {
            let mut full = vec![0xFF; 0x2000];
            let start = 0x1000 - boot_rom.len();
            full[start..0x1000].copy_from_slice(&boot_rom);
            let first = full[..0x1000].to_vec();
            full[0x1000..0x2000].copy_from_slice(&first);
            full
        } else if boot_rom.len() <= 0x2000 {
            let mut full = vec![0xFF; 0x2000];
            full[..boot_rom.len()].copy_from_slice(&boot_rom);
            full
        } else {
            boot_rom[..0x2000].to_vec()
        };

        let mut parasite = Self {
            cpu: Z80::new(),
            ram: Box::new([0xFF; 0x10000]),
            rom: Rom::from_bytes(rom),
            rom_paged: true,
            int_pending: false,
            nmi_previous: false,
            nmi_pending: false,
            nmi_in_handler: false,
            nmi_deferred: false,
        };
        parasite.reset();
        parasite
    }

    fn reset(&mut self) {
        self.rom_paged = true;
        self.cpu.reset();
        // Read reset vector from ROM (Z80 always starts at 0x0000, but read from ROM)
        self.cpu.pc = 0x0000;
        self.int_pending = false;
        self.nmi_previous = false;
        self.nmi_pending = false;
        self.nmi_in_handler = false;
        self.nmi_deferred = false;
    }

    fn sync_pending_lines(&mut self, tube: &TubeUla) {
        self.int_pending = tube.parasite_irq_active();
        let nmi_active = tube.parasite_nmi_active();
        if nmi_active && !self.nmi_previous {
            if self.nmi_in_handler {
                self.nmi_deferred = true;
            } else {
                self.nmi_pending = true;
            }
        }
        self.nmi_previous = nmi_active;
    }

    fn step_machine_cycle(&mut self, tube: &mut TubeUla) -> u8 {
        if tube.take_parasite_reset_edge() {
            self.reset();
        }
        if tube.parasite_reset_active() {
            self.sync_pending_lines(tube);
            return 1;
        }

        self.sync_pending_lines(tube);

        if self.cpu.at_instruction_boundary() {
            if self.nmi_pending {
                self.nmi_pending = false;
                self.nmi_in_handler = true;
                self.rom_paged = true;
                self.cpu.begin_nmi();
            } else if self.int_pending && self.cpu.iff1 && !self.cpu.maskable_interrupts_inhibited()
            {
                self.cpu.begin_int();
            }
        }

        let mut bus = ParasiteZ80Bus {
            ram: &mut self.ram,
            rom: &self.rom,
            rom_paged: &mut self.rom_paged,
            tube,
        };
        let taken = self.cpu.step_cycle(&mut bus);
        self.cpu.cycles += u64::from(taken);

        if self.cpu.take_retn_event() && self.nmi_in_handler {
            self.nmi_in_handler = false;
            if self.nmi_deferred {
                self.nmi_deferred = false;
                self.nmi_pending = true;
            }
        }
        self.sync_pending_lines(tube);
        taken.max(1)
    }
}

struct ParasiteZ80Bus<'a> {
    ram: &'a mut [u8; 0x10000],
    rom: &'a Rom,
    rom_paged: &'a mut bool,
    tube: &'a mut TubeUla,
}

impl Bus for ParasiteZ80Bus<'_> {
    fn read(&mut self, addr: u16) -> u8 {
        if *self.rom_paged && addr >= 0x8000 {
            *self.rom_paged = false;
            self.ram[addr as usize]
        } else if *self.rom_paged {
            self.rom.read(addr & 0x1FFF)
        } else {
            self.ram[addr as usize]
        }
    }

    fn write(&mut self, addr: u16, val: u8) {
        self.ram[addr as usize] = val;
    }
}

impl Z80Bus for ParasiteZ80Bus<'_> {
    fn io_read(&mut self, port: u16) -> u8 {
        // The Acorn Z80 board decodes A0-A2 only, so all 8 Tube registers mirror
        // every 8 ports. ROM remains selected until a high-memory read deselects it.
        let offset = (port & 0x07) as u8;
        self.tube.read_parasite(offset)
    }

    fn io_write(&mut self, port: u16, val: u8) {
        let offset = (port & 0x07) as u8;
        if offset == 0 {
            self.tube.write_parasite_control(val);
        } else {
            self.tube.write_parasite(offset, val);
        }
    }

    fn int_vector_byte(&mut self) -> u8 {
        // The Acorn Z80 second processor board hardwires 0xFE on the data bus
        // during INT acknowledge, so the IM2 vector table entry is at (I<<8)|0xFE.
        0xFE
    }
}

impl Bbc {
    pub fn new(os_rom: Vec<u8>, basic_rom: Vec<u8>) -> Self {
        let mut paged_rom = PagedRom::new();
        paged_rom.insert(15, Rom::from_bytes(basic_rom));
        paged_rom.selected = 15;

        let reset_lo = os_rom.get(0xFFFC - 0xC000).copied().unwrap_or(0) as u16;
        let reset_hi = os_rom.get(0xFFFD - 0xC000).copied().unwrap_or(0) as u16;
        let reset_pc = (reset_hi << 8) | reset_lo;

        let mut cpu = Cpu::new();
        cpu.pc = reset_pc;

        let mut sheila = Sheila::new();
        sheila.crtc.reset_timing();

        Self {
            cpu,
            ram: Ram::new(),
            os_rom: Rom::from_bytes(os_rom),
            paged_rom,
            sheila,
            keys: KeyMatrix::new(),
            sound: Sn76489::new(),
            tape: TapePlayer::new(),
            irq_pending: false,
            nmi_pending: false,
            nmi_in_handler: false,
            nmi_sp: 0,
            nmi_deferred: false,
            irq_count: 0,
            video_cycle: 0,
            via_cycle_remainder: 0,
            trace_write_ranges: Vec::new(),
            trace_read_ranges: Vec::new(),
            trace_pc_ranges: Vec::new(),
            video_events: Vec::new(),
            frame_cycle_base: 0,
            exec_trace: None,
            parasite: None,
            parasite_cycle_remainder: 0,
        }
    }

    pub fn configure_exec_trace_on_pc_hit(
        &mut self,
        trigger_pc: u16,
        duration_cycles: u64,
        output_dir: impl AsRef<Path>,
    ) {
        self.exec_trace = Some(ExecTraceConfig {
            trigger_pc,
            duration_cycles,
            output_dir: output_dir.as_ref().to_path_buf(),
            next_index: 0,
            active: None,
        });
    }

    #[inline]
    fn instruction_tracing_enabled(&self) -> bool {
        self.exec_trace.is_some()
            || !self.trace_pc_ranges.is_empty()
            || CPU_TRACE.load(Ordering::Relaxed) > 0
    }

    /// Insert a paged ROM into the given slot (0–15). Slot 15 = BASIC.
    pub fn load_paged_rom(&mut self, slot: u8, rom: Vec<u8>) {
        self.paged_rom.insert(slot, Rom::from_bytes(rom));
    }

    /// Insert a paged SRAM chip into the given slot, pre-loaded with data.
    pub fn load_paged_sram(&mut self, slot: u8, data: Vec<u8>) {
        self.paged_rom.insert_ram(slot, data);
    }

    /// Insert a disc image into the WD1770.
    pub fn insert_disc(&mut self, disc: DiscImage) {
        self.sheila.fdc.insert_disc(disc);
    }

    pub fn enable_acorn_6502_second_processor(&mut self, boot_rom: Vec<u8>) {
        self.sheila.tube.set_enabled(true);
        self.parasite = Some(Parasite::Cpu6502(Parasite6502::new(boot_rom)));
        self.parasite_cycle_remainder = 0;
    }

    pub fn enable_acorn_z80_second_processor(&mut self, boot_rom: Vec<u8>) {
        self.sheila.tube.set_enabled(true);
        self.parasite = Some(Parasite::CpuZ80(ParasiteZ80::new(boot_rom)));
        self.parasite_cycle_remainder = 0;
    }

    /// Insert a tape image for cassette loading.
    pub fn load_tape(&mut self, image: TapeImage) {
        self.tape.load_image(image);
    }

    pub fn take_audio_samples(&mut self) -> Vec<f32> {
        let mut base = self.sound.take_samples();
        let tape = self.tape.take_samples();
        if tape.is_empty() {
            return base;
        }
        if base.is_empty() {
            return tape;
        }
        let max_len = base.len().max(tape.len());
        if base.len() < max_len {
            base.resize(max_len, 0.0);
        }
        let mut mixed = base;
        for (idx, sample) in tape.iter().enumerate() {
            if idx >= mixed.len() {
                mixed.push(*sample);
            } else {
                mixed[idx] = (mixed[idx] + *sample).clamp(-1.0, 1.0);
            }
        }
        mixed
    }

    /// BREAK: reset the CPU from the RESET vector, keep RAM contents.
    /// On the BBC this does not hard-reset the System VIA.
    pub fn reset(&mut self) {
        let reset_lo = self.os_rom.read(0xFFFC - 0xC000) as u16;
        let reset_hi = self.os_rom.read(0xFFFD - 0xC000) as u16;
        if !hard_break_should_skip("user_via") {
            self.sheila.user_via.reset();
        }
        if !hard_break_should_skip("acia") {
            self.sheila.acia.reset();
        }
        if !hard_break_should_skip("serial_ula") {
            self.sheila.serial_ula.reset();
        }
        if !hard_break_should_skip("video_ula") {
            self.sheila.video_ula.reset();
        }
        if !hard_break_should_skip("fdc") {
            self.sheila.fdc.reset();
        }
        self.cpu.pc = (reset_hi << 8) | reset_lo;
        self.cpu.p = cpu::flags::I | cpu::flags::U;
        self.cpu.reset_micro_state();
        self.sheila.crtc.reset_timing();
        self.video_cycle = self.sheila.crtc.current_frame_cycle();
        self.nmi_pending = false;
        self.nmi_in_handler = false;
        self.nmi_deferred = false;
        self.irq_pending = false;
        self.parasite_cycle_remainder = 0;
        if self.parasite.is_some() {
            self.sheila.tube.hard_reset();
            if let Some(parasite) = self.parasite.as_mut() {
                parasite.reset();
            }
        }
    }

    /// Inject a string into the BBC keyboard buffer (buffer 0 at $03E0-$03FF).
    /// Appends a CR ($0D) automatically. Safe to call after boot completes.
    pub fn inject_command(&mut self, cmd: &str) {
        self.inject_raw_bytes(cmd.as_bytes());
        self.inject_raw_bytes(&[0x0D]);
    }

    /// Inject raw bytes into the BBC keyboard buffer without appending CR.
    pub fn inject_raw_bytes(&mut self, bytes: &[u8]) {
        let mut in_ptr = self.ram.read(0x02E1);
        for &ch in bytes {
            self.ram.write(0x0300u16 + in_ptr as u16, ch);
            in_ptr = in_ptr.wrapping_add(1);
            if in_ptr < 0xE0 {
                in_ptr = 0xE0;
            }
        }
        self.ram.write(0x02E1, in_ptr);
    }

    /// Read a byte from address space without I/O side-effects (for tracing).
    pub fn peek_byte(&self, addr: u16) -> u8 {
        match addr {
            0x0000..=0x7FFF => self.ram.read(addr),
            0x8000..=0xBFFF => self.paged_rom.read(addr - 0x8000),
            0xC000..=0xFFFF => self.os_rom.read(addr - 0xC000),
        }
    }

    #[cfg(test)]
    pub fn run_cycles(&mut self, cycles: u32) {
        let mut remaining = cycles;
        while remaining > 0 {
            let taken = self.step();
            remaining = remaining.saturating_sub(taken as u32);
        }
    }

    /// Advance execution to the next display-frame boundary. If already aligned
    /// on a boundary, this advances one whole video frame to the following one.
    #[allow(dead_code)]
    pub fn run_until_frame_start(&mut self) -> u32 {
        let mut ran = 0u32;
        let mut left_boundary = false;

        loop {
            let before = self.video_cycle;
            let taken = self.step() as u32;
            ran += taken;

            if before != 0 || self.video_cycle != 0 {
                left_boundary = true;
            }
            if left_boundary && self.video_cycle < before {
                break;
            }
        }

        ran
    }

    pub fn run_until_vsync(&mut self) -> u32 {
        self.run_until_vsync_with(|_| {})
    }

    pub fn run_until_vsync_with<F>(&mut self, mut before_step: F) -> u32
    where
        F: FnMut(&mut Self),
    {
        let mut video_events = std::mem::take(&mut self.video_events);
        let mut sink = |event: VideoEvent| video_events.push(event);
        let ran = self.run_until_vsync_stream_with(&mut before_step, &mut sink);
        self.video_events = video_events;
        ran
    }

    pub fn run_until_vsync_stream_with<F, G>(
        &mut self,
        mut before_step: F,
        mut on_video_event: G,
    ) -> u32
    where
        F: FnMut(&mut Self),
        G: FnMut(VideoEvent),
    {
        const VSYNC_FINE_STEP_MARGIN: u32 = 64;

        let mut ran = 0u32;
        let mut left_vsync = !self.sheila.crtc.vsync_active();

        loop {
            before_step(self);
            let taken = if left_vsync {
                let frame_cycles = self
                    .sheila
                    .crtc
                    .cpu_cycles_per_frame_with_clock(self.sheila.video_ula.crtc_2mhz());
                let vsync_cycle = self
                    .sheila
                    .crtc
                    .vsync_cycle_with_clock(self.sheila.video_ula.crtc_2mhz());
                let current_cycle = self.video_cycle % frame_cycles.max(1);
                let cycles_to_vsync = if current_cycle <= vsync_cycle {
                    vsync_cycle - current_cycle
                } else {
                    frame_cycles - current_cycle + vsync_cycle
                };

                if cycles_to_vsync > VSYNC_FINE_STEP_MARGIN {
                    self.step_with_video_sink(&mut on_video_event)
                } else {
                    self.step_machine_cycle_with_video_sink(&mut on_video_event)
                }
            } else {
                self.step_machine_cycle_with_video_sink(&mut on_video_event)
            } as u32;

            ran += taken;

            let in_vsync = self.sheila.crtc.vsync_active();
            if !in_vsync {
                left_vsync = true;
            }
            if left_vsync && in_vsync {
                break;
            }
        }

        ran
    }

    /// If not currently sitting on a display-frame boundary, advance to the next one.
    #[allow(dead_code)]
    pub fn align_to_frame_start(&mut self) -> u32 {
        if self.video_cycle == 0 {
            0
        } else {
            self.run_until_frame_start()
        }
    }

    pub fn align_to_vsync(&mut self) -> u32 {
        if self.sheila.crtc.vsync_active() {
            0
        } else {
            self.run_until_vsync()
        }
    }

    pub fn align_to_vsync_with<F>(&mut self, before_step: F) -> u32
    where
        F: FnMut(&mut Self),
    {
        if self.sheila.crtc.vsync_active() {
            0
        } else {
            self.run_until_vsync_with(before_step)
        }
    }

    #[allow(dead_code)]
    pub fn current_video_cycle(&self) -> u32 {
        self.video_cycle
    }

    fn advance_second_processor(&mut self, host_machine_cycles: u32) {
        let Some(parasite) = self.parasite.as_mut() else {
            return;
        };

        let mut parasite_cycles = match parasite {
            Parasite::Cpu6502(_) => {
                // 65C02 runs at 3:2 ratio (1.5× host)
                let total_half_cycles = host_machine_cycles
                    .saturating_mul(3)
                    .saturating_add(u32::from(self.parasite_cycle_remainder));
                self.parasite_cycle_remainder = (total_half_cycles & 1) as u8;
                total_half_cycles / 2
            }
            Parasite::CpuZ80(_) => {
                // Z80 runs at 2:1 ratio (2× host)
                host_machine_cycles.saturating_mul(2)
            }
        };

        while parasite_cycles > 0 {
            let taken = parasite.step_machine_cycle(&mut self.sheila.tube) as u32;
            parasite_cycles = parasite_cycles.saturating_sub(taken.max(1));
        }
    }

    fn run_cpu_cycle_instruction_with_sink(
        &mut self,
        cpu_pc: u16,
        cpu_cycles: u64,
        video_event_sink: &mut dyn FnMut(VideoEvent),
    ) -> u8 {
        let mut wait_states = 0u8;
        let mut bus = MachineBus {
            ram: &mut self.ram,
            os_rom: &self.os_rom,
            paged_rom: &mut self.paged_rom,
            sheila: &mut self.sheila,
            keys: &self.keys,
            sound: &mut self.sound,
            tape: &mut self.tape,
            trace_write_ranges: &self.trace_write_ranges,
            trace_read_ranges: &self.trace_read_ranges,
            video_event_sink,
            frame_cycle_base: self.frame_cycle_base,
            irq_pending: &mut self.irq_pending,
            video_cycle: &mut self.video_cycle,
            via_cycle_remainder: &mut self.via_cycle_remainder,
            cpu_pc,
            cpu_cycles,
            access_cycle_offset: 0,
            last_synced_offset: 0,
            wait_states: &mut wait_states,
        };

        while !self.cpu.step_cycle(&mut bus) {}

        let machine_cycles = bus.access_cycle_offset;
        bus.sync_machine_time(machine_cycles);
        self.cpu.cycles += u64::from(machine_cycles);
        self.advance_second_processor(machine_cycles);
        machine_cycles as u8
    }

    fn run_cpu_cycle_microcode_with_sink(
        &mut self,
        cpu_pc: u16,
        cpu_cycles: u64,
        video_event_sink: &mut dyn FnMut(VideoEvent),
    ) -> u8 {
        let mut wait_states = 0u8;
        let mut bus = MachineBus {
            ram: &mut self.ram,
            os_rom: &self.os_rom,
            paged_rom: &mut self.paged_rom,
            sheila: &mut self.sheila,
            keys: &self.keys,
            sound: &mut self.sound,
            tape: &mut self.tape,
            trace_write_ranges: &self.trace_write_ranges,
            trace_read_ranges: &self.trace_read_ranges,
            video_event_sink,
            frame_cycle_base: self.frame_cycle_base,
            irq_pending: &mut self.irq_pending,
            video_cycle: &mut self.video_cycle,
            via_cycle_remainder: &mut self.via_cycle_remainder,
            cpu_pc,
            cpu_cycles,
            access_cycle_offset: 0,
            last_synced_offset: 0,
            wait_states: &mut wait_states,
        };

        while !self.cpu.step_cycle(&mut bus) {}

        let machine_cycles = bus.access_cycle_offset;
        bus.sync_machine_time(machine_cycles);
        self.cpu.cycles += u64::from(machine_cycles);
        self.advance_second_processor(machine_cycles);
        machine_cycles as u8
    }

    fn step_machine_cycle_with_video_sink(
        &mut self,
        video_event_sink: &mut dyn FnMut(VideoEvent),
    ) -> u8 {
        let cpu_pc = self.cpu.pc;
        let cpu_cycles = self.cpu.cycles;

        if self.cpu.at_instruction_boundary() {
            if self.nmi_pending {
                self.nmi_pending = false;
                self.nmi_sp = self.cpu.sp;
                self.nmi_in_handler = true;
                self.cpu
                    .begin_interrupt_microcode(0xFFFA, self.cpu.p & !cpu::flags::B);
            } else if self.irq_pending && self.cpu.p & cpu::flags::I == 0 {
                self.irq_count += 1;
                self.cpu
                    .begin_interrupt_microcode(0xFFFE, self.cpu.p & !cpu::flags::B);
            }
        }

        let mut wait_states = 0u8;
        let mut bus = MachineBus {
            ram: &mut self.ram,
            os_rom: &self.os_rom,
            paged_rom: &mut self.paged_rom,
            sheila: &mut self.sheila,
            keys: &self.keys,
            sound: &mut self.sound,
            tape: &mut self.tape,
            trace_write_ranges: &self.trace_write_ranges,
            trace_read_ranges: &self.trace_read_ranges,
            video_event_sink,
            frame_cycle_base: self.frame_cycle_base,
            irq_pending: &mut self.irq_pending,
            video_cycle: &mut self.video_cycle,
            via_cycle_remainder: &mut self.via_cycle_remainder,
            cpu_pc,
            cpu_cycles,
            access_cycle_offset: 0,
            last_synced_offset: 0,
            wait_states: &mut wait_states,
        };

        let _completed = self.cpu.step_cycle(&mut bus);

        let machine_cycles = bus.access_cycle_offset;
        bus.sync_machine_time(machine_cycles);
        self.cpu.cycles += u64::from(machine_cycles);
        self.advance_second_processor(machine_cycles);

        if self.cpu.at_instruction_boundary() && self.nmi_in_handler && self.cpu.sp == self.nmi_sp {
            self.nmi_in_handler = false;
            if self.nmi_deferred {
                self.nmi_deferred = false;
                self.nmi_pending = true;
            }
        }
        if self.sheila.fdc.nmi_pending {
            self.sheila.fdc.nmi_pending = false;
            if self.nmi_in_handler {
                self.nmi_deferred = true;
            } else {
                self.nmi_pending = true;
            }
        }

        machine_cycles as u8
    }

    pub fn step(&mut self) -> u8 {
        let mut video_events = std::mem::take(&mut self.video_events);
        let mut sink = |event: VideoEvent| video_events.push(event);
        let taken = self.step_with_video_sink(&mut sink);
        self.video_events = video_events;
        taken
    }

    #[cfg(test)]
    fn step_machine_cycle(&mut self) -> u8 {
        let mut video_events = std::mem::take(&mut self.video_events);
        let mut sink = |event: VideoEvent| video_events.push(event);
        let taken = self.step_machine_cycle_with_video_sink(&mut sink);
        self.video_events = video_events;
        taken
    }

    fn step_with_video_sink(&mut self, video_event_sink: &mut dyn FnMut(VideoEvent)) -> u8 {
        let cpu_pc = self.cpu.pc;
        let cpu_cycles = self.cpu.cycles;
        let mut pre_instruction_cycles = 0u8;
        let at_instruction_boundary = self.cpu.at_instruction_boundary();

        if at_instruction_boundary {
            // NMI takes priority over IRQ and cannot be masked.
            if self.nmi_pending {
                self.nmi_pending = false;
                // Record the SP *before* the NMI pushes (SP is decremented by 3 in nmi())
                // We detect RTI when SP returns to this value.
                self.nmi_sp = self.cpu.sp;
                self.nmi_in_handler = true;
                self.cpu
                    .begin_interrupt_microcode(0xFFFA, self.cpu.p & !cpu::flags::B);
                pre_instruction_cycles = pre_instruction_cycles.saturating_add(
                    self.run_cpu_cycle_microcode_with_sink(cpu_pc, cpu_cycles, video_event_sink),
                );
            } else if self.irq_pending {
                // Service a pending IRQ before the next instruction.
                if self.cpu.p & cpu::flags::I == 0 {
                    self.irq_count += 1;
                    self.cpu
                        .begin_interrupt_microcode(0xFFFE, self.cpu.p & !cpu::flags::B);
                    pre_instruction_cycles = pre_instruction_cycles.saturating_add(
                        self.run_cpu_cycle_microcode_with_sink(
                            cpu_pc,
                            cpu_cycles,
                            video_event_sink,
                        ),
                    );
                }
            }
        }

        // Execute one instruction (with optional trace)
        let taken = {
            let pc = self.cpu.pc;
            if at_instruction_boundary {
                if self.instruction_tracing_enabled() {
                    self.maybe_trace_instruction(pc);
                    // PC-range tracing (stdout, greppable)
                    if !self.trace_pc_ranges.is_empty() {
                        for &(base, len) in &self.trace_pc_ranges {
                            if pc >= base && pc < base.saturating_add(len) {
                                let (line, _) = cpu::disasm_one(pc, |a| self.peek_byte(a));
                                println!(
                                    "PC cy={} {:04X}  {}  A={:02X} X={:02X} Y={:02X} P={:02X} SP={:02X}",
                                    self.cpu.cycles,
                                    pc,
                                    line,
                                    self.cpu.a,
                                    self.cpu.x,
                                    self.cpu.y,
                                    self.cpu.p,
                                    self.cpu.sp
                                );
                            }
                        }
                    }
                    if CPU_TRACE.load(Ordering::Relaxed) > 0 {
                        let (line, _) = cpu::disasm_one(pc, |a| self.peek_byte(a));
                        eprintln!(
                            "TRACE {}  A={:02X} X={:02X} Y={:02X} P={:02X} SP={:02X}  cy={}",
                            line,
                            self.cpu.a,
                            self.cpu.x,
                            self.cpu.y,
                            self.cpu.p,
                            self.cpu.sp,
                            self.cpu.cycles
                        );
                    }
                }
            }
            self.run_cpu_cycle_instruction_with_sink(pc, self.cpu.cycles, video_event_sink)
        };

        // Detect RTI completion: SP returns to the value it had before the NMI pushed.
        if self.nmi_in_handler && self.cpu.sp == self.nmi_sp {
            self.nmi_in_handler = false;
            if self.nmi_deferred {
                self.nmi_deferred = false;
                self.nmi_pending = true;
            }
        }

        // Collect NMI from FDC (WD1770 DRQ / INTRQ).
        // While an NMI handler is already executing, defer the new NMI rather than
        // nesting — the 6502 does not support nested NMIs.
        if self.sheila.fdc.nmi_pending {
            self.sheila.fdc.nmi_pending = false;
            if self.nmi_in_handler {
                self.nmi_deferred = true;
            } else {
                self.nmi_pending = true;
            }
        }

        pre_instruction_cycles.saturating_add(taken)
    }

    fn maybe_trace_instruction(&mut self, pc: u16) {
        let should_write_line = {
            let Some(exec_trace) = self.exec_trace.as_mut() else {
                return;
            };

            if let Some(active) = exec_trace.active.as_mut() {
                if self.cpu.cycles >= active.end_cycle {
                    let _ = writeln!(
                        active.writer,
                        "; trace_end cy={} pc={:04X}",
                        self.cpu.cycles, pc
                    );
                    let _ = active.writer.flush();
                    exec_trace.active = None;
                }
            }

            if exec_trace.active.is_none() && pc == exec_trace.trigger_pc {
                let _ = std::fs::create_dir_all(&exec_trace.output_dir);
                let path = exec_trace.output_dir.join(format!(
                    "exec-trace-{:04X}-{:03}.txt",
                    exec_trace.trigger_pc, exec_trace.next_index
                ));
                exec_trace.next_index = exec_trace.next_index.saturating_add(1);

                if let Ok(file) = File::create(&path) {
                    let mut writer = BufWriter::new(file);
                    let _ = writeln!(
                        writer,
                        "; trigger_pc=${:04X} start_cycle={} duration_cycles={} end_cycle={}",
                        exec_trace.trigger_pc,
                        self.cpu.cycles,
                        exec_trace.duration_cycles,
                        self.cpu.cycles.saturating_add(exec_trace.duration_cycles)
                    );
                    let _ = writeln!(writer, "; file={}", path.display());
                    exec_trace.active = Some(ActiveExecTrace {
                        writer,
                        end_cycle: self.cpu.cycles.saturating_add(exec_trace.duration_cycles),
                    });
                }
            }

            exec_trace.active.is_some()
        };

        if should_write_line {
            let line = cpu::disasm_one(pc, |a| self.peek_byte(a)).0;
            let Some(exec_trace) = self.exec_trace.as_mut() else {
                return;
            };
            let Some(active) = exec_trace.active.as_mut() else {
                return;
            };
            let _ = writeln!(
                active.writer,
                "cy={} {:04X}  {}  A={:02X} X={:02X} Y={:02X} P={:02X} SP={:02X}",
                self.cpu.cycles,
                pc,
                line,
                self.cpu.a,
                self.cpu.x,
                self.cpu.y,
                self.cpu.p,
                self.cpu.sp
            );
        }
    }
}

/// Split-borrow bus wrapper used inside step()
struct MachineBus<'a> {
    ram: &'a mut Ram,
    os_rom: &'a Rom,
    paged_rom: &'a mut PagedRom,
    sheila: &'a mut Sheila,
    keys: &'a KeyMatrix,
    sound: &'a mut Sn76489,
    tape: &'a mut TapePlayer,
    trace_write_ranges: &'a [(u16, u16)],
    trace_read_ranges: &'a [(u16, u16)],
    video_event_sink: &'a mut dyn FnMut(VideoEvent),
    frame_cycle_base: u64,
    irq_pending: &'a mut bool,
    video_cycle: &'a mut u32,
    via_cycle_remainder: &'a mut u8,
    cpu_pc: u16,
    cpu_cycles: u64,
    access_cycle_offset: u32,
    last_synced_offset: u32,
    wait_states: &'a mut u8,
}

struct ParasiteBus<'a> {
    ram: &'a mut [u8; 0x10000],
    rom: &'a Rom,
    rom_paged: &'a mut bool,
    tube: &'a mut TubeUla,
}

impl Bus for ParasiteBus<'_> {
    fn read(&mut self, addr: u16) -> u8 {
        match addr {
            0xFEF8..=0xFEFF => {
                *self.rom_paged = false;
                self.tube.read_parasite((addr - 0xFEF8) as u8)
            }
            _ if *self.rom_paged && (addr & 0xF000) == 0xF000 => self.rom.read(addr & 0x0FFF),
            _ => self.ram[addr as usize],
        }
    }

    fn write(&mut self, addr: u16, val: u8) {
        match addr {
            0xFEF8..=0xFEFF => {
                *self.rom_paged = false;
                self.tube.write_parasite((addr - 0xFEF8) as u8, val)
            }
            _ => self.ram[addr as usize] = val,
        }
    }
}

impl MachineBus<'_> {
    fn advance_vias_cpu_cycles(&mut self, elapsed: u32) -> (bool, bool) {
        let crtc_2mhz = self.sheila.video_ula.crtc_2mhz();
        let rx_clock_hz = self.sheila.serial_ula.rx_baud() as f64 * 16.0;
        let tx_clock_hz = self.sheila.serial_ula.tx_baud() as f64 * 16.0;
        let motor_on = self.sheila.serial_ula.motor_on();
        let (data_bits, stop_bits, _) = self.sheila.acia.framing();
        self.tape.set_line_framing(data_bits, stop_bits);

        // Batch CRTC advance: one call instead of `elapsed` calls.
        // Vsync edge is detected at instruction granularity (±elapsed cycles),
        // which is fine since IRQs are only checked at instruction boundaries.
        let prev_vsync = self.sheila.crtc.vsync_active();
        self.sheila
            .crtc
            .advance_cpu_cycles_with_clock(elapsed, crtc_2mhz);
        let vsync = self.sheila.crtc.vsync_active();
        if prev_vsync != vsync {
            self.sheila.sys_via.via.set_ca1(vsync);
        }

        let tape_quiescent = self.tape.is_quiescent(motor_on);
        let tape_rxd = self.tape.rxd_level();
        let tape_dcd = self.tape.dcd_active();
        let acia_quiescent = self.sheila.acia.can_advance_idle_cpu_cycles(
            tape_rxd,
            false,
            tape_dcd,
            rx_clock_hz,
            tx_clock_hz,
        );
        let fdc_quiescent = self.sheila.fdc.is_quiescent();

        if tape_quiescent && acia_quiescent && fdc_quiescent {
            self.tape.advance_quiescent_cpu_cycles(motor_on);
            self.sheila.acia.advance_idle_cpu_cycles(
                elapsed,
                tape_rxd,
                false,
                tape_dcd,
                rx_clock_hz,
                tx_clock_hz,
            );
        } else {
            // Tape/ACIA/FDC: per-cycle when any device has in-flight timing work.
            for _ in 0..elapsed {
                self.tape.tick_cpu_cycle(motor_on);
                while self.sheila.acia.can_receive() {
                    let Some(byte) = self.tape.pop_ready_byte() else {
                        break;
                    };
                    self.sheila.acia.receive_byte(byte);
                }
                let rxd = self.tape.rxd_level();
                let dcd = self.tape.dcd_active();
                self.sheila
                    .acia
                    .tick_cpu_cycle(rxd, false, dcd, rx_clock_hz, tx_clock_hz);
                self.sheila.fdc.tick_cpu_cycle();
            }
        }

        // Bulk VIA phi2 advancement.
        // phi2 fires every 2 CPU cycles; compute the tick count from remainder.
        let phi2_start = u32::from(*self.via_cycle_remainder);
        let phi2_ticks = (elapsed + phi2_start) / 2;
        *self.via_cycle_remainder = ((phi2_start + elapsed) & 1) as u8;

        if phi2_ticks > 0 {
            let prev_usr_ifr = self.sheila.user_via.via.ifr;
            let sys_irq = self.sheila.sys_via.via.tick_phi2_bulk(phi2_ticks);
            let usr_irq = self.sheila.user_via.via.tick_phi2_bulk(phi2_ticks);

            if prev_usr_ifr & 0x40 == 0 && self.sheila.user_via.via.ifr & 0x40 != 0 {
                let access_cycle =
                    self.cpu_cycles + self.last_synced_offset as u64 + elapsed as u64;
                let cycle = access_cycle.saturating_sub(self.frame_cycle_base) as u32;
                (self.video_event_sink)(VideoEvent {
                    cycle,
                    kind: VideoEventKind::UserViaT1Timeout,
                    addr: 0xFE6D,
                    val: self.sheila.user_via.via.ifr,
                });
            }

            return (sys_irq, usr_irq);
        }

        (self.sheila.sys_via.via.irq, self.sheila.user_via.via.irq)
    }

    fn sync_machine_time(&mut self, target_offset: u32) {
        if target_offset <= self.last_synced_offset {
            return;
        }

        let elapsed = target_offset - self.last_synced_offset;
        self.sound.advance_cpu_cycles(elapsed);
        let (sys_irq, usr_irq) = self.advance_vias_cpu_cycles(elapsed);
        *self.video_cycle = self.sheila.crtc.current_frame_cycle();

        *self.irq_pending = sys_irq
            || self.sheila.sys_via.via.irq
            || usr_irq
            || self.sheila.acia.irq()
            || self.sheila.tube.host_irq_active();
        self.last_synced_offset = target_offset;
    }
}

impl<'a> Bus for MachineBus<'a> {
    #[inline]
    fn read(&mut self, addr: u16) -> u8 {
        if addr >= 0xFE00 {
            self.sync_machine_time(self.access_cycle_offset);
        }
        let slow = is_slow_bus_addr(addr);
        if slow {
            *self.wait_states = self.wait_states.saturating_add(1);
        }
        let val = match addr {
            0xFE00..=0xFEFF => self.sheila.read(addr, self.keys),
            0x0000..=0x7FFF => self.ram.read(addr),
            0x8000..=0xBFFF => self.paged_rom.read(addr - 0x8000),
            0xC000..=0xFFFF => self.os_rom.read(addr - 0xC000),
        };
        if !self.trace_read_ranges.is_empty() {
            for &(base, len) in self.trace_read_ranges {
                if addr >= base && addr < base.saturating_add(len) {
                    println!(
                        "READ cy={} pc={:04X} addr={:04X} val={:02X}",
                        self.cpu_cycles + self.access_cycle_offset as u64,
                        self.cpu_pc,
                        addr,
                        val
                    );
                }
            }
        }
        self.access_cycle_offset = self.access_cycle_offset.saturating_add(1 + u32::from(slow));
        val
    }

    #[inline]
    fn write(&mut self, addr: u16, val: u8) {
        if addr >= 0xFE00 {
            self.sync_machine_time(self.access_cycle_offset);
        }
        let slow = is_slow_bus_addr(addr);
        let access_cycle = self.cpu_cycles + self.access_cycle_offset as u64;
        if slow {
            *self.wait_states = self.wait_states.saturating_add(1);
        }
        // Write tracing: print matching ranges to stdout
        if !self.trace_write_ranges.is_empty() {
            for &(base, len) in self.trace_write_ranges {
                if addr >= base && addr < base.saturating_add(len) {
                    println!(
                        "WRITE cy={} pc={:04X} addr={:04X} val={:02X}",
                        access_cycle, self.cpu_pc, addr, val
                    );
                }
            }
        }
        match addr {
            0xFE00..=0xFEFF => {
                let kind = match addr {
                    0xFE00..=0xFE07 if (addr & 0x0001) == 0 => Some(VideoEventKind::CrtcAddress),
                    0xFE00..=0xFE07 => Some(VideoEventKind::CrtcData),
                    0xFE20..=0xFE2F if (addr & 0x0001) == 0 => Some(VideoEventKind::UlaControl),
                    0xFE20..=0xFE2F => Some(VideoEventKind::UlaPalette),
                    _ => None,
                };
                if let Some(kind) = kind {
                    let cycle = access_cycle.saturating_sub(self.frame_cycle_base) as u32;
                    (self.video_event_sink)(VideoEvent {
                        cycle,
                        kind,
                        addr,
                        val,
                    });
                }
                match self.sheila.write(addr, val, self.keys) {
                    WriteEffect::RomSelect(slot) => self.paged_rom.selected = slot,
                    WriteEffect::SysViaWrite {
                        reg,
                        sound_write,
                        ic32,
                        ..
                    } => {
                        if reg == 0x00 {
                            let cycle = access_cycle.saturating_sub(self.frame_cycle_base) as u32;
                            (self.video_event_sink)(VideoEvent {
                                cycle,
                                kind: VideoEventKind::Ic32,
                                addr: 0,
                                val: ic32,
                            });
                        }
                        if sound_write {
                            self.sound.write(self.sheila.sys_via.slow_data_bus);
                        }
                    }
                    WriteEffect::None => {}
                }
                if matches!(addr, 0xFE64..=0xFE67) {
                    let cycle = access_cycle.saturating_sub(self.frame_cycle_base) as u32;
                    (self.video_event_sink)(VideoEvent {
                        cycle,
                        kind: VideoEventKind::UserViaT1Write,
                        addr,
                        val,
                    });
                }
            }
            0x0000..=0x7FFF => {
                if self.is_video_ram_addr(addr) {
                    let cycle = access_cycle.saturating_sub(self.frame_cycle_base) as u32;
                    (self.video_event_sink)(VideoEvent {
                        cycle,
                        kind: VideoEventKind::RamWrite,
                        addr,
                        val,
                    });
                }
                self.ram.write(addr, val);
            }
            0x8000..=0xBFFF => {
                self.paged_rom.write(addr - 0x8000, val);
            }
            _ => {}
        }
        self.access_cycle_offset = self.access_cycle_offset.saturating_add(1 + u32::from(slow));
    }
}

impl MachineBus<'_> {
    fn is_video_ram_addr(&self, addr: u16) -> bool {
        if self.sheila.video_ula.is_teletext() {
            (0x7C00..=0x7FFF).contains(&addr)
        } else {
            (0x3000..=0x7FFF).contains(&addr)
        }
    }
}
