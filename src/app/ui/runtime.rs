use super::actions::UiState;
use super::actions::apply_action;
use super::splash::clear_main_frame;
use super::splash::{
    StartupAssetPrompt, StartupScreen, build_asset_prompt_frame, build_splash_frame,
};
use super::types::{DebugStats, EmuCommand, UiEvent};
use crate::app::assets::{
    check_required_assets, download_assets, optional_download_assets,
    required_rom_assets_present_locally,
};
use crate::app::cli::DebugOpts;
use crate::app::config::{StartupConfig, build_bbc_from_startup_config};
use crate::app::ui::types::{DEBUG_WINDOW_HEIGHT, DEBUG_WINDOW_WIDTH};
use crate::audio;
use crate::display::{DisplayPipeline, DisplaySnapshot};
use crate::renderer;
use anyhow::Result;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

const WINDOW_SCALE: f64 = 1.0;
const MAIN_WINDOW_PADDING: f64 = 24.0;
const SPLASH_WINDOW_WIDTH: u32 = 640;
const SPLASH_WINDOW_HEIGHT: u32 = 400;
const SPLASH_MIN_DURATION: Duration = Duration::from_millis(1800);

fn main_window_size(width: u32, height: u32, scale: f64) -> winit::dpi::LogicalSize<f64> {
    winit::dpi::LogicalSize::new(
        width as f64 * scale + MAIN_WINDOW_PADDING * 2.0,
        height as f64 * scale + MAIN_WINDOW_PADDING * 2.0,
    )
}

fn composite_main_frame_with_padding(
    src: &[u8],
    src_width: usize,
    src_height: usize,
    dst: &mut [u8],
    dst_width: usize,
    dst_height: usize,
    padding_px: usize,
) {
    for pixel in dst.chunks_exact_mut(4) {
        pixel[0] = 0;
        pixel[1] = 0;
        pixel[2] = 0;
        pixel[3] = 0xFF;
    }

    let inner_width = dst_width.saturating_sub(padding_px.saturating_mul(2));
    let inner_height = dst_height.saturating_sub(padding_px.saturating_mul(2));
    if inner_width == 0 || inner_height == 0 || src_width == 0 || src_height == 0 {
        return;
    }

    let scale_x = inner_width as f32 / src_width as f32;
    let scale_y = inner_height as f32 / src_height as f32;
    let scale = scale_x.min(scale_y);
    if scale <= 0.0 {
        return;
    }

    let scaled_width = ((src_width as f32 * scale).floor() as usize).max(1);
    let scaled_height = ((src_height as f32 * scale).floor() as usize).max(1);
    let offset_x = (dst_width.saturating_sub(scaled_width)) / 2;
    let offset_y = (dst_height.saturating_sub(scaled_height)) / 2;

    for y in 0..scaled_height {
        let src_y = ((y as f32 / scaled_height as f32) * src_height as f32).floor() as usize;
        let src_y = src_y.min(src_height - 1);
        for x in 0..scaled_width {
            let src_x = ((x as f32 / scaled_width as f32) * src_width as f32).floor() as usize;
            let src_x = src_x.min(src_width - 1);

            let src_idx = (src_y * src_width + src_x) * 4;
            let dst_idx = ((offset_y + y) * dst_width + (offset_x + x)) * 4;
            dst[dst_idx..dst_idx + 4].copy_from_slice(&src[src_idx..src_idx + 4]);
        }
    }
}

