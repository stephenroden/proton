use crate::app::capture::{
    CapturedDisplayState, StartupLog, capture_frame_state, stream_display_frame_with_input,
    write_frame_series_bundle, write_frame_series_details, write_trace_bundle,
};
use crate::app::cli::DebugOpts;
use crate::app::config::{RuntimeConfig, build_bbc_from_startup_config};
use crate::app::ui::types::{DebugStats, EmuCommand, UiEvent};
use crate::audio;
use crate::display::{
    DisplayFrameEnd, DisplayFrameStart, DisplayPipeline, DisplayStreamEvent, DisplayStreamProducer,
    DisplayUpdateBuffer, OrderedQueue,
};
use crate::machine::Bbc;
use crate::renderer;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

const HOST_KEY_RELEASE_DELAY_CYCLES: u64 = 16_000;
const EMULATED_FRAME_RATE: u32 = 50;
const EMULATED_CPU_HZ: u64 = 2_000_000;
const DISPLAY_SPAN_BATCH_SIZE: usize = 32;

#[derive(Default)]
struct RenderMetrics {
    raster_ms: f32,
    crt_blur_ms: f32,
    frames_produced: u64,
    frames_dropped: u64,
}

enum RenderTask {
    BeginFrame(DisplayFrameStart),
    VideoEvents(Vec<renderer::VideoEvent>),
    EndFrame(DisplayFrameEnd),
    Clear,
    Shutdown,
}

fn render_period_cycles(fps_limit: u32) -> u64 {
    if fps_limit == 0 {
        return 0;
    }
    EMULATED_CPU_HZ / fps_limit.min(EMULATED_FRAME_RATE) as u64
}

fn startup_logging_enabled() -> bool {
    std::env::var_os("PROTON_STARTUP_LOG").is_some()
}

fn should_render_this_frame(
    rendering_enabled: bool,
    throttle_enabled: bool,
    fps_limit: u32,
    current_cycles: u64,
    next_render_at: &mut Instant,
    next_render_cycle: &mut u64,
) -> bool {
    if !rendering_enabled {
        return false;
    }
    if fps_limit == 0 {
        return true;
    }

    if throttle_enabled {
        if current_cycles < *next_render_cycle {
            return false;
        }
        let period_cycles = render_period_cycles(fps_limit);
        if period_cycles == 0 {
            return true;
        }
        while *next_render_cycle <= current_cycles {
            *next_render_cycle = next_render_cycle.saturating_add(period_cycles);
        }
        return true;
    }

    let now = Instant::now();
    if now < *next_render_at {
        return false;
    }

    let frame_interval = Duration::from_secs_f64(1.0 / fps_limit as f64);
    while *next_render_at <= now {
        *next_render_at += frame_interval;
    }
    true
}

