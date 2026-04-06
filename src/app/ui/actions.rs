use super::types::{AppAction, EmuCommand};
use crate::app::assets::debug_dir;
use crate::app::config::{StartupConfig, save_startup_config};
use anyhow::Result;
use std::sync::mpsc;

pub struct UiState {
    pub rom_slot: u8,
    pub startup_config: StartupConfig,
}

impl UiState {
    pub fn new(startup_config: StartupConfig) -> Self {
        Self {
            rom_slot: 1,
            startup_config,
        }
    }

    pub fn set_status(&self, window: &winit::window::Window, msg: &str) {
        window.set_title(&format!("BBC Model B - {}", msg));
    }
}

pub fn load_disc_via_dialog(
    tx: &mpsc::Sender<EmuCommand>,
    ui: &mut UiState,
    window: &winit::window::Window,
) {
    if let Some(path) = rfd::FileDialog::new()
        .add_filter("Disc Images", &["ssd", "dsd", "adl", "adf", "img", "hfe"])
        .pick_file()
    {
        match crate::disc::DiscImage::load(&path) {
            Ok(d) => {
                let _ = tx.send(EmuCommand::LoadDisc(d));
                ui.startup_config.startup_disc = Some(path.clone());
                if let Err(err) = save_startup_config(&ui.startup_config) {
                    eprintln!("Warning: failed to save startup config: {err}");
                }
                ui.set_status(
                    window,
                    &format!(
                        "Disc: {}",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    ),
                );
            }
            Err(e) => ui.set_status(window, &format!("Error loading disc: {e}")),
        }
    }
}

pub fn load_rom_via_dialog(
    tx: &mpsc::Sender<EmuCommand>,
    ui: &UiState,
    window: &winit::window::Window,
    slot: u8,
) {
    if let Some(path) = rfd::FileDialog::new()
        .add_filter("ROM Images", &["rom", "bin"])
        .pick_file()
    {
        match std::fs::read(&path) {
            Ok(data) => {
                let _ = tx.send(EmuCommand::LoadRom { slot, data });
                ui.set_status(
                    window,
                    &format!(
                        "ROM slot {slot}: {}",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    ),
                );
            }
            Err(e) => ui.set_status(window, &format!("Error loading ROM: {e}")),
        }
    }
}

pub fn load_tape_via_dialog(
    tx: &mpsc::Sender<EmuCommand>,
    ui: &UiState,
    window: &winit::window::Window,
) {
    if let Some(path) = rfd::FileDialog::new()
        .add_filter("Tape Images", &["uef"])
        .pick_file()
    {
        match crate::tape::TapeImage::load_uef(&path) {
            Ok(image) => {
                let _ = tx.send(EmuCommand::LoadTape(image));
                ui.set_status(
                    window,
                    &format!(
                        "Tape: {}",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    ),
                );
            }
            Err(e) => ui.set_status(window, &format!("Error loading tape: {e}")),
        }
    }
}

pub fn apply_action(
    action: AppAction,
    tx: &mpsc::Sender<EmuCommand>,
    ui: &mut UiState,
    window: &winit::window::Window,
    control_flow: &mut winit::event_loop::ControlFlow,
    show_startup_config_dialog: Option<fn(&StartupConfig) -> Result<Option<StartupConfig>>>,
) {
    match action {
        AppAction::NewMachine => {
            #[cfg(target_os = "macos")]
            match show_startup_config_dialog.expect("macOS requires startup config dialog callback")(
                &ui.startup_config,
            ) {
                Ok(Some(config)) => {
                    ui.startup_config = config.clone();
                    if let Err(err) = save_startup_config(&ui.startup_config) {
                        eprintln!("Warning: failed to save startup config: {err}");
                    }
                    let _ = tx.send(EmuCommand::ReplaceMachine(config));
                    ui.set_status(window, "Machine restarted");
                }
                Ok(None) => {}
                Err(err) => ui.set_status(window, &format!("Configuration failed: {err}")),
            }
            #[cfg(not(target_os = "macos"))]
            ui.set_status(
                window,
                "Machine configuration dialog is only implemented on macOS",
            );
        }
        AppAction::OpenDisc => load_disc_via_dialog(tx, ui, window),
        AppAction::EjectDisc => {
            let _ = tx.send(EmuCommand::EjectDisc);
            ui.startup_config.startup_disc = None;
            if let Err(err) = save_startup_config(&ui.startup_config) {
                eprintln!("Warning: failed to save startup config: {err}");
            }
            ui.set_status(window, "Disc ejected");
        }
        AppAction::OpenTape => load_tape_via_dialog(tx, ui, window),
        AppAction::LoadRom => load_rom_via_dialog(tx, ui, window, ui.rom_slot),
        AppAction::Paste => match arboard::Clipboard::new().and_then(|mut cb| cb.get_text()) {
            Ok(text) => {
                let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
                let bytes: Vec<u8> = normalized
                    .bytes()
                    .map(|b| if b == b'\n' { 0x0D } else { b })
                    .collect();
                let _ = tx.send(EmuCommand::PasteText(bytes));
                ui.set_status(window, "Pasted text");
            }
            Err(err) => ui.set_status(window, &format!("Paste failed: {err}")),
        },
        AppAction::CaptureTrace => {
            let capture_dir = debug_dir();
            let base = capture_dir.join(format!(
                "trace-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0)
            ));
            let _ = tx.send(EmuCommand::CaptureTrace(base.clone()));
            ui.set_status(window, &format!("Capturing trace to {}.*", base.display()));
        }
        AppAction::ToggleRendering => {
            let _ = tx.send(EmuCommand::ToggleRendering);
            ui.startup_config.runtime.rendering_enabled =
                !ui.startup_config.runtime.rendering_enabled;
            if let Err(err) = save_startup_config(&ui.startup_config) {
                eprintln!("Warning: failed to save startup config: {err}");
            }
        }
        AppAction::ToggleThrottle => {
            let _ = tx.send(EmuCommand::ToggleThrottle);
            ui.startup_config.runtime.throttle_enabled =
                !ui.startup_config.runtime.throttle_enabled;
            if let Err(err) = save_startup_config(&ui.startup_config) {
                eprintln!("Warning: failed to save startup config: {err}");
            }
        }
        AppAction::ToggleCrtBlur => {
            let _ = tx.send(EmuCommand::ToggleCrtBlur);
            ui.startup_config.runtime.crt_blur = !ui.startup_config.runtime.crt_blur;
            if let Err(err) = save_startup_config(&ui.startup_config) {
                eprintln!("Warning: failed to save startup config: {err}");
            }
        }
        AppAction::HardBreak => {
            let _ = tx.send(EmuCommand::HardBreak);
            ui.set_status(window, "Hard break");
        }
        AppAction::Quit => {
            let _ = tx.send(EmuCommand::Shutdown);
            *control_flow = winit::event_loop::ControlFlow::Exit;
        }
        AppAction::RomSlotUp => {
            ui.rom_slot = (ui.rom_slot + 1).min(15);
            ui.set_status(window, &format!("ROM slot {}", ui.rom_slot));
        }
        AppAction::RomSlotDown => {
            ui.rom_slot = ui.rom_slot.saturating_sub(1);
            ui.set_status(window, &format!("ROM slot {}", ui.rom_slot));
        }
        AppAction::ToggleDebugWindow => {}
    }
}