pub fn start_gui_runtime<CaptureFn, SpawnFn>(
    event_loop: &winit::event_loop::EventLoopWindowTarget<UiEvent>,
    startup_config: &StartupConfig,
    display_pipeline: Arc<DisplayPipeline>,
    host_keys: Arc<Mutex<HashSet<(u8, u8)>>>,
    proxy: winit::event_loop::EventLoopProxy<UiEvent>,
    dump_audio_path: Option<PathBuf>,
    audio_buffer: audio::AudioBuffer,
    sample_rate: u32,
    opts: DebugOpts,
    capture_frame_state: CaptureFn,
    spawn_emulation_thread: SpawnFn,
) -> Result<(
    UiState,
    Arc<winit::window::Window>,
    pixels::Pixels,
    mpsc::Sender<EmuCommand>,
)>
where
    CaptureFn: Fn(&mut crate::machine::Bbc, bool) -> Vec<u8>,
    SpawnFn: FnOnce(
        crate::machine::Bbc,
        Arc<DisplayPipeline>,
        Arc<Mutex<HashSet<(u8, u8)>>>,
        mpsc::Receiver<EmuCommand>,
        winit::event_loop::EventLoopProxy<UiEvent>,
        Option<PathBuf>,
        Option<audio::AudioBuffer>,
        u32,
        crate::app::config::RuntimeConfig,
        DebugOpts,
    ),
{
    use pixels::wgpu::Color;
    use pixels::{PixelsBuilder, SurfaceTexture};
    use renderer::{SCREEN_HEIGHT, SCREEN_WIDTH};
    use winit::window::WindowBuilder;

    let runtime_config = startup_config.runtime;
    let mut bbc = build_bbc_from_startup_config(startup_config, &opts)?;
    bbc.sound.set_sample_rate(sample_rate);
    bbc.tape.set_sample_rate(sample_rate);

    if runtime_config.rendering_enabled {
        let mut pixels_vec = capture_frame_state(&mut bbc, true);
        if runtime_config.crt_blur {
            renderer::apply_crt_blur(
                &mut pixels_vec,
                renderer::SCREEN_WIDTH,
                renderer::SCREEN_HEIGHT,
            );
        }
        display_pipeline.publish_frame(crate::display::DisplayFrame {
            sequence: 0,
            pixels: pixels_vec.into(),
            raster_ms: 0.0,
            crt_blur_ms: 0.0,
            interpretation: crate::display::DisplayInterpretation {
                ula_control: bbc.sheila.video_ula.control & 0xFE,
                h_displayed: bbc.sheila.crtc.h_displayed(),
                v_displayed: bbc.sheila.crtc.v_displayed(),
                scanlines_per_row: bbc.sheila.crtc.scanlines_per_row(),
                bitmap_screen_len: renderer::bitmap_screen_len(bbc.sheila.sys_via.ic32),
            },
        });
    }

    let window = Arc::new(
        WindowBuilder::new()
            .with_title("BBC Model B")
            .with_inner_size(main_window_size(
                SCREEN_WIDTH as u32,
                SCREEN_HEIGHT as u32,
                WINDOW_SCALE,
            ))
            .with_min_inner_size(main_window_size(
                SCREEN_WIDTH as u32,
                SCREEN_HEIGHT as u32,
                0.5,
            ))
            .with_visible(true)
            .with_resizable(true)
            .build(event_loop)?,
    );

    let window_size = window.inner_size();
    let surface = SurfaceTexture::new(window_size.width, window_size.height, &*window);
    let mut pixels = PixelsBuilder::new(window_size.width, window_size.height, surface)
        .clear_color(Color {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        })
        .build()?;
    clear_main_frame(pixels.frame_mut());

    let (cmd_tx, cmd_rx) = mpsc::channel();
    spawn_emulation_thread(
        bbc,
        display_pipeline,
        host_keys,
        cmd_rx,
        proxy,
        dump_audio_path,
        Some(audio_buffer),
        sample_rate,
        runtime_config,
        opts,
    );

    window.request_redraw();
    Ok((UiState::new(startup_config.clone()), window, pixels, cmd_tx))
}

pub fn toggle_debug_window(
    event_loop: &winit::event_loop::EventLoopWindowTarget<UiEvent>,
    debug_window: &mut Option<std::sync::Arc<winit::window::Window>>,
    debug_pixels: &mut Option<pixels::Pixels>,
    stats: DebugStats,
    render_debug_window: fn(&mut [u8], DebugStats),
) {
    use pixels::SurfaceTexture;
    use std::sync::Arc;
    use winit::{dpi::LogicalSize, window::WindowBuilder};

    if debug_window.is_some() {
        *debug_pixels = None;
        *debug_window = None;
        return;
    }

    let Ok(new_window) = WindowBuilder::new()
        .with_title("Debug")
        .with_inner_size(LogicalSize::new(DEBUG_WINDOW_WIDTH, DEBUG_WINDOW_HEIGHT))
        .with_min_inner_size(LogicalSize::new(DEBUG_WINDOW_WIDTH, DEBUG_WINDOW_HEIGHT))
        .with_resizable(false)
        .build(event_loop)
    else {
        return;
    };

    let new_window = Arc::new(new_window);
    let size = new_window.inner_size();
    let surface = SurfaceTexture::new(size.width, size.height, &*new_window);
    let Ok(mut new_pixels) = pixels::Pixels::new(DEBUG_WINDOW_WIDTH, DEBUG_WINDOW_HEIGHT, surface)
    else {
        return;
    };
    render_debug_window(new_pixels.frame_mut(), stats);
    *debug_pixels = Some(new_pixels);
    *debug_window = Some(new_window);
}