pub fn spawn_emulation_thread(
    mut bbc: Bbc,
    display_pipeline: Arc<DisplayPipeline>,
    host_keys: Arc<Mutex<HashSet<(u8, u8)>>>,
    cmd_rx: mpsc::Receiver<EmuCommand>,
    proxy: winit::event_loop::EventLoopProxy<UiEvent>,
    dump_audio_path: Option<PathBuf>,
    audio_buffer: Option<audio::AudioBuffer>,
    audio_sample_rate: u32,
    runtime_config: RuntimeConfig,
    opts: DebugOpts,
) {
    thread::spawn(move || {
        let render_jobs = Arc::new(OrderedQueue::<RenderTask>::new());
        let display_updates = Arc::new(DisplayUpdateBuffer::new(3));
        let display_has_frame = Arc::new(AtomicBool::new(false));
        let render_running = Arc::new(AtomicBool::new(true));
        let render_blur_enabled = Arc::new(AtomicBool::new(runtime_config.crt_blur));
        let render_metrics = Arc::new(Mutex::new(RenderMetrics::default()));
        spawn_display_worker(
            display_updates.clone(),
            display_pipeline.clone(),
            display_has_frame.clone(),
            render_running.clone(),
            proxy.clone(),
        );
        spawn_render_worker(
            render_jobs.clone(),
            display_updates.clone(),
            render_metrics.clone(),
            render_running.clone(),
            render_blur_enabled.clone(),
        );

        let mut startup_log = if startup_logging_enabled() {
            StartupLog::create().ok()
        } else {
            None
        };
        let mut blink_on = true;
        let mut rendering_enabled = runtime_config.rendering_enabled;
        let mut throttle_enabled = runtime_config.throttle_enabled;
        let mut fps_limit = runtime_config.fps_limit;
        let mut crt_blur = runtime_config.crt_blur;
        let mut frame_count = 0u32;
        let mut frame_sequence = 1u64;
        let mut emulated_keys: HashSet<(u8, u8)> = HashSet::new();
        let mut pending_key_releases: HashMap<(u8, u8), u64> = HashMap::new();
        let mut throttle_anchor_instant = Instant::now();
        let mut throttle_anchor_cycles = bbc.cpu.cycles;
        let mut next_render_at = Instant::now();
        let blink_period = Duration::from_millis(640);
        let mut last_blink_instant = Instant::now();
        let mut next_render_cycle = bbc.cpu.cycles;
        let target_audio_buffer_samples = 4_800usize;
        let mut audio_dump = match dump_audio_path {
            Some(path) => {
                bbc.sound.set_sample_rate(48_000);
                bbc.tape.set_sample_rate(48_000);
                match audio::AudioDump::create(&path, 48_000) {
                    Ok(dump) => Some(dump),
                    Err(err) => {
                        eprintln!("Warning: audio dump disabled: {err}");
                        None
                    }
                }
            }
            None => None,
        };
        let mut floppy_player = audio::FloppyPlayer::new();
        let mut fdc_idle_frames = 0u32;
        if let Some(log) = startup_log.as_mut() {
            let _ = proxy.send_event(UiEvent::Status(format!(
                "Startup log: {}",
                log.path().display()
            )));
            log.log_marker(bbc.cpu.cycles, bbc.cpu.pc, "emulation_thread_started");
            log.flush();
        }

        if !opts.inject.is_empty() || !opts.inject_raw.is_empty() {
            let mut boot_done = 0u64;
            while boot_done < opts.boot_cycles {
                boot_done += u64::from(bbc.step());
                if let Some(log) = startup_log.as_mut() {
                    log.observe_startup_pc(&bbc);
                    log.observe_watched_vars(&bbc);
                }
            }
            if let Some(log) = startup_log.as_mut() {
                log.log_marker(bbc.cpu.cycles, bbc.cpu.pc, "boot_inject");
                log.log_sys_via_snapshot(bbc.cpu.cycles, bbc.cpu.pc, "boot_inject", &bbc);
            }
            for cmd in &opts.inject {
                bbc.inject_command(cmd);
                if let Some(log) = startup_log.as_mut() {
                    log.log(format!(
                        "cy={} pc={:04X} inject_command {:?}",
                        bbc.cpu.cycles, bbc.cpu.pc, cmd
                    ));
                }
            }
            for raw in &opts.inject_raw {
                bbc.inject_raw_bytes(raw.as_bytes());
                if let Some(log) = startup_log.as_mut() {
                    log.log(format!(
                        "cy={} pc={:04X} inject_raw {:?}",
                        bbc.cpu.cycles, bbc.cpu.pc, raw
                    ));
                }
            }
            if let Some(log) = startup_log.as_mut() {
                log.flush();
            }
        }

        const FDC_IDLE_CUTOFF: u32 = 8;
        'emulation: loop {
            let frame_start = Instant::now();

            while let Ok(cmd) = cmd_rx.try_recv() {
                match cmd {
                    EmuCommand::ReplaceMachine(config) => {
                        match build_bbc_from_startup_config(&config, &opts) {
                            Ok(mut new_bbc) => {
                                new_bbc.sound.set_sample_rate(audio_sample_rate);
                                new_bbc.tape.set_sample_rate(audio_sample_rate);
                                bbc = new_bbc;
                                blink_on = true;
                                last_blink_instant = Instant::now();
                                rendering_enabled = config.runtime.rendering_enabled;
                                throttle_enabled = config.runtime.throttle_enabled;
                                fps_limit = config.runtime.fps_limit;
                                crt_blur = config.runtime.crt_blur;
                                frame_count = 0;
                                frame_sequence = 1;
                                emulated_keys.clear();
                                pending_key_releases.clear();
                                throttle_anchor_instant = Instant::now();
                                throttle_anchor_cycles = bbc.cpu.cycles;
                                next_render_at = Instant::now();
                                next_render_cycle = bbc.cpu.cycles;
                                display_pipeline.clear();
                                display_has_frame.store(false, Ordering::Relaxed);
                                display_updates.clear();
                                render_jobs.push(RenderTask::Clear);
                                render_blur_enabled.store(crt_blur, Ordering::Relaxed);
                                if let Ok(mut metrics) = render_metrics.lock() {
                                    *metrics = RenderMetrics::default();
                                }
                                let _ = proxy
                                    .send_event(UiEvent::Status("Machine restarted".to_string()));
                            }
                            Err(err) => {
                                let _ = proxy.send_event(UiEvent::Status(format!(
                                    "Machine restart failed: {err}"
                                )));
                            }
                        }
                    }
                    EmuCommand::LoadDisc(disc) => bbc.insert_disc(disc),
                    EmuCommand::EjectDisc => bbc.sheila.fdc.eject_disc(),
                    EmuCommand::LoadTape(image) => bbc.load_tape(image),
                    EmuCommand::LoadRom { slot, data } => bbc.load_paged_rom(slot, data),
                    EmuCommand::PasteText(bytes) => bbc.inject_raw_bytes(&bytes),
                    EmuCommand::CaptureTrace(base) => {
                        if let Some(log) = startup_log.as_mut() {
                            log.log_marker(bbc.cpu.cycles, bbc.cpu.pc, "capture_trace");
                            log.log_sys_via_snapshot(
                                bbc.cpu.cycles,
                                bbc.cpu.pc,
                                "capture_trace",
                                &bbc,
                            );
                            log.flush();
                        }
                        let capture = capture_frame_state(&mut bbc, blink_on);
                        let series_captures = vec![capture.clone()];
                        let status = match (
                            write_trace_bundle(&base, &capture),
                            write_frame_series_bundle(&base, &series_captures),
                            write_frame_series_details(&base, &series_captures),
                        ) {
                            (Ok((png, txt)), Ok(series), Ok(series_dir)) => format!(
                                "Trace saved: {}, {}, {}, {}",
                                png.display(),
                                txt.display(),
                                series.display(),
                                series_dir.display()
                            ),
                            (Err(err), _, _) | (_, Err(err), _) | (_, _, Err(err)) => {
                                format!("Trace capture failed: {err}")
                            }
                        };
                        let _ = proxy.send_event(UiEvent::Status(status));
                    }
                    EmuCommand::ToggleRendering => {
                        rendering_enabled = !rendering_enabled;
                        if rendering_enabled {
                            next_render_at = Instant::now();
                            next_render_cycle = bbc.cpu.cycles;
                        } else {
                            render_jobs.push(RenderTask::Clear);
                            display_updates.clear();
                            display_has_frame.store(false, Ordering::Relaxed);
                        }
                        let _ = proxy.send_event(UiEvent::Status(format!(
                            "Rendering {}",
                            if rendering_enabled { "on" } else { "off" }
                        )));
                    }
                    EmuCommand::ToggleThrottle => {
                        throttle_enabled = !throttle_enabled;
                        if throttle_enabled {
                            throttle_anchor_instant = Instant::now();
                            throttle_anchor_cycles = bbc.cpu.cycles;
                            next_render_cycle = bbc.cpu.cycles;
                        }
                        let _ = proxy.send_event(UiEvent::Status(format!(
                            "Real-time throttle {}",
                            if throttle_enabled { "on" } else { "off" }
                        )));
                    }
                    EmuCommand::ToggleCrtBlur => {
                        crt_blur = !crt_blur;
                        render_blur_enabled.store(crt_blur, Ordering::Relaxed);
                        let _ = proxy.send_event(UiEvent::Status(format!(
                            "CRT blur {}",
                            if crt_blur { "on" } else { "off" }
                        )));
                    }
                    EmuCommand::HardBreak => {
                        if let Some(log) = startup_log.as_mut() {
                            log.log_marker(bbc.cpu.cycles, bbc.cpu.pc, "hard_break");
                            log.log_sys_via_snapshot(
                                bbc.cpu.cycles,
                                bbc.cpu.pc,
                                "before_hard_break",
                                &bbc,
                            );
                            log.flush();
                        }
                        bbc.reset();
                        render_jobs.push(RenderTask::Clear);
                        display_updates.clear();
                        display_pipeline.clear();
                        display_has_frame.store(false, Ordering::Relaxed);
                        if let Some(log) = startup_log.as_mut() {
                            log.log_sys_via_snapshot(
                                bbc.cpu.cycles,
                                bbc.cpu.pc,
                                "after_hard_break",
                                &bbc,
                            );
                            log.flush();
                        }
                    }
                    EmuCommand::Shutdown => break 'emulation,
                }
            }

            sync_host_keys(
                &host_keys,
                &mut emulated_keys,
                &mut pending_key_releases,
                &mut bbc,
                startup_log.as_mut(),
            );
            if let Some(log) = startup_log.as_mut() {
                log.observe_startup_pc(&bbc);
                log.observe_watched_vars(&bbc);
            }

            let should_render = should_render_this_frame(
                rendering_enabled,
                throttle_enabled,
                fps_limit,
                bbc.cpu.cycles,
                &mut next_render_at,
                &mut next_render_cycle,
            );
            let capture = if should_render {
                Some(stream_display_frame_with_input(
                    &mut bbc,
                    blink_on,
                    frame_sequence,
                    |bbc| {
                        sync_host_keys(
                            &host_keys,
                            &mut emulated_keys,
                            &mut pending_key_releases,
                            bbc,
                            startup_log.as_mut(),
                        );
                        if let Some(log) = startup_log.as_mut() {
                            log.observe_startup_pc(bbc);
                            log.observe_watched_vars(bbc);
                        }
                    },
                    |frame_start| render_jobs.push(RenderTask::BeginFrame(frame_start)),
                    |events| render_jobs.push(RenderTask::VideoEvents(events)),
                    |frame_end| render_jobs.push(RenderTask::EndFrame(frame_end)),
                ))
            } else {
                let emu_start = Instant::now();
                let ran_cycles = bbc.run_until_vsync_with(|bbc| {
                    sync_host_keys(
                        &host_keys,
                        &mut emulated_keys,
                        &mut pending_key_releases,
                        bbc,
                        startup_log.as_mut(),
                    );
                    if let Some(log) = startup_log.as_mut() {
                        log.observe_startup_pc(bbc);
                        log.observe_watched_vars(bbc);
                    }
                });
                let emulation_ms = emu_start.elapsed().as_secs_f32() * 1000.0;
                Some(CapturedDisplayState {
                    cycles: ran_cycles,
                    cpu_cycles: bbc.cpu.cycles,
                    pc: bbc.cpu.pc,
                    sysvia_ifr: bbc.sheila.sys_via.via.ifr,
                    sysvia_ier: bbc.sheila.sys_via.via.ier,
                    sysvia_t1: bbc.sheila.sys_via.via.t1_counter,
                    sysvia_t2: bbc.sheila.sys_via.via.t2_counter,
                    sysvia_irq: bbc.sheila.sys_via.via.irq,
                    uservia_ifr: bbc.sheila.user_via.via.ifr,
                    uservia_ier: bbc.sheila.user_via.via.ier,
                    uservia_t1: bbc.sheila.user_via.via.t1_counter,
                    uservia_t2: bbc.sheila.user_via.via.t2_counter,
                    uservia_irq: bbc.sheila.user_via.via.irq,
                    timings: crate::app::capture::FrameTimings {
                        vsync_align_ms: 0.0,
                        frame_emulation_ms: emulation_ms,
                        snapshot_ms: 0.0,
                    },
                })
            };
            let generated_samples = bbc.take_audio_samples();
            if let Some(buffer) = audio_buffer.as_ref() {
                buffer.push_samples(&generated_samples);
            }
            if let Some(dump) = audio_dump.as_mut() {
                if let Err(err) = dump.append_samples(&generated_samples) {
                    eprintln!("Warning: audio dump disabled: {err}");
                    audio_dump = None;
                }
            }

            const FDC_BUSY: u8 = 0x01;
            if bbc.sheila.fdc.status & FDC_BUSY != 0 {
                fdc_idle_frames = 0;
                if let Some(ref mut player) = floppy_player {
                    if !player.is_playing() {
                        player.start(frame_count % 2 == 0);
                    }
                }
            } else {
                fdc_idle_frames += 1;
                if fdc_idle_frames >= FDC_IDLE_CUTOFF {
                    if let Some(ref mut player) = floppy_player {
                        player.stop();
                    }
                }
            }

            frame_count += 1;
            let now = Instant::now();
            if now.saturating_duration_since(last_blink_instant) >= blink_period {
                blink_on = !blink_on;
                last_blink_instant += blink_period;
                if now.saturating_duration_since(last_blink_instant) >= blink_period {
                    last_blink_instant = now;
                }
            }

            let capture = capture.expect("capture state should exist");
            if should_render {
                if let Ok(mut metrics) = render_metrics.lock() {
                    metrics.frames_produced += 1;
                }
                frame_sequence += 1;
            }

            let audio_buffer_ready = audio_buffer
                .as_ref()
                .map(|buffer| buffer.len() >= target_audio_buffer_samples)
                .unwrap_or(true);
            if throttle_enabled && audio_buffer_ready {
                let emulated_duration = Duration::from_secs_f64(
                    bbc.cpu.cycles.saturating_sub(throttle_anchor_cycles) as f64 / 2_000_000.0,
                );
                if let Some(target_time) = throttle_anchor_instant.checked_add(emulated_duration) {
                    let now = Instant::now();
                    if let Some(remaining) = target_time.checked_duration_since(now) {
                        thread::sleep(remaining);
                    } else if now.duration_since(target_time) > Duration::from_millis(250) {
                        throttle_anchor_instant = now;
                        throttle_anchor_cycles = bbc.cpu.cycles;
                    }
                }
            }
            let total_elapsed = frame_start.elapsed();
            let emulated_seconds = capture.cycles as f32 / 2_000_000.0;
            let wall_seconds = total_elapsed.as_secs_f32().max(0.000_001);
            let speed_percent = (emulated_seconds / wall_seconds) * 100.0;
            if let Some(log) = startup_log.as_mut() {
                log.flush();
            }
            let (raster_ms, crt_blur_ms, frames_produced, frames_dropped) = render_metrics
                .lock()
                .map(|metrics| {
                    (
                        metrics.raster_ms,
                        metrics.crt_blur_ms,
                        metrics.frames_produced,
                        metrics.frames_dropped,
                    )
                })
                .unwrap_or((0.0, 0.0, 0, 0));
            let _ = proxy.send_event(UiEvent::DebugUpdate(DebugStats {
                speed_percent,
                effective_mhz: capture.cycles as f32 / wall_seconds / 1_000_000.0,
                fps: 0.0,
                frame_ms: 0.0,
                vsync_align_ms: capture.timings.vsync_align_ms,
                frame_emulation_ms: capture.timings.frame_emulation_ms,
                snapshot_ms: capture.timings.snapshot_ms,
                raster_ms,
                crt_blur_ms,
                ui_present_ms: 0.0,
                frames_produced,
                frames_presented: 0,
                frames_dropped,
                ui_idle_redraws: 0,
                pc: capture.pc,
            }));
        }

        render_running.store(false, Ordering::Relaxed);
        let _ = display_updates.publish(DisplayStreamEvent::Shutdown);
        render_jobs.push(RenderTask::Shutdown);
        if let Some(mut dump) = audio_dump {
            let final_samples = bbc.take_audio_samples();
            if let Some(buffer) = audio_buffer.as_ref() {
                buffer.push_samples(&final_samples);
            }
            let _ = dump.append_samples(&final_samples);
            let _ = dump.finalize();
        }
        if let Some(log) = startup_log.as_mut() {
            log.log_marker(bbc.cpu.cycles, bbc.cpu.pc, "emulation_thread_stopped");
            log.log_sys_via_snapshot(bbc.cpu.cycles, bbc.cpu.pc, "emulation_thread_stopped", &bbc);
            log.flush();
        }
    });
}

