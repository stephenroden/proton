use crate::app::config::StartupConfig;
use crate::disc::DiscImage;
use crate::tape;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug)]
pub enum AppAction {
    NewMachine,
    OpenDisc,
    EjectDisc,
    OpenTape,
    LoadRom,
    Paste,
    CaptureTrace,
    ToggleRendering,
    ToggleThrottle,
    ToggleCrtBlur,
    HardBreak,
    Quit,
    RomSlotUp,
    RomSlotDown,
    ToggleDebugWindow,
}

pub enum UiEvent {
    FrameReady(u64),
    DebugUpdate(DebugStats),
    Status(String),
}

pub enum EmuCommand {
    ReplaceMachine(StartupConfig),
    LoadDisc(DiscImage),
    EjectDisc,
    LoadTape(tape::TapeImage),
    LoadRom { slot: u8, data: Vec<u8> },
    PasteText(Vec<u8>),
    CaptureTrace(PathBuf),
    ToggleRendering,
    ToggleThrottle,
    ToggleCrtBlur,
    HardBreak,
    Shutdown,
}

pub const DEBUG_WINDOW_WIDTH: u32 = 240;
pub const DEBUG_WINDOW_HEIGHT: u32 = 196;

#[derive(Clone, Copy, Debug)]
pub struct DebugStats {
    pub speed_percent: f32,
    pub effective_mhz: f32,
    pub fps: f32,
    pub frame_ms: f32,
    pub vsync_align_ms: f32,
    pub frame_emulation_ms: f32,
    pub snapshot_ms: f32,
    pub raster_ms: f32,
    pub crt_blur_ms: f32,
    pub ui_present_ms: f32,
    pub frames_produced: u64,
    pub frames_presented: u64,
    pub frames_dropped: u64,
    pub ui_idle_redraws: u64,
    pub pc: u16,
}