pub fn run_gui<MenuHandle, SetDockIcon, InstallMenu, ShowError, CaptureFn, SpawnFn>(
    initial_startup_config: StartupConfig,
    dump_audio_path: Option<PathBuf>,
    opts: DebugOpts,
    set_dock_icon: SetDockIcon,
    install_macos_menu: InstallMenu,
    show_error_alert: ShowError,
    startup_config_dialog: Option<fn(&StartupConfig) -> Result<Option<StartupConfig>>>,
    asset_download_window: Option<
        fn(
            &[crate::app::assets::MissingAsset],
            &[crate::app::assets::RequiredAsset],
            Option<&str>,
        ) -> Result<Option<Vec<crate::app::assets::RequiredAsset>>>,
    >,
    capture_frame_state: CaptureFn,
    spawn_emulation_thread: SpawnFn,
) -> Result<()>
where
    MenuHandle: 'static,
    SetDockIcon: Fn() + 'static,
    InstallMenu: Fn() -> Result<MenuHandle> + 'static,
    ShowError: Fn(&str, &str) + 'static,
    CaptureFn: Copy + Fn(&mut crate::machine::Bbc, bool) -> Vec<u8> + 'static,
    SpawnFn: Copy
        + Fn(
            crate::machine::Bbc,
            Arc<DisplayPipeline>,
            Arc<Mutex<HashSet<(u8, u8)>>>,
            mpsc::Receiver<EmuCommand>,
            winit::event_loop::EventLoopProxy<UiEvent>,
            Option<PathBuf>,
            Option<audio::AudioBuffer>,
            u32,
            crate::app::config::RuntimeConfig,
            DebugOpts,
        ) + 'static,
{
    use pixels::{Pixels, SurfaceTexture};
    #[cfg(target_os = "macos")]
    use winit::platform::macos::EventLoopBuilderExtMacOS;
    use winit::{
        event::{ElementState, Event, KeyboardInput, ModifiersState, VirtualKeyCode, WindowEvent},
        event_loop::{ControlFlow, EventLoopBuilder},
        window::{Window, WindowBuilder},
    };

    let mut had_local_roms = required_rom_assets_present_locally();
    let mut startup_config = initial_startup_config.clone();
    let mut ui = UiState::new(startup_config.clone());
    let mut modifiers = ModifiersState::empty();

    let mut event_loop_builder = EventLoopBuilder::<UiEvent>::with_user_event();
    #[cfg(target_os = "macos")]
    event_loop_builder.with_default_menu(false);
    let event_loop = event_loop_builder.build();
    let proxy = event_loop.create_proxy();

    #[cfg(target_os = "macos")]
    set_dock_icon();

    let display_pipeline = Arc::new(DisplayPipeline::new());
    let host_keys = Arc::new(Mutex::new(HashSet::<(u8, u8)>::new()));
    let audio_buffer = audio::AudioBuffer::new(48_000);
    let (audio_output, sample_rate) = audio::AudioOutput::new(audio_buffer.clone())?;
    let splash_window = Arc::new(
        WindowBuilder::new()
            .with_title("Acorn Proton")
            .with_inner_size(winit::dpi::LogicalSize::new(
                SPLASH_WINDOW_WIDTH,
                SPLASH_WINDOW_HEIGHT,
            ))
            .with_min_inner_size(winit::dpi::LogicalSize::new(
                SPLASH_WINDOW_WIDTH,
                SPLASH_WINDOW_HEIGHT,
            ))
            .with_resizable(false)
            .build(&event_loop)?,
    );
    let splash_window_id = splash_window.id();
    let splash_size = splash_window.inner_size();
    let splash_surface =
        SurfaceTexture::new(splash_size.width, splash_size.height, &*splash_window);
    let mut splash_pixels = Pixels::new(SPLASH_WINDOW_WIDTH, SPLASH_WINDOW_HEIGHT, splash_surface)?;
    let splash_frame =
        build_splash_frame(SPLASH_WINDOW_WIDTH as usize, SPLASH_WINDOW_HEIGHT as usize);
    splash_pixels.frame_mut().copy_from_slice(&splash_frame);
    splash_window.request_redraw();

    let mut splash_visible = true;
    let mut startup_screen = StartupScreen::Splash;
    let splash_started_at = Instant::now();
    let mut startup_prepared = false;
    let mut window: Option<Arc<Window>> = None;
    let mut pixels: Option<Pixels> = None;
    let mut main_window_id = None;
    let mut cmd_tx: Option<mpsc::Sender<EmuCommand>> = None;
    let mut debug_window: Option<Arc<Window>> = None;
    let mut debug_pixels: Option<Pixels> = None;
    let mut exiting = false;
    let mut latest_debug = DebugStats {
        speed_percent: 100.0,
        effective_mhz: 2.0,
        fps: 50.0,
        frame_ms: 20.0,
        vsync_align_ms: 0.0,
        frame_emulation_ms: 0.0,
        snapshot_ms: 0.0,
        raster_ms: 0.0,
        crt_blur_ms: 0.0,
        ui_present_ms: 0.0,
        frames_produced: 0,
        frames_presented: 0,
        frames_dropped: 0,
        ui_idle_redraws: 0,
        pc: 0,
    };
    let mut latest_frame: Option<DisplaySnapshot> = None;
    let mut latest_frame_sequence = 0u64;
    let mut last_presented_sequence = 0u64;
    let mut last_presented_at: Option<Instant> = None;

    #[cfg(target_os = "macos")]
    let _mac_menu = Some(install_macos_menu()?);
    #[cfg(not(target_os = "macos"))]
    let _mac_menu: Option<MenuHandle> = None;

    event_loop.run(move |event, event_loop, control_flow| {
        let _keep_audio_alive = &audio_output;
        *control_flow = if exiting {
            ControlFlow::Exit
        } else if splash_visible && !startup_prepared {
            match startup_screen {
                StartupScreen::Splash => {
                    ControlFlow::WaitUntil(splash_started_at + SPLASH_MIN_DURATION)
                }
                _ => ControlFlow::Wait,
            }
        } else {
            ControlFlow::Wait
        };

        match event {
            Event::UserEvent(UiEvent::FrameReady(sequence)) => {
                if let Some(frame) = display_pipeline.snapshot() {
                    latest_frame_sequence = frame.sequence;
                    latest_frame = Some(frame);
                }
                latest_debug.frames_presented = latest_frame_sequence;
                if let Some(window) = window.as_ref() {
                    if sequence >= latest_frame_sequence {
                        window.request_redraw();
                    }
                }
            }
            Event::UserEvent(UiEvent::DebugUpdate(stats)) => {
                latest_debug = DebugStats {
                    fps: latest_debug.fps,
                    frame_ms: latest_debug.frame_ms,
                    ui_present_ms: latest_debug.ui_present_ms,
                    frames_presented: latest_debug.frames_presented,
                    ui_idle_redraws: latest_debug.ui_idle_redraws,
                    ..stats
                };
                if let Some(debug_window) = debug_window.as_ref() {
                    debug_window.request_redraw();
                }
            }
            Event::UserEvent(UiEvent::Status(msg)) => {
                if let Some(window) = window.as_ref() {
                    ui.set_status(window, &msg);
                }
            }
            Event::MainEventsCleared => {
                if splash_visible {
                    splash_window.request_redraw();
                }
                if !startup_prepared {
                    match &mut startup_screen {
                        StartupScreen::Splash if splash_started_at.elapsed() >= SPLASH_MIN_DURATION => {
                            #[cfg(target_os = "macos")]
                            {
                                let missing_assets = check_required_assets();
                                if missing_assets.is_empty() {
                                    startup_prepared = true;
                                } else if let Some(show_asset_download_window) = asset_download_window {
                                    let optional_assets = optional_download_assets();
                                    let mut last_error: Option<String> = None;
                                    loop {
                                        let selected_assets = match show_asset_download_window(
                                            &missing_assets,
                                            &optional_assets,
                                            last_error.as_deref(),
                                        ) {
                                            Ok(Some(selected_assets)) => selected_assets,
                                            Ok(None) => {
                                                exiting = true;
                                                *control_flow = ControlFlow::Exit;
                                                return;
                                            }
                                            Err(err) => {
                                                show_error_alert(
                                                    "Failed to open Proton setup",
                                                    &format!("{err:#}"),
                                                );
                                                exiting = true;
                                                *control_flow = ControlFlow::Exit;
                                                return;
                                            }
                                        };

                                        match download_assets(&selected_assets) {
                                            Ok(()) => {
                                                startup_config = StartupConfig::from_opts(&opts);
                                                startup_config.startup_disc = None;
                                                crate::app::config::normalize_startup_config_paths(
                                                    &mut startup_config,
                                                    true,
                                                );
                                                if let Err(err) =
                                                    crate::app::config::save_startup_config(
                                                        &startup_config,
                                                    )
                                                {
                                                    eprintln!(
                                                        "Warning: failed to save fresh startup config: {err}"
                                                    );
                                                }
                                                had_local_roms = true;
                                                startup_prepared = true;
                                                startup_screen = StartupScreen::Splash;
                                                splash_window.request_redraw();
                                                break;
                                            }
                                            Err(err) => {
                                                eprintln!("Asset download failed: {err:#}");
                                                last_error = Some(format!(
                                                    "Download failed: {}",
                                                    err.root_cause()
                                                ));
                                            }
                                        }
                                    }
                                } else {
                                    splash_window.set_title("Acorn Proton Downloads");
                                    startup_screen = StartupScreen::AssetPrompt(
                                        StartupAssetPrompt::new(
                                            missing_assets,
                                            optional_download_assets(),
                                        ),
                                    );
                                    splash_window.request_redraw();
                                }
                            }
                            #[cfg(not(target_os = "macos"))]
                            {
                                startup_prepared = true;
                            }
                        }
                        StartupScreen::Downloading(prompt) => {
                            let assets_to_download = prompt.selected_assets();
                            match download_assets(&assets_to_download) {
                                Ok(()) => {
                                    startup_config = StartupConfig::from_opts(&opts);
                                    startup_config.startup_disc = None;
                                    crate::app::config::normalize_startup_config_paths(
                                        &mut startup_config,
                                        true,
                                    );
                                    if let Err(err) =
                                        crate::app::config::save_startup_config(&startup_config)
                                    {
                                        eprintln!(
                                            "Warning: failed to save fresh startup config: {err}"
                                        );
                                    }
                                    had_local_roms = true;
                                    startup_prepared = true;
                                    startup_screen = StartupScreen::Splash;
                                    splash_window.request_redraw();
                                }
                                Err(err) => {
                                    eprintln!("Asset download failed: {err:#}");
                                    prompt.error_message =
                                        Some(format!("Download failed: {}", err.root_cause()));
                                    startup_screen = StartupScreen::AssetPrompt(prompt.clone());
                                    splash_window.request_redraw();
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if startup_prepared && window.is_none() {
                    if !had_local_roms {
                        startup_config = StartupConfig::from_opts(&opts);
                        startup_config.startup_disc = None;
                        if let Err(err) = crate::app::config::save_startup_config(&startup_config) {
                            eprintln!("Warning: failed to save fresh startup config: {err}");
                        }
                    }
                    crate::app::config::normalize_startup_config_paths(
                        &mut startup_config,
                        had_local_roms,
                    );
                    match start_gui_runtime(
                        &event_loop,
                        &startup_config,
                        display_pipeline.clone(),
                        host_keys.clone(),
                        proxy.clone(),
                        dump_audio_path.clone(),
                        audio_buffer.clone(),
                        sample_rate,
                        opts.clone(),
                        capture_frame_state,
                        spawn_emulation_thread,
                    ) {
                        Ok((new_ui, new_window, new_pixels, new_cmd_tx)) => {
                            ui = new_ui;
                            main_window_id = Some(new_window.id());
                            pixels = Some(new_pixels);
                            cmd_tx = Some(new_cmd_tx);
                            window = Some(new_window);
                            splash_visible = false;
                            splash_window.set_visible(false);
                        }
                        Err(err) => {
                            show_error_alert("Failed to start emulator", &format!("{err:#}"));
                            splash_visible = false;
                            splash_window.set_visible(false);
                            exiting = true;
                            *control_flow = ControlFlow::Exit;
                            return;
                        }
                    }
                }
                #[cfg(target_os = "macos")]
                {
                    use muda::MenuEvent;
                    while let Ok(event) = MenuEvent::receiver().try_recv() {
                        let action = match event.id().as_ref() {
                            "new_machine" => Some(super::types::AppAction::NewMachine),
                            "open_disc" => Some(super::types::AppAction::OpenDisc),
                            "open_tape" => Some(super::types::AppAction::OpenTape),
                            "eject_disc" => Some(super::types::AppAction::EjectDisc),
                            "load_rom" => Some(super::types::AppAction::LoadRom),
                            "paste" => Some(super::types::AppAction::Paste),
                            "capture_trace" => Some(super::types::AppAction::CaptureTrace),
                            "toggle_debug_window" => {
                                Some(super::types::AppAction::ToggleDebugWindow)
                            }
                            "toggle_rendering" => Some(super::types::AppAction::ToggleRendering),
                            "toggle_throttle" => Some(super::types::AppAction::ToggleThrottle),
                            "toggle_crt_blur" => Some(super::types::AppAction::ToggleCrtBlur),
                            "hard_break" => Some(super::types::AppAction::HardBreak),
                            "rom_slot_up" => Some(super::types::AppAction::RomSlotUp),
                            "rom_slot_down" => Some(super::types::AppAction::RomSlotDown),
                            "quit" => Some(super::types::AppAction::Quit),
                            _ => None,
                        };
                        if let Some(action) = action {
                            if matches!(action, super::types::AppAction::ToggleDebugWindow) {
                                toggle_debug_window(
                                    &event_loop,
                                    &mut debug_window,
                                    &mut debug_pixels,
                                    latest_debug,
                                    crate::app::ui::splash::render_debug_window,
                                );
                                continue;
                            }
                            if let (Some(cmd_tx), Some(window)) = (cmd_tx.as_ref(), window.as_ref())
                            {
                                apply_action(
                                    action,
                                    cmd_tx,
                                    &mut ui,
                                    window,
                                    control_flow,
                                    startup_config_dialog,
                                );
                                if matches!(*control_flow, ControlFlow::Exit) {
                                    exiting = true;
                                }
                            } else if matches!(action, super::types::AppAction::Quit) {
                                exiting = true;
                                *control_flow = ControlFlow::Exit;
                            }
                        }
                    }
                }
            }
            Event::RedrawRequested(window_id) => {
                if window_id == splash_window_id {
                    let startup_frame = match &startup_screen {
                        StartupScreen::Splash => {
                            build_splash_frame(SPLASH_WINDOW_WIDTH as usize, SPLASH_WINDOW_HEIGHT as usize)
                        }
                        StartupScreen::AssetPrompt(prompt) | StartupScreen::Downloading(prompt) => {
                            build_asset_prompt_frame(
                                SPLASH_WINDOW_WIDTH as usize,
                                SPLASH_WINDOW_HEIGHT as usize,
                                prompt,
                            )
                        }
                    };
                    splash_pixels.frame_mut().copy_from_slice(&startup_frame);
                    if splash_pixels.render().is_err() {
                        exiting = true;
                        *control_flow = ControlFlow::Exit;
                    }
                } else if main_window_id.is_some_and(|id| id == window_id) {
                    if let Some(frame) = display_pipeline.snapshot() {
                        latest_frame_sequence = frame.sequence;
                        latest_debug.frames_presented = latest_frame_sequence;
                        latest_frame = Some(frame);
                    } else {
                        latest_debug.ui_idle_redraws = latest_debug.ui_idle_redraws.saturating_add(1);
                    }
                    if let (Some(frame), Some(pixels)) = (latest_frame.as_ref(), pixels.as_mut()) {
                        let present_start = Instant::now();
                        let frame_width = pixels.texture().width() as usize;
                        let frame_height = pixels.texture().height() as usize;
                        let padding_px = window
                            .as_ref()
                            .map(|window| (MAIN_WINDOW_PADDING * window.scale_factor()) as usize)
                            .unwrap_or(MAIN_WINDOW_PADDING as usize);
                        let frame_buffer = pixels.frame_mut();
                        composite_main_frame_with_padding(
                            frame.pixels.as_ref(),
                            renderer::SCREEN_WIDTH,
                            renderer::SCREEN_HEIGHT,
                            frame_buffer,
                            frame_width,
                            frame_height,
                            padding_px,
                        );
                        latest_debug.raster_ms = frame.raster_ms;
                        latest_debug.crt_blur_ms = frame.crt_blur_ms;
                        latest_debug.ui_present_ms = present_start.elapsed().as_secs_f32() * 1000.0;
                        if frame.sequence > last_presented_sequence {
                            if let Some(previous_presented_at) = last_presented_at {
                                let frame_dt =
                                    present_start.saturating_duration_since(previous_presented_at);
                                let frame_ms = frame_dt.as_secs_f32() * 1000.0;
                                if frame_ms > 0.0 {
                                    latest_debug.frame_ms = frame_ms;
                                    latest_debug.fps = 1000.0 / frame_ms;
                                }
                            }
                            last_presented_sequence = frame.sequence;
                            last_presented_at = Some(present_start);
                            latest_debug.frames_presented = last_presented_sequence;
                        }
                    }
                    if let Some(pixels) = pixels.as_mut() {
                        if pixels.render().is_err() {
                            exiting = true;
                            *control_flow = ControlFlow::Exit;
                        }
                    }
                } else if debug_window
                    .as_ref()
                    .map(|debug_window| debug_window.id() == window_id)
                    .unwrap_or(false)
                {
                    if let Some(debug_surface) = debug_pixels.as_mut() {
                        crate::app::ui::splash::render_debug_window(
                            debug_surface.frame_mut(),
                            latest_debug,
                        );
                        if debug_surface.render().is_err() {
                            debug_pixels = None;
                            debug_window = None;
                        }
                    }
                }
            }
            Event::WindowEvent { window_id, event } => match event {
                WindowEvent::CloseRequested => {
                    if window_id == splash_window_id {
                        exiting = true;
                        *control_flow = ControlFlow::Exit;
                    } else if main_window_id.is_some_and(|id| id == window_id) {
                        if let Some(cmd_tx) = cmd_tx.as_ref() {
                            let _ = cmd_tx.send(EmuCommand::Shutdown);
                        }
                        exiting = true;
                        *control_flow = ControlFlow::Exit;
                    } else if debug_window
                        .as_ref()
                        .map(|debug_window| debug_window.id() == window_id)
                        .unwrap_or(false)
                    {
                        debug_pixels = None;
                        debug_window = None;
                    }
                }
                WindowEvent::Resized(size) => {
                    if window_id == splash_window_id {
                        if splash_pixels.resize_surface(size.width, size.height).is_err() {
                            exiting = true;
                            *control_flow = ControlFlow::Exit;
                        }
                    } else if main_window_id.is_some_and(|id| id == window_id) {
                        if let Some(pixels) = pixels.as_mut() {
                            if pixels.resize_buffer(size.width, size.height).is_err()
                                || pixels.resize_surface(size.width, size.height).is_err()
                            {
                                exiting = true;
                                *control_flow = ControlFlow::Exit;
                            }
                        }
                    } else if let Some(debug_surface) = debug_pixels.as_mut() {
                        if debug_window
                            .as_ref()
                            .map(|debug_window| debug_window.id() == window_id)
                            .unwrap_or(false)
                            && debug_surface.resize_surface(size.width, size.height).is_err()
                        {
                            debug_pixels = None;
                            debug_window = None;
                        }
                    }
                }
                WindowEvent::ScaleFactorChanged { new_inner_size, .. } => {
                    if window_id == splash_window_id {
                        if splash_pixels
                            .resize_surface(new_inner_size.width, new_inner_size.height)
                            .is_err()
                        {
                            exiting = true;
                            *control_flow = ControlFlow::Exit;
                        }
                    } else if main_window_id.is_some_and(|id| id == window_id) {
                        if let Some(pixels) = pixels.as_mut() {
                            if pixels
                                .resize_buffer(new_inner_size.width, new_inner_size.height)
                                .is_err()
                                || pixels
                                    .resize_surface(new_inner_size.width, new_inner_size.height)
                                    .is_err()
                            {
                                exiting = true;
                                *control_flow = ControlFlow::Exit;
                            }
                        }
                    } else if let Some(debug_surface) = debug_pixels.as_mut() {
                        if debug_window
                            .as_ref()
                            .map(|debug_window| debug_window.id() == window_id)
                            .unwrap_or(false)
                            && debug_surface
                                .resize_surface(new_inner_size.width, new_inner_size.height)
                                .is_err()
                        {
                            debug_pixels = None;
                            debug_window = None;
                        }
                    }
                }
                WindowEvent::ModifiersChanged(new_mods) => {
                    if main_window_id.is_some_and(|id| id == window_id) {
                        modifiers = new_mods;
                    }
                }
                WindowEvent::CursorMoved { position, .. } => {
                    if window_id == splash_window_id {
                        let size = splash_window.inner_size();
                        let mapped_x =
                            position.x * SPLASH_WINDOW_WIDTH as f64 / size.width.max(1) as f64;
                        let mapped_y =
                            position.y * SPLASH_WINDOW_HEIGHT as f64 / size.height.max(1) as f64;
                        if let StartupScreen::AssetPrompt(prompt)
                        | StartupScreen::Downloading(prompt) = &mut startup_screen
                        {
                            prompt.cursor_pos = Some((mapped_x, mapped_y));
                            splash_window.request_redraw();
                        }
                        return;
                    }
                }
                WindowEvent::MouseInput {
                    state: ElementState::Pressed,
                    button: winit::event::MouseButton::Left,
                    ..
                } => {
                    if window_id == splash_window_id {
                        if let StartupScreen::AssetPrompt(prompt) = &mut startup_screen {
                            let Some((x, y)) = prompt.cursor_pos else {
                                return;
                            };
                            if prompt.toggle_checkbox_at(x, y) {
                                splash_window.request_redraw();
                                return;
                            }
                            if StartupAssetPrompt::quit_button_rect().contains(x, y) {
                                exiting = true;
                                *control_flow = ControlFlow::Exit;
                                return;
                            }
                            if StartupAssetPrompt::download_button_rect().contains(x, y) {
                                prompt.error_message =
                                    Some("Downloading selected assets...".to_string());
                                let mut downloading_prompt = prompt.clone();
                                downloading_prompt.cursor_pos = None;
                                startup_screen = StartupScreen::Downloading(downloading_prompt);
                                splash_window.request_redraw();
                            }
                        }
                        return;
                    }
                }
                WindowEvent::KeyboardInput {
                    input:
                        KeyboardInput {
                            virtual_keycode: Some(key),
                            state,
                            ..
                        },
                    ..
                } => {
                    if window_id == splash_window_id {
                        if state == ElementState::Pressed {
                            match key {
                                VirtualKeyCode::Escape => {
                                    exiting = true;
                                    *control_flow = ControlFlow::Exit;
                                    return;
                                }
                                VirtualKeyCode::Return => {
                                    if let StartupScreen::AssetPrompt(prompt) = &mut startup_screen {
                                        prompt.error_message =
                                            Some("Downloading selected assets...".to_string());
                                        let mut downloading_prompt = prompt.clone();
                                        downloading_prompt.cursor_pos = None;
                                        startup_screen =
                                            StartupScreen::Downloading(downloading_prompt);
                                        splash_window.request_redraw();
                                    }
                                    return;
                                }
                                _ => {}
                            }
                        }
                    }
                    if !main_window_id.is_some_and(|id| id == window_id) {
                        return;
                    }
                    let Some(cmd_tx) = cmd_tx.as_ref() else {
                        return;
                    };
                    let Some(window) = window.as_ref() else {
                        return;
                    };
                    let pressed = state == ElementState::Pressed;
                    let primary_mod = if cfg!(target_os = "macos") {
                        modifiers.logo()
                    } else {
                        modifiers.ctrl()
                    };

                    if pressed && key == VirtualKeyCode::F12 {
                        apply_action(
                            super::types::AppAction::HardBreak,
                            cmd_tx,
                            &mut ui,
                            window,
                            control_flow,
                            startup_config_dialog,
                        );
                        if matches!(*control_flow, ControlFlow::Exit) {
                            exiting = true;
                        }
                        return;
                    }

                    if pressed && primary_mod {
                        let action = match key {
                            VirtualKeyCode::O => {
                                if modifiers.shift() {
                                    Some(super::types::AppAction::LoadRom)
                                } else {
                                    Some(super::types::AppAction::OpenDisc)
                                }
                            }
                            VirtualKeyCode::N => Some(super::types::AppAction::NewMachine),
                            VirtualKeyCode::V => Some(super::types::AppAction::Paste),
                            VirtualKeyCode::T => {
                                if modifiers.shift() {
                                    Some(super::types::AppAction::OpenTape)
                                } else {
                                    Some(super::types::AppAction::CaptureTrace)
                                }
                            }
                            VirtualKeyCode::R => Some(super::types::AppAction::ToggleRendering),
                            VirtualKeyCode::Y => Some(super::types::AppAction::ToggleThrottle),
                            VirtualKeyCode::E => Some(super::types::AppAction::EjectDisc),
                            VirtualKeyCode::B => Some(super::types::AppAction::HardBreak),
                            VirtualKeyCode::Q => Some(super::types::AppAction::Quit),
                            VirtualKeyCode::Equals | VirtualKeyCode::NumpadAdd => {
                                Some(super::types::AppAction::RomSlotUp)
                            }
                            VirtualKeyCode::Minus | VirtualKeyCode::NumpadSubtract => {
                                Some(super::types::AppAction::RomSlotDown)
                            }
                            VirtualKeyCode::D => Some(super::types::AppAction::ToggleDebugWindow),
                            _ => None,
                        };
                        if let Some(action) = action {
                            if matches!(action, super::types::AppAction::ToggleDebugWindow) {
                                toggle_debug_window(
                                    event_loop,
                                    &mut debug_window,
                                    &mut debug_pixels,
                                    latest_debug,
                                    crate::app::ui::splash::render_debug_window,
                                );
                                return;
                            }
                            apply_action(
                                action,
                                cmd_tx,
                                &mut ui,
                                window,
                                control_flow,
                                startup_config_dialog,
                            );
                            if matches!(*control_flow, ControlFlow::Exit) {
                                exiting = true;
                            }
                            return;
                        }
                    }

                    if pressed {
                        if let Some((row, col)) = crate::keyboard::winit_to_bbc(key) {
                            if let Ok(mut keys) = host_keys.lock() {
                                keys.insert((row, col));
                            }
                        }
                    } else if let Some((row, col)) = crate::keyboard::winit_to_bbc(key) {
                        if let Ok(mut keys) = host_keys.lock() {
                            keys.remove(&(row, col));
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }
    });
}