fn spawn_render_worker(
    render_jobs: Arc<OrderedQueue<RenderTask>>,
    display_updates: Arc<DisplayUpdateBuffer>,
    render_metrics: Arc<Mutex<RenderMetrics>>,
    running: Arc<AtomicBool>,
    render_blur_enabled: Arc<AtomicBool>,
) {
    thread::spawn(move || {
        let mut producer = DisplayStreamProducer::new(DISPLAY_SPAN_BATCH_SIZE);
        while running.load(Ordering::Relaxed) {
            let rendered = match render_jobs.wait_pop() {
                RenderTask::BeginFrame(frame_start) => {
                    let blur_enabled = render_blur_enabled.load(Ordering::Relaxed);
                    producer.begin_frame(frame_start, blur_enabled);
                    continue;
                }
                RenderTask::VideoEvents(events) => producer.push_video_events(events),
                RenderTask::EndFrame(frame_end) => {
                    let blur_enabled = render_blur_enabled.load(Ordering::Relaxed);
                    producer.end_frame(frame_end, blur_enabled)
                }
                RenderTask::Clear => {
                    producer.clear();
                    continue;
                }
                RenderTask::Shutdown => break,
            };
            let mut replaced = false;
            for batch in rendered.batches {
                replaced |= display_updates.publish_batch(batch);
            }
            if let Ok(mut metrics) = render_metrics.lock() {
                if rendered.raster_ms > 0.0 || rendered.crt_blur_ms > 0.0 {
                    metrics.raster_ms = rendered.raster_ms;
                    metrics.crt_blur_ms = rendered.crt_blur_ms;
                }
                if replaced {
                    metrics.frames_dropped += 1;
                }
            }
        }
    });
}

