use super::assets::{
    BASIC_ROM_FILENAME, DFS_ROM_FILENAME, GXR_ROM_FILENAME, OS_ROM_FILENAME,
    TUBE_6502_ROM_FILENAME, TUBE_Z80_ROM_FILENAME, debug_dir, default_sample_disc_asset,
    default_startup_disc_path, locate_asset, preferred_asset_path, required_rom_asset,
    startup_config_path,
};
use super::cli::DebugOpts;
use crate::disc::DiscImage;
use crate::machine::Bbc;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MachineKind {
    BbcModelB,
}

impl MachineKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::BbcModelB => "BBC Model B",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DfsChipKind {
    Wd1770,
}

impl DfsChipKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Wd1770 => "WD1770",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DriveConfig {
    Drive0Only,
}

impl DriveConfig {
    pub fn label(self) -> &'static str {
        match self {
            Self::Drive0Only => "Drive 0 only",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SecondProcessorKind {
    None,
    Acorn6502,
    AcornZ80,
}

impl SecondProcessorKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Acorn6502 => "Acorn 6502 Second Processor",
            Self::AcornZ80 => "Acorn Z80 Second Processor",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RuntimeConfig {
    pub rendering_enabled: bool,
    pub throttle_enabled: bool,
    pub fps_limit: u32,
    pub crt_blur: bool,
}

#[derive(Clone, Debug)]
pub struct StartupConfig {
    pub machine: MachineKind,
    pub os_rom_path: PathBuf,
    pub paged_rom_slots: [Option<PathBuf>; 16],
    pub sideways_ram_slots: [bool; 16],
    pub dfs_chip: DfsChipKind,
    pub drives: DriveConfig,
    pub startup_disc: Option<PathBuf>,
    pub second_processor: SecondProcessorKind,
    pub second_processor_rom_path: Option<PathBuf>,
    pub second_processor_z80_rom_path: Option<PathBuf>,
    pub econet_enabled: bool,
    pub runtime: RuntimeConfig,
}

impl StartupConfig {
    pub fn from_opts(opts: &DebugOpts) -> Self {
        Self {
            machine: MachineKind::BbcModelB,
            os_rom_path: preferred_asset_path(required_rom_asset(OS_ROM_FILENAME)),
            paged_rom_slots: {
                let mut slots: [Option<PathBuf>; 16] = std::array::from_fn(|_| None);
                slots[15] = Some(preferred_asset_path(required_rom_asset(BASIC_ROM_FILENAME)));
                if !opts.no_dfs {
                    slots[1] = locate_asset(required_rom_asset(DFS_ROM_FILENAME));
                }
                slots[14] = locate_asset(required_rom_asset(GXR_ROM_FILENAME));
                slots
            },
            sideways_ram_slots: {
                let mut ram = [false; 16];
                if !opts.no_dfs {
                    ram[1] = true;
                }
                ram
            },
            dfs_chip: DfsChipKind::Wd1770,
            drives: DriveConfig::Drive0Only,
            startup_disc: if opts.no_disc {
                None
            } else {
                Some(default_startup_disc_path(opts.disc_path.clone()))
            },
            second_processor: SecondProcessorKind::None,
            second_processor_rom_path: locate_asset(required_rom_asset(TUBE_6502_ROM_FILENAME)),
            second_processor_z80_rom_path: locate_asset(required_rom_asset(TUBE_Z80_ROM_FILENAME)),
            econet_enabled: false,
            runtime: RuntimeConfig {
                rendering_enabled: true,
                throttle_enabled: true,
                fps_limit: 25,
                crt_blur: true,
            },
        }
    }
}

pub fn normalize_startup_config_paths(
    config: &mut StartupConfig,
    insert_default_disc_when_missing: bool,
) {
    if let Some(path) = locate_asset(required_rom_asset(OS_ROM_FILENAME)) {
        config.os_rom_path = path;
    }
    if config.paged_rom_slots[15].is_none()
        || !config.paged_rom_slots[15]
            .as_ref()
            .is_some_and(|p| p.is_file())
    {
        config.paged_rom_slots[15] =
            Some(preferred_asset_path(required_rom_asset(BASIC_ROM_FILENAME)));
    }
    if config.paged_rom_slots[1]
        .as_ref()
        .is_some_and(|p| !p.is_file())
    {
        config.paged_rom_slots[1] = locate_asset(required_rom_asset(DFS_ROM_FILENAME));
    }
    if config.paged_rom_slots[14]
        .as_ref()
        .is_some_and(|p| !p.is_file())
    {
        config.paged_rom_slots[14] = locate_asset(required_rom_asset(GXR_ROM_FILENAME));
    }
    if insert_default_disc_when_missing
        && (config.startup_disc.is_none()
            || !config.startup_disc.as_ref().is_some_and(|p| p.is_file()))
    {
        config.startup_disc = Some(preferred_asset_path(default_sample_disc_asset()));
    }
    if config.second_processor_rom_path.is_none()
        || !config
            .second_processor_rom_path
            .as_ref()
            .is_some_and(|p| p.is_file())
    {
        config.second_processor_rom_path = locate_asset(required_rom_asset(TUBE_6502_ROM_FILENAME));
    }
    if config.second_processor_z80_rom_path.is_none()
        || !config
            .second_processor_z80_rom_path
            .as_ref()
            .is_some_and(|p| p.is_file())
    {
        config.second_processor_z80_rom_path =
            locate_asset(required_rom_asset(TUBE_Z80_ROM_FILENAME));
    }
}

pub fn save_startup_config(config: &StartupConfig) -> Result<()> {
    let Some(path) = startup_config_path() else {
        return Ok(());
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let startup_disc = config
        .startup_disc
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    let mut contents = format!(
        concat!(
            "machine={}\n",
            "os_rom={}\n",
            "dfs_chip={}\n",
            "drives={}\n",
            "startup_disc={}\n",
            "second_processor={}\n",
            "second_processor_rom={}\n",
            "second_processor_z80_rom={}\n",
            "econet_enabled={}\n",
            "rendering_enabled={}\n",
            "throttle_enabled={}\n",
            "fps_limit={}\n",
            "crt_blur={}\n"
        ),
        config.machine.label(),
        config.os_rom_path.display(),
        config.dfs_chip.label(),
        config.drives.label(),
        startup_disc,
        config.second_processor.label(),
        config
            .second_processor_rom_path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default(),
        config
            .second_processor_z80_rom_path
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_default(),
        if config.econet_enabled { "1" } else { "0" },
        if config.runtime.rendering_enabled {
            "1"
        } else {
            "0"
        },
        if config.runtime.throttle_enabled {
            "1"
        } else {
            "0"
        },
        config.runtime.fps_limit,
        if config.runtime.crt_blur { "1" } else { "0" }
    );
    for (i, slot) in config.paged_rom_slots.iter().enumerate() {
        let value = slot
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        contents.push_str(&format!("paged_rom_{}={}\n", i, value));
    }
    for (i, &is_ram) in config.sideways_ram_slots.iter().enumerate() {
        if is_ram {
            contents.push_str(&format!("sideways_ram_{}=1\n", i));
        }
    }
    std::fs::write(path, contents)?;
    Ok(())
}

pub fn load_startup_config(default_config: StartupConfig) -> StartupConfig {
    let Some(path) = startup_config_path() else {
        return default_config;
    };
    let Ok(contents) = std::fs::read_to_string(path) else {
        return default_config;
    };
    let default_sample_disc = preferred_asset_path(default_sample_disc_asset());
    let startup_disc_locked = default_config.startup_disc.is_none()
        || default_config
            .startup_disc
            .as_ref()
            .is_some_and(|path| path != &default_sample_disc);
    let mut config = default_config;
    for line in contents.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        match key {
            "machine" => {
                if value == MachineKind::BbcModelB.label() {
                    config.machine = MachineKind::BbcModelB;
                }
            }
            "os_rom" => {
                if !value.is_empty() {
                    config.os_rom_path = PathBuf::from(value);
                }
            }
            "dfs_chip" => {
                if value == DfsChipKind::Wd1770.label() {
                    config.dfs_chip = DfsChipKind::Wd1770;
                }
            }
            "drives" => {
                if value == DriveConfig::Drive0Only.label() {
                    config.drives = DriveConfig::Drive0Only;
                }
            }
            "startup_disc" => {
                if !startup_disc_locked {
                    config.startup_disc = if value.is_empty() {
                        None
                    } else {
                        Some(PathBuf::from(value))
                    };
                }
            }
            "second_processor" => {
                if value == SecondProcessorKind::None.label() {
                    config.second_processor = SecondProcessorKind::None;
                } else if value == SecondProcessorKind::Acorn6502.label() {
                    config.second_processor = SecondProcessorKind::Acorn6502;
                } else if value == SecondProcessorKind::AcornZ80.label() {
                    config.second_processor = SecondProcessorKind::AcornZ80;
                }
            }
            "second_processor_rom" => {
                config.second_processor_rom_path = if value.is_empty() {
                    None
                } else {
                    Some(PathBuf::from(value))
                };
            }
            "second_processor_z80_rom" => {
                config.second_processor_z80_rom_path = if value.is_empty() {
                    None
                } else {
                    Some(PathBuf::from(value))
                };
            }
            "econet_enabled" => config.econet_enabled = value == "1",
            "rendering_enabled" => config.runtime.rendering_enabled = value == "1",
            "throttle_enabled" => config.runtime.throttle_enabled = value == "1",
            "fps_limit" => {
                if let Ok(limit) = value.parse::<u32>() {
                    config.runtime.fps_limit = limit;
                }
            }
            "crt_blur" => config.runtime.crt_blur = value == "1",
            k if k.starts_with("paged_rom_") => {
                if let Ok(slot) = k["paged_rom_".len()..].parse::<usize>() {
                    if slot < 16 {
                        config.paged_rom_slots[slot] = if value.is_empty() {
                            None
                        } else {
                            Some(PathBuf::from(value))
                        };
                    }
                }
            }
            k if k.starts_with("sideways_ram_") => {
                if let Ok(slot) = k["sideways_ram_".len()..].parse::<usize>() {
                    if slot < 16 {
                        config.sideways_ram_slots[slot] = value == "1";
                    }
                }
            }
            _ => {}
        }
    }
    config
}

pub fn file_name_label(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| path.display().to_string())
}

pub fn rom_title_from_bytes(data: &[u8]) -> String {
    if data.len() < 10 {
        return String::new();
    }
    let start = 9usize;
    let end = data[start..]
        .iter()
        .position(|&b| b == 0)
        .map(|p| start + p)
        .unwrap_or(data.len().min(start + 32));
    data[start..end]
        .iter()
        .filter(|&&b| b >= 32 && b < 127)
        .map(|&b| b as char)
        .collect()
}

pub fn rom_title_from_file(path: &Path) -> String {
    std::fs::read(path)
        .map(|data| rom_title_from_bytes(&data))
        .unwrap_or_default()
}

pub fn build_bbc_from_startup_config(config: &StartupConfig, opts: &DebugOpts) -> Result<Bbc> {
    match config.machine {
        MachineKind::BbcModelB => {}
    }
    match config.dfs_chip {
        DfsChipKind::Wd1770 => {}
    }
    match config.drives {
        DriveConfig::Drive0Only => {}
    }
    match config.second_processor {
        SecondProcessorKind::None => {}
        SecondProcessorKind::Acorn6502 => {}
        SecondProcessorKind::AcornZ80 => {}
    }

    let os_rom = std::fs::read(&config.os_rom_path)
        .with_context(|| format!("Failed to load {}", config.os_rom_path.display()))?;

    let basic_slot = config.paged_rom_slots[15].as_deref();
    let basic_rom = if let Some(p) = basic_slot {
        std::fs::read(p).with_context(|| format!("Failed to load {}", p.display()))?
    } else {
        let basic_path = preferred_asset_path(required_rom_asset(BASIC_ROM_FILENAME));
        std::fs::read(&basic_path)
            .with_context(|| format!("Failed to load {}", basic_path.display()))?
    };

    let mut bbc = Bbc::new(os_rom, basic_rom);

    for (slot, path) in config.paged_rom_slots.iter().enumerate() {
        if slot == 15 {
            continue;
        }
        if let Some(rom_path) = path {
            match std::fs::read(rom_path) {
                Ok(data) => {
                    if config.sideways_ram_slots[slot] {
                        eprintln!("Loaded {} into slot {} (SRAM)", rom_path.display(), slot);
                        bbc.load_paged_sram(slot as u8, data);
                    } else {
                        eprintln!("Loaded {} into slot {}", rom_path.display(), slot);
                        bbc.load_paged_rom(slot as u8, data);
                    }
                }
                Err(err) => eprintln!("Warning: could not load {}: {err}", rom_path.display()),
            }
        }
    }

    if let Some(disc_path) = config.startup_disc.as_ref() {
        match DiscImage::load(disc_path) {
            Ok(disc) => {
                eprintln!("Loaded disc: {}", disc_path.display());
                bbc.insert_disc(disc);
            }
            Err(err) => eprintln!("Warning: could not load disc: {err}"),
        }
    }

    if config.second_processor == SecondProcessorKind::Acorn6502 {
        let rom_path = config
            .second_processor_rom_path
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("No Tube 6502 boot ROM configured"))?;
        let rom = std::fs::read(rom_path)
            .with_context(|| format!("Failed to load {}", rom_path.display()))?;
        bbc.enable_acorn_6502_second_processor(rom);
    } else if config.second_processor == SecondProcessorKind::AcornZ80 {
        let rom_path = config
            .second_processor_z80_rom_path
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("No Tube Z80 boot ROM configured"))?;
        let rom = std::fs::read(rom_path)
            .with_context(|| format!("Failed to load {}", rom_path.display()))?;
        bbc.enable_acorn_z80_second_processor(rom);
    }

    if let Some(trigger_pc) = opts.trace_exec_trigger_pc {
        let duration_cycles = opts.trace_exec_cycles.unwrap_or(4_000_000);
        let dir = debug_dir();
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("Failed to create debug dir '{}'", dir.display()))?;
        bbc.configure_exec_trace_on_pc_hit(trigger_pc, duration_cycles, &dir);
        eprintln!(
            "Execution trace armed: trigger=${:04X} duration={} output_dir={}",
            trigger_pc,
            duration_cycles,
            dir.display()
        );
    }

    Ok(bbc)
}