fn spawn_display_worker(
    display_updates: Arc<DisplayUpdateBuffer>,
    display_pipeline: Arc<DisplayPipeline>,
    display_has_frame: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    proxy: winit::event_loop::EventLoopProxy<UiEvent>,
) {
    thread::spawn(move || {
        while running.load(Ordering::Relaxed) {
            let batch = display_updates.wait_for_batch();
            for event in batch.into_events() {
                let sequence = event.sequence();
                match event {
                    DisplayStreamEvent::InterpretationChanged(_) => {
                        display_pipeline.clear();
                        display_has_frame.store(false, Ordering::Relaxed);
                    }
                    DisplayStreamEvent::Clear => {
                        display_pipeline.clear();
                        display_has_frame.store(false, Ordering::Relaxed);
                    }
                    DisplayStreamEvent::Shutdown => return,
                    DisplayStreamEvent::Frame(frame) => {
                        display_pipeline.publish_frame(frame);
                        let has_frame = display_pipeline.snapshot().is_some();
                        display_has_frame.store(has_frame, Ordering::Relaxed);
                        if let Some(sequence) = sequence.filter(|_| has_frame) {
                            let _ = proxy.send_event(UiEvent::FrameReady(sequence));
                        }
                    }
                    DisplayStreamEvent::ScanlineBatch {
                        sequence,
                        raster_ms,
                        crt_blur_ms,
                        interpretation,
                        batch,
                    } => {
                        display_pipeline.publish_scanline_spans(
                            sequence,
                            interpretation,
                            batch.into_spans(),
                            raster_ms,
                            crt_blur_ms,
                        );
                        let has_frame = display_pipeline.snapshot().is_some();
                        display_has_frame.store(has_frame, Ordering::Relaxed);
                        if has_frame {
                            let _ = proxy.send_event(UiEvent::FrameReady(sequence));
                        }
                    }
                }
            }
        }
    });
}

fn sync_host_keys(
    host_keys: &Arc<Mutex<HashSet<(u8, u8)>>>,
    emulated_keys: &mut HashSet<(u8, u8)>,
    pending_key_releases: &mut HashMap<(u8, u8), u64>,
    bbc: &mut Bbc,
    mut startup_log: Option<&mut StartupLog>,
) {
    let Ok(snapshot) = host_keys.lock().map(|keys| keys.clone()) else {
        return;
    };

    for &(row, col) in snapshot.difference(emulated_keys) {
        pending_key_releases.remove(&(row, col));
        bbc.keys.set_key(row, col, true);
        bbc.sheila.sys_via.keyboard_state_changed(&bbc.keys);
        if let Some(log) = startup_log.as_deref_mut() {
            log.log_key(bbc.cpu.cycles, bbc.cpu.pc, row, col, true, bbc);
        }
    }

    let released: Vec<_> = emulated_keys.difference(&snapshot).copied().collect();
    for (row, col) in released {
        let release_cycle = pending_key_releases
            .entry((row, col))
            .or_insert_with(|| bbc.cpu.cycles.saturating_add(HOST_KEY_RELEASE_DELAY_CYCLES));
        if *release_cycle > bbc.cpu.cycles {
            continue;
        }
        pending_key_releases.remove(&(row, col));
        bbc.keys.set_key(row, col, false);
        bbc.sheila.sys_via.keyboard_state_changed(&bbc.keys);
        if let Some(log) = startup_log.as_deref_mut() {
            log.log_key(bbc.cpu.cycles, bbc.cpu.pc, row, col, false, bbc);
        }
    }

    *emulated_keys = snapshot
        .union(
            &pending_key_releases
                .keys()
                .copied()
                .collect::<HashSet<(u8, u8)>>(),
        )
        .copied()
        .collect();
}

#[cfg(test)]
mod tests {
    use super::{EMULATED_CPU_HZ, should_render_this_frame};
    use crate::display::{DisplayProducerJob, DisplayStreamProducer};
    use crate::{crtc::Crtc, renderer, video_ula::VideoUla};
    use std::time::Instant;

    #[test]
    fn throttled_25_fps_pacing_renders_every_80k_cycles() {
        let mut next_render_at = Instant::now();
        let mut next_render_cycle = 0u64;

        assert!(should_render_this_frame(
            true,
            true,
            25,
            0,
            &mut next_render_at,
            &mut next_render_cycle,
        ));
        assert!(!should_render_this_frame(
            true,
            true,
            25,
            EMULATED_CPU_HZ / 50,
            &mut next_render_at,
            &mut next_render_cycle,
        ));
        assert!(should_render_this_frame(
            true,
            true,
            25,
            EMULATED_CPU_HZ / 25,
            &mut next_render_at,
            &mut next_render_cycle,
        ));
    }

    #[test]
    fn mode_change_requires_full_frame_publish() {
        let crtc = Crtc::new();
        let start_ula = VideoUla::new();
        let mut end_ula = VideoUla::new();
        end_ula.write_control(0x4B);

        let job = DisplayProducerJob {
            sequence: 1,
            blink_on: true,
            bitmap_screen_len: 0x4000,
            start_crtc: crtc.clone(),
            start_ula,
            end_crtc: crtc,
            end_ula,
            events: vec![renderer::VideoEvent {
                cycle: 1,
                kind: renderer::VideoEventKind::UlaControl,
                addr: 0,
                val: 0x4B,
            }],
            start_ram: vec![0; 0x8000],
            end_ram: vec![0; 0x8000],
        };

        let mut producer = DisplayStreamProducer::new(32);
        let first = producer.produce(&job, false);
        assert!(
            first
                .batches
                .iter()
                .flat_map(|batch| batch.events().iter())
                .any(|event| matches!(event, crate::display::DisplayStreamEvent::Frame(_)))
        );
        assert!(job.end_ula.is_teletext());
    }
}
