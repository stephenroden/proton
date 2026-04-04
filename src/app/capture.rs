use crate::app::assets::debug_dir;
use crate::app::cli::DebugOpts;
use crate::display::{
    DisplayFrameEnd, DisplayFrameStart, DisplayProducerJob, render_display_pixels,
};
use crate::machine::Bbc;
use crate::{crtc, renderer, teletext, video_ula};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

const STREAM_BATCH_SCANLINES: u32 = 4;
const STREAM_BATCH_MAX_EVENTS: usize = 64;

pub(crate) fn apply_trace_window(bbc: &mut Bbc, opts: &DebugOpts, cycles_run: u64) {
    let start = opts.trace_start.unwrap_or(0);
    let end = opts.trace_end.unwrap_or(u64::MAX);
    let active = cycles_run >= start && cycles_run < end;
    if active {
        bbc.trace_write_ranges = opts.trace_writes.clone();
        bbc.trace_read_ranges = opts.trace_reads.clone();
        bbc.trace_pc_ranges = opts.trace_pc.clone();
    } else {
        bbc.trace_write_ranges.clear();
        bbc.trace_read_ranges.clear();
        bbc.trace_pc_ranges.clear();
    }
}

pub(crate) fn capture_frame_state_pixels(bbc: &mut Bbc, blink_on: bool) -> Vec<u8> {
    capture_frame_state(bbc, blink_on).pixels
}

#[derive(Clone)]
#[allow(dead_code)]
pub(crate) struct FrameCapture {
    pub(crate) cycles: u32,
    pub(crate) cpu_cycles: u64,
    pub(crate) pc: u16,
    pub(crate) ram: Vec<u8>,
    pub(crate) bitmap_screen_len: usize,
    pub(crate) start_crtc: crtc::Crtc,
    pub(crate) start_ula: video_ula::VideoUla,
    pub(crate) end_crtc: crtc::Crtc,
    pub(crate) end_ula: video_ula::VideoUla,
    pub(crate) sysvia_ifr: u8,
    pub(crate) sysvia_ier: u8,
    pub(crate) sysvia_t1: u16,
    pub(crate) sysvia_t2: u16,
    pub(crate) sysvia_irq: bool,
    pub(crate) uservia_ifr: u8,
    pub(crate) uservia_ier: u8,
    pub(crate) uservia_t1: u16,
    pub(crate) uservia_t2: u16,
    pub(crate) uservia_irq: bool,
    pub(crate) events: Vec<renderer::VideoEvent>,
    pub(crate) pixels: Vec<u8>,
    pub(crate) prep_ms: f32,
    pub(crate) emulation_ms: f32,
    pub(crate) render_ms: f32,
}

#[derive(Debug)]
struct FrameSeriesSummary {
    frame_index: usize,
    cpu_cycles: u64,
    pc: u16,
    start_ula_control: u8,
    start_screen_start: u16,
    pixel_hash: u64,
    line_hash: u64,
    edge_profile_hash: u64,
    event_count: usize,
    ram_write_count: usize,
    visible_write_count: usize,
    near_beam_write_count: usize,
    near_beam_min_delta: Option<i32>,
    near_beam_max_delta: Option<i32>,
    near_beam_first_line: Option<usize>,
    near_beam_last_line: Option<usize>,
    near_beam_left_col: Option<usize>,
    near_beam_right_col: Option<usize>,
    nonzero_lines: usize,
    first_nonzero_line: Option<usize>,
    last_nonzero_line: Option<usize>,
    first_nonblack_x: Option<usize>,
    last_nonblack_x: Option<usize>,
    first_nonblack_y: Option<usize>,
    last_nonblack_y: Option<usize>,
}

#[derive(Debug, Default, Clone, Copy)]
struct PixelBoundsSummary {
    edge_profile_hash: u64,
    first_nonblack_x: Option<usize>,
    last_nonblack_x: Option<usize>,
    first_nonblack_y: Option<usize>,
    last_nonblack_y: Option<usize>,
}

#[derive(Debug, Clone)]
struct VisibleRamWriteTrace {
    cycle: u32,
    fetch_cycle: u32,
    cycle_delta: i32,
    addr: u16,
    old_val: u8,
    new_val: u8,
    source_line: usize,
    row: usize,
    scan: usize,
    col: usize,
    char_addr: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct TeletextRowTrace {
    pub(crate) row: usize,
    pub(crate) text: String,
    pub(crate) hex_bytes: String,
}

#[derive(Debug, Clone)]
struct TeletextRamWriteTrace {
    cycle: u32,
    addr: u16,
    old_val: u8,
    new_val: u8,
    row: usize,
    col: usize,
}

#[derive(Debug, Default, Clone)]
struct VisibleRamWriteSummary {
    writes: usize,
    unique_cols: usize,
    first_cycle: u32,
    last_cycle: u32,
}

#[derive(Debug, Default, Clone)]
struct NearBeamWriteSummary {
    count: usize,
    min_delta: Option<i32>,
    max_delta: Option<i32>,
    first_line: Option<usize>,
    last_line: Option<usize>,
    left_col: Option<usize>,
    right_col: Option<usize>,
}

#[derive(Debug, Default, Clone)]
struct FrameDiffSummary {
    diff_pixels: usize,
    min_x: Option<usize>,
    max_x: Option<usize>,
    min_y: Option<usize>,
    max_y: Option<usize>,
}

#[derive(Debug, Clone)]
struct PhaseLineTrace {
    source_line: usize,
    row: usize,
    scan: usize,
    y0: usize,
    y1: usize,
    first_fetch_cycle: u32,
    first_col: usize,
    first_char_addr: usize,
    first_ram_addr: usize,
    first_byte: u8,
    first_shiftreg: u8,
    row_first_x: Option<usize>,
    row_last_x: Option<usize>,
}

#[derive(Clone, Copy)]
pub(crate) struct FrameTimings {
    pub(crate) vsync_align_ms: f32,
    pub(crate) frame_emulation_ms: f32,
    pub(crate) snapshot_ms: f32,
}

#[derive(Clone)]
#[allow(dead_code)]
pub(crate) struct CapturedDisplayState {
    pub(crate) cycles: u32,
    pub(crate) cpu_cycles: u64,
    pub(crate) pc: u16,
    pub(crate) sysvia_ifr: u8,
    pub(crate) sysvia_ier: u8,
    pub(crate) sysvia_t1: u16,
    pub(crate) sysvia_t2: u16,
    pub(crate) sysvia_irq: bool,
    pub(crate) uservia_ifr: u8,
    pub(crate) uservia_ier: u8,
    pub(crate) uservia_t1: u16,
    pub(crate) uservia_t2: u16,
    pub(crate) uservia_irq: bool,
    pub(crate) timings: FrameTimings,
}

struct DisplayEventBatcher<'a, F>
where
    F: FnMut(Vec<renderer::VideoEvent>),
{
    cycles_per_scanline: u32,
    next_flush_cycle: u32,
    pending: Vec<renderer::VideoEvent>,
    emit: &'a mut F,
}

impl<'a, F> DisplayEventBatcher<'a, F>
where
    F: FnMut(Vec<renderer::VideoEvent>),
{
    fn new(cycles_per_scanline: u32, emit: &'a mut F) -> Self {
        let cycles_per_scanline = cycles_per_scanline.max(1);
        Self {
            cycles_per_scanline,
            next_flush_cycle: cycles_per_scanline.saturating_mul(STREAM_BATCH_SCANLINES.max(1)),
            pending: Vec::new(),
            emit,
        }
    }

    fn push(&mut self, event: renderer::VideoEvent) {
        let cycle = event.cycle;
        self.pending.push(event);
        if self.pending.len() >= STREAM_BATCH_MAX_EVENTS || cycle >= self.next_flush_cycle {
            self.flush_through(cycle);
        }
    }

    fn finish(self) {
        if !self.pending.is_empty() {
            (self.emit)(self.pending);
        }
    }

    fn flush_through(&mut self, cycle: u32) {
        if self.pending.is_empty() {
            return;
        }
        while cycle >= self.next_flush_cycle {
            self.next_flush_cycle = self.next_flush_cycle.saturating_add(
                self.cycles_per_scanline
                    .saturating_mul(STREAM_BATCH_SCANLINES),
            );
        }
        (self.emit)(std::mem::take(&mut self.pending));
    }
}

pub(crate) fn capture_frame_state(bbc: &mut Bbc, blink_on: bool) -> FrameCapture {
    capture_frame_state_with(bbc, blink_on, true)
}

pub(crate) fn stream_display_frame_with_input<F, G, H, I>(
    bbc: &mut Bbc,
    blink_on: bool,
    sequence: u64,
    mut before_step: F,
    mut on_frame_start: G,
    mut on_video_events: H,
    mut on_frame_end: I,
) -> CapturedDisplayState
where
    F: FnMut(&mut Bbc),
    G: FnMut(DisplayFrameStart),
    H: FnMut(Vec<renderer::VideoEvent>),
    I: FnMut(DisplayFrameEnd),
{
    let capture_start = Instant::now();
    let mut bootstrap_cycles = 0u32;
    while bbc
        .sheila
        .crtc
        .cpu_cycles_per_frame_with_clock(bbc.sheila.video_ula.crtc_2mhz())
        < 10_000
        && bootstrap_cycles < 200_000
    {
        before_step(bbc);
        bootstrap_cycles += bbc.step() as u32;
    }

    let align_cycles = bbc.align_to_vsync_with(|bbc| before_step(bbc));
    let after_align = Instant::now();
    let frame_crtc = bbc.sheila.crtc.clone();
    let frame_ula = bbc.sheila.video_ula.clone();
    let frame_is_teletext = frame_ula.is_teletext();
    let frame_ram = if frame_is_teletext {
        Vec::new()
    } else {
        bbc.ram.as_slice().to_vec()
    };
    let bitmap_screen_len = renderer::bitmap_screen_len(bbc.sheila.sys_via.ic32);
    let frame_cycles = if frame_is_teletext {
        0
    } else {
        frame_crtc.cpu_cycles_per_frame_with_clock(frame_ula.crtc_2mhz())
    };
    let cycles_per_scanline = frame_crtc.cpu_cycles_per_scanline_with_clock(frame_ula.crtc_2mhz());
    bbc.frame_cycle_base = bbc.cpu.cycles;
    on_frame_start(DisplayFrameStart {
        sequence,
        blink_on,
        bitmap_screen_len,
        crtc: frame_crtc.clone(),
        ula: frame_ula.clone(),
        ram: frame_ram.clone(),
    });
    let mut batcher = (!frame_is_teletext)
        .then(|| DisplayEventBatcher::new(cycles_per_scanline, &mut on_video_events));
    let frame_run_cycles = bbc.run_until_vsync_stream_with(
        |bbc| before_step(bbc),
        |event| {
            if event.cycle < frame_cycles {
                if let Some(batcher) = batcher.as_mut() {
                    batcher.push(event);
                }
            }
        },
    );
    let after_emulation = Instant::now();
    let ran_cycles = bootstrap_cycles + align_cycles + frame_run_cycles;
    if let Some(batcher) = batcher {
        batcher.finish();
    }
    on_frame_end(DisplayFrameEnd {
        crtc: bbc.sheila.crtc.clone(),
        ula: bbc.sheila.video_ula.clone(),
        ram: bbc.ram.as_slice().to_vec(),
    });
    let after_snapshot = Instant::now();

    CapturedDisplayState {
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
        timings: FrameTimings {
            vsync_align_ms: (after_align - capture_start).as_secs_f32() * 1000.0,
            frame_emulation_ms: (after_emulation - after_align).as_secs_f32() * 1000.0,
            snapshot_ms: (after_snapshot - after_emulation).as_secs_f32() * 1000.0,
        },
    }
}

#[allow(dead_code)]
pub(crate) fn capture_frame_state_with_input<F>(
    bbc: &mut Bbc,
    blink_on: bool,
    mut before_step: F,
) -> FrameCapture
where
    F: FnMut(&mut Bbc),
{
    let mut start = None;
    let mut end = None;
    let mut events = Vec::new();
    let capture = stream_display_frame_with_input(
        bbc,
        blink_on,
        0,
        |bbc| before_step(bbc),
        |frame_start| start = Some(frame_start),
        |batch| events.extend(batch),
        |frame_end| end = Some(frame_end),
    );
    let display = DisplayProducerJob::from_frame_parts(
        &start.expect("capture frame should stream a start state"),
        events,
        end.expect("capture frame should stream an end state"),
    );
    let render_start = Instant::now();
    let pixels = render_display_pixels(&display);
    let after_render = Instant::now();

    FrameCapture {
        cycles: capture.cycles,
        cpu_cycles: capture.cpu_cycles,
        pc: capture.pc,
        ram: display.start_ram.clone(),
        bitmap_screen_len: display.bitmap_screen_len,
        start_crtc: display.start_crtc.clone(),
        start_ula: display.start_ula.clone(),
        end_crtc: display.end_crtc.clone(),
        end_ula: display.end_ula.clone(),
        sysvia_ifr: capture.sysvia_ifr,
        sysvia_ier: capture.sysvia_ier,
        sysvia_t1: capture.sysvia_t1,
        sysvia_t2: capture.sysvia_t2,
        sysvia_irq: capture.sysvia_irq,
        uservia_ifr: capture.uservia_ifr,
        uservia_ier: capture.uservia_ier,
        uservia_t1: capture.uservia_t1,
        uservia_t2: capture.uservia_t2,
        uservia_irq: capture.uservia_irq,
        events: display.events.clone(),
        pixels,
        prep_ms: capture.timings.vsync_align_ms + capture.timings.snapshot_ms,
        emulation_ms: capture.timings.frame_emulation_ms,
        render_ms: (after_render - render_start).as_secs_f32() * 1000.0,
    }
}

#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn capture_frame_state_precise(bbc: &mut Bbc, blink_on: bool) -> FrameCapture {
    capture_frame_state_with(bbc, blink_on, true)
}

fn capture_frame_state_with(bbc: &mut Bbc, blink_on: bool, precise_vsync: bool) -> FrameCapture {
    let capture_start = Instant::now();
    let mut bootstrap_cycles = 0u32;
    while bbc
        .sheila
        .crtc
        .cpu_cycles_per_frame_with_clock(bbc.sheila.video_ula.crtc_2mhz())
        < 10_000
        && bootstrap_cycles < 200_000
    {
        bootstrap_cycles += bbc.step() as u32;
    }

    let align_cycles = if precise_vsync {
        bbc.run_until_vsync()
    } else {
        bbc.align_to_vsync()
    };
    let after_align = Instant::now();
    let frame_crtc = bbc.sheila.crtc.clone();
    let frame_ula = bbc.sheila.video_ula.clone();
    let frame_ram = bbc.ram.as_slice().to_vec();
    let bitmap_screen_len = renderer::bitmap_screen_len(bbc.sheila.sys_via.ic32);
    let frame_cycles = frame_crtc.cpu_cycles_per_frame_with_clock(frame_ula.crtc_2mhz());
    bbc.frame_cycle_base = bbc.cpu.cycles;
    let mut frame_events = Vec::new();
    let frame_run_cycles = bbc.run_until_vsync_stream_with(
        |_| {},
        |event| {
            if event.cycle < frame_cycles {
                frame_events.push(event);
            }
        },
    );
    let after_emulation = Instant::now();
    let ran_cycles = bootstrap_cycles + align_cycles + frame_run_cycles;

    let render_start = Instant::now();
    let job = DisplayProducerJob {
        sequence: 0,
        blink_on,
        bitmap_screen_len,
        start_crtc: frame_crtc.clone(),
        start_ula: frame_ula.clone(),
        end_crtc: bbc.sheila.crtc.clone(),
        end_ula: bbc.sheila.video_ula.clone(),
        events: frame_events.clone(),
        start_ram: frame_ram.clone(),
        end_ram: bbc.ram.as_slice().to_vec(),
    };
    let pixels = render_display_pixels(&job);
    let after_render = Instant::now();
    FrameCapture {
        cycles: ran_cycles,
        cpu_cycles: bbc.cpu.cycles,
        pc: bbc.cpu.pc,
        ram: frame_ram,
        bitmap_screen_len,
        start_crtc: frame_crtc,
        start_ula: frame_ula,
        end_crtc: bbc.sheila.crtc.clone(),
        end_ula: bbc.sheila.video_ula.clone(),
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
        events: frame_events,
        pixels,
        prep_ms: after_align
            .saturating_duration_since(capture_start)
            .as_secs_f32()
            * 1000.0,
        emulation_ms: after_emulation
            .saturating_duration_since(after_align)
            .as_secs_f32()
            * 1000.0,
        render_ms: after_render
            .saturating_duration_since(render_start)
            .as_secs_f32()
            * 1000.0,
    }
}

pub(crate) fn frame_dump_path(prefix: &Path, frame_index: u32) -> PathBuf {
    let parent = prefix.parent().map(PathBuf::from).unwrap_or_default();
    let stem = prefix
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("frame");
    parent.join(format!("{stem}-{frame_index:04}.png"))
}

#[cfg(test)]
mod tests {
    use super::{DisplayEventBatcher, STREAM_BATCH_MAX_EVENTS, STREAM_BATCH_SCANLINES};
    use crate::renderer::{VideoEvent, VideoEventKind};

    #[test]
    fn display_event_batcher_flushes_on_scanline_milestones() {
        let mut emitted = Vec::new();
        let mut emit = |batch: Vec<VideoEvent>| emitted.push(batch);
        let mut batcher = DisplayEventBatcher::new(10, &mut emit);

        batcher.push(VideoEvent {
            cycle: 5,
            kind: VideoEventKind::RamWrite,
            addr: 0x3000,
            val: 0x12,
        });
        batcher.push(VideoEvent {
            cycle: STREAM_BATCH_SCANLINES * 10,
            kind: VideoEventKind::RamWrite,
            addr: 0x3001,
            val: 0x34,
        });
        batcher.finish();

        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].len(), 2);
    }

    #[test]
    fn display_event_batcher_flushes_when_event_count_cap_is_hit() {
        let mut emitted = Vec::new();
        let mut emit = |batch: Vec<VideoEvent>| emitted.push(batch);
        let mut batcher = DisplayEventBatcher::new(u32::MAX / 4, &mut emit);

        for index in 0..=STREAM_BATCH_MAX_EVENTS {
            batcher.push(VideoEvent {
                cycle: index as u32,
                kind: VideoEventKind::RamWrite,
                addr: 0x3000,
                val: index as u8,
            });
        }
        batcher.finish();

        assert_eq!(emitted.len(), 2);
        assert_eq!(emitted[0].len(), STREAM_BATCH_MAX_EVENTS);
        assert_eq!(emitted[1].len(), 1);
    }
}

fn summarize_capture(frame_index: usize, capture: &FrameCapture) -> FrameSeriesSummary {
    let pixel_hash = capture.pixels.chunks_exact(4).fold(0u64, |acc, px| {
        acc.rotate_left(7) ^ (px[0] as u64) ^ ((px[1] as u64) << 8) ^ ((px[2] as u64) << 16)
    });
    let line_summaries = renderer::summarize_bitmap_lines(
        &capture.start_crtc,
        &capture.start_ula,
        &capture.ram,
        capture.bitmap_screen_len,
    );
    let nonzero_lines: Vec<_> = line_summaries
        .iter()
        .filter(|line| line.nonzero_fetches > 0)
        .collect();
    let line_hash = line_summaries.iter().fold(0u64, |acc, line| {
        acc.rotate_left(9)
            ^ line.byte_hash as u64
            ^ ((line.decoded_hash as u64) << 32)
            ^ (line.source_line as u64)
    });
    let pixel_bounds = summarize_pixel_bounds(&capture.pixels);
    let visible_writes = trace_visible_ram_writes(capture);
    let near_beam = summarize_near_beam_writes(&visible_writes, 512);

    FrameSeriesSummary {
        frame_index,
        cpu_cycles: capture.cpu_cycles,
        pc: capture.pc,
        start_ula_control: capture.start_ula.control,
        start_screen_start: capture.start_crtc.screen_start(),
        pixel_hash,
        line_hash,
        edge_profile_hash: pixel_bounds.edge_profile_hash,
        event_count: capture.events.len(),
        ram_write_count: capture
            .events
            .iter()
            .filter(|event| matches!(event.kind, renderer::VideoEventKind::RamWrite))
            .count(),
        visible_write_count: visible_writes.len(),
        near_beam_write_count: near_beam.count,
        near_beam_min_delta: near_beam.min_delta,
        near_beam_max_delta: near_beam.max_delta,
        near_beam_first_line: near_beam.first_line,
        near_beam_last_line: near_beam.last_line,
        near_beam_left_col: near_beam.left_col,
        near_beam_right_col: near_beam.right_col,
        nonzero_lines: nonzero_lines.len(),
        first_nonzero_line: nonzero_lines.first().map(|line| line.source_line),
        last_nonzero_line: nonzero_lines.last().map(|line| line.source_line),
        first_nonblack_x: pixel_bounds.first_nonblack_x,
        last_nonblack_x: pixel_bounds.last_nonblack_x,
        first_nonblack_y: pixel_bounds.first_nonblack_y,
        last_nonblack_y: pixel_bounds.last_nonblack_y,
    }
}

fn summarize_pixel_bounds(pixels: &[u8]) -> PixelBoundsSummary {
    let mut summary = PixelBoundsSummary::default();
    for y in 0..renderer::SCREEN_HEIGHT {
        let mut row_first = None;
        let mut row_last = None;
        for x in 0..renderer::SCREEN_WIDTH {
            let idx = (y * renderer::SCREEN_WIDTH + x) * 4;
            if idx + 2 >= pixels.len() {
                break;
            }
            if pixels[idx] != 0 || pixels[idx + 1] != 0 || pixels[idx + 2] != 0 {
                row_first.get_or_insert(x);
                row_last = Some(x);
            }
        }
        if let Some(first_x) = row_first {
            let last_x = row_last.unwrap_or(first_x);
            summary.first_nonblack_x = Some(
                summary
                    .first_nonblack_x
                    .map_or(first_x, |current| current.min(first_x)),
            );
            summary.last_nonblack_x = Some(
                summary
                    .last_nonblack_x
                    .map_or(last_x, |current| current.max(last_x)),
            );
            summary.first_nonblack_y.get_or_insert(y);
            summary.last_nonblack_y = Some(y);
            summary.edge_profile_hash = summary.edge_profile_hash.rotate_left(5)
                ^ (first_x as u64)
                ^ ((last_x as u64) << 16)
                ^ ((y as u64) << 32);
        } else {
            summary.edge_profile_hash = summary.edge_profile_hash.rotate_left(3) ^ (y as u64);
        }
    }
    summary
}

fn summarize_row_pixel_bounds(
    pixels: &[u8],
    y0: usize,
    y1: usize,
) -> (Option<usize>, Option<usize>) {
    let mut first_x = None;
    let mut last_x = None;
    for y in y0.min(renderer::SCREEN_HEIGHT)..y1.min(renderer::SCREEN_HEIGHT) {
        for x in 0..renderer::SCREEN_WIDTH {
            let idx = (y * renderer::SCREEN_WIDTH + x) * 4;
            if idx + 2 >= pixels.len() {
                break;
            }
            if pixels[idx] != 0 || pixels[idx + 1] != 0 || pixels[idx + 2] != 0 {
                first_x = Some(first_x.map_or(x, |current: usize| current.min(x)));
                last_x = Some(last_x.map_or(x, |current: usize| current.max(x)));
            }
        }
    }
    (first_x, last_x)
}

fn select_phase_sample_lines(line_summaries: &[renderer::BitmapLineTraceSummary]) -> Vec<usize> {
    let mut selected = BTreeSet::new();
    let nonzero_lines: Vec<_> = line_summaries
        .iter()
        .filter(|line| line.nonzero_fetches > 0)
        .map(|line| line.source_line)
        .collect();
    for &line in &[24usize, 25, 26, 27, 28, 29, 30, 31, 128, 136, 144, 242] {
        if line_summaries
            .iter()
            .any(|summary| summary.source_line == line)
        {
            selected.insert(line);
        }
    }
    if let Some(&line) = nonzero_lines.first() {
        selected.insert(line);
    }
    if let Some(&line) = nonzero_lines.get(nonzero_lines.len().saturating_sub(1) / 2) {
        selected.insert(line);
    }
    if let Some(&line) = nonzero_lines.last() {
        selected.insert(line);
    }
    selected.into_iter().collect()
}

fn trace_phase_lines(
    pixels: &[u8],
    fetches: &[renderer::BitmapFetchTrace],
    target_lines: &[usize],
) -> Vec<PhaseLineTrace> {
    let mut out = Vec::new();
    for &source_line in target_lines {
        let Some(first_fetch) = fetches
            .iter()
            .find(|fetch| fetch.source_line == source_line)
        else {
            continue;
        };
        let (row_first_x, row_last_x) =
            summarize_row_pixel_bounds(pixels, first_fetch.y0, first_fetch.y1);
        out.push(PhaseLineTrace {
            source_line,
            row: first_fetch.row,
            scan: first_fetch.scan,
            y0: first_fetch.y0,
            y1: first_fetch.y1,
            first_fetch_cycle: first_fetch.fetch_cycle,
            first_col: first_fetch.col,
            first_char_addr: first_fetch.char_addr,
            first_ram_addr: first_fetch.ram_addr,
            first_byte: first_fetch.byte,
            first_shiftreg: first_fetch.shiftregs[0],
            row_first_x,
            row_last_x,
        });
    }
    out
}

fn trace_visible_ram_writes(capture: &FrameCapture) -> Vec<VisibleRamWriteTrace> {
    if capture.start_ula.is_teletext() {
        return Vec::new();
    }
    let h_chars = capture.start_crtc.h_displayed() as usize;
    let scanlines = capture.start_crtc.scanlines_per_row().max(1) as usize;
    let v_chars = capture.start_crtc.v_displayed() as usize;
    let active_lines = v_chars.saturating_mul(scanlines);
    if h_chars == 0 || active_lines == 0 {
        return Vec::new();
    }
    let fetches = renderer::trace_bitmap_fetches(
        &capture.start_crtc,
        &capture.start_ula,
        &capture.ram,
        capture.bitmap_screen_len,
        active_lines.saturating_mul(h_chars),
    );
    let mut visible_by_addr: BTreeMap<u16, Vec<renderer::BitmapFetchTrace>> = BTreeMap::new();
    for fetch in fetches {
        visible_by_addr
            .entry(fetch.ram_addr as u16)
            .or_default()
            .push(fetch);
    }
    let mut ram_state = capture.ram.clone();
    let mut out = Vec::new();
    for event in capture
        .events
        .iter()
        .filter(|event| matches!(event.kind, renderer::VideoEventKind::RamWrite))
    {
        if let Some(fetches) = visible_by_addr.get(&event.addr) {
            let old_val = ram_state[event.addr as usize];
            for fetch in fetches {
                out.push(VisibleRamWriteTrace {
                    cycle: event.cycle,
                    fetch_cycle: fetch.fetch_cycle,
                    cycle_delta: event.cycle as i32 - fetch.fetch_cycle as i32,
                    addr: event.addr,
                    old_val,
                    new_val: event.val,
                    source_line: fetch.source_line,
                    row: fetch.row,
                    scan: fetch.scan,
                    col: fetch.col,
                    char_addr: fetch.char_addr,
                });
            }
        }
        ram_state[event.addr as usize] = event.val;
    }
    out
}

pub(crate) fn teletext_display_char(byte: u8) -> char {
    let byte = byte & 0x7F;
    if (0x20..=0x7E).contains(&byte) {
        byte as char
    } else {
        '.'
    }
}

pub(crate) fn trace_teletext_rows(capture: &FrameCapture) -> Vec<TeletextRowTrace> {
    if !capture.start_ula.is_teletext() {
        return Vec::new();
    }
    let screen_offset = capture.start_crtc.screen_start() as usize & 0x3FF;
    let mut rows = Vec::with_capacity(teletext::ROWS);
    for row in 0..teletext::ROWS {
        let mut text = String::with_capacity(teletext::COLS);
        let mut bytes = Vec::with_capacity(teletext::COLS);
        for col in 0..teletext::COLS {
            let addr = 0x7C00 + ((screen_offset + row * teletext::COLS + col) & 0x3FF);
            let byte = capture.ram.get(addr).copied().unwrap_or(0x20) & 0x7F;
            text.push(teletext_display_char(byte));
            bytes.push(format!("{byte:02X}"));
        }
        rows.push(TeletextRowTrace {
            row,
            text,
            hex_bytes: bytes.join(" "),
        });
    }
    rows
}

fn trace_teletext_ram_writes(capture: &FrameCapture) -> Vec<TeletextRamWriteTrace> {
    if !capture.start_ula.is_teletext() {
        return Vec::new();
    }
    let screen_offset = capture.start_crtc.screen_start() as usize & 0x3FF;
    let mut ram_state = capture.ram.clone();
    let mut out = Vec::new();
    for event in capture
        .events
        .iter()
        .filter(|event| matches!(event.kind, renderer::VideoEventKind::RamWrite))
    {
        if !(0x7C00..=0x7FFF).contains(&event.addr) {
            continue;
        }
        let offset = event.addr as usize - 0x7C00;
        let rel = offset.wrapping_sub(screen_offset) & 0x3FF;
        let row = rel / teletext::COLS;
        let col = rel % teletext::COLS;
        if row < teletext::ROWS {
            out.push(TeletextRamWriteTrace {
                cycle: event.cycle,
                addr: event.addr,
                old_val: ram_state[event.addr as usize] & 0x7F,
                new_val: event.val & 0x7F,
                row,
                col,
            });
        }
        ram_state[event.addr as usize] = event.val;
    }
    out
}

fn event_source_line(fetches: &[renderer::BitmapFetchTrace], cycle: u32) -> Option<usize> {
    if fetches.is_empty() {
        return None;
    }
    match fetches.binary_search_by_key(&cycle, |fetch| fetch.fetch_cycle) {
        Ok(idx) => fetches.get(idx).map(|fetch| fetch.source_line),
        Err(0) => fetches.first().map(|fetch| fetch.source_line),
        Err(idx) if idx >= fetches.len() => fetches.last().map(|fetch| fetch.source_line),
        Err(idx) => {
            let prev = &fetches[idx - 1];
            let next = &fetches[idx];
            let prev_delta = cycle.abs_diff(prev.fetch_cycle);
            let next_delta = cycle.abs_diff(next.fetch_cycle);
            if prev_delta <= next_delta {
                Some(prev.source_line)
            } else {
                Some(next.source_line)
            }
        }
    }
}

fn write_ula_section_trace(
    writer: &mut BufWriter<File>,
    capture: &FrameCapture,
    fetches: &[renderer::BitmapFetchTrace],
) -> Result<()> {
    writeln!(writer, "[ula_sections]")?;
    let mut active_section: Option<(u32, u32, usize, usize, usize, usize)> = None;
    for event in capture.events.iter().filter(|event| {
        matches!(
            event.kind,
            renderer::VideoEventKind::UlaControl | renderer::VideoEventKind::UlaPalette
        )
    }) {
        let line = event_source_line(fetches, event.cycle).unwrap_or(usize::MAX);
        match &mut active_section {
            Some((start, end, first_line, last_line, ctrl_count, palette_count))
                if event.cycle.saturating_sub(*end) <= 64 =>
            {
                *end = event.cycle;
                *first_line = (*first_line).min(line);
                *last_line = (*last_line).max(line);
                match event.kind {
                    renderer::VideoEventKind::UlaControl => *ctrl_count += 1,
                    renderer::VideoEventKind::UlaPalette => *palette_count += 1,
                    _ => {}
                }
            }
            Some((start, end, first_line, last_line, ctrl_count, palette_count)) => {
                writeln!(
                    writer,
                    "cycles={}..{} lines={}..{} ctrl={} palette={}",
                    *start, *end, *first_line, *last_line, *ctrl_count, *palette_count
                )?;
                let mut ctrl = 0usize;
                let mut palette = 0usize;
                match event.kind {
                    renderer::VideoEventKind::UlaControl => ctrl = 1,
                    renderer::VideoEventKind::UlaPalette => palette = 1,
                    _ => {}
                }
                active_section = Some((event.cycle, event.cycle, line, line, ctrl, palette));
            }
            None => {
                let mut ctrl = 0usize;
                let mut palette = 0usize;
                match event.kind {
                    renderer::VideoEventKind::UlaControl => ctrl = 1,
                    renderer::VideoEventKind::UlaPalette => palette = 1,
                    _ => {}
                }
                active_section = Some((event.cycle, event.cycle, line, line, ctrl, palette));
            }
        }
    }
    if let Some((start, end, first_line, last_line, ctrl_count, palette_count)) = active_section {
        writeln!(
            writer,
            "cycles={}..{} lines={}..{} ctrl={} palette={}",
            start, end, first_line, last_line, ctrl_count, palette_count
        )?;
    }
    writeln!(writer)?;
    Ok(())
}

fn write_palette_position_trace(
    writer: &mut BufWriter<File>,
    capture: &FrameCapture,
    fetches: &[renderer::BitmapFetchTrace],
) -> Result<()> {
    writeln!(writer, "[palette_positions]")?;
    let crtc_2mhz = capture.start_ula.crtc_2mhz();
    for event in capture
        .events
        .iter()
        .filter(|event| matches!(event.kind, renderer::VideoEventKind::UlaPalette))
    {
        let mut event_crtc = capture.start_crtc.clone();
        event_crtc.advance_cpu_cycles_with_clock(event.cycle, crtc_2mhz);
        let source_line = event_source_line(fetches, event.cycle)
            .map(|line| line.to_string())
            .unwrap_or_else(|| "-".to_string());
        writeln!(
            writer,
            "cycle={} val={:02X} vc={} ra={} hc={} ma={:04X} de={} source_line={}",
            event.cycle,
            event.val,
            event_crtc.current_vc(),
            event_crtc.current_ra(),
            event_crtc.current_h_count(),
            event_crtc.current_ma(),
            event_crtc.display_enabled() as u8,
            source_line
        )?;
    }
    writeln!(writer)?;
    Ok(())
}

fn write_user_via_t1_trace(writer: &mut BufWriter<File>, capture: &FrameCapture) -> Result<()> {
    writeln!(writer, "[user_via_t1]")?;
    for event in capture.events.iter().filter(|event| {
        matches!(
            event.kind,
            renderer::VideoEventKind::UserViaT1Write | renderer::VideoEventKind::UserViaT1Timeout
        )
    }) {
        match event.kind {
            renderer::VideoEventKind::UserViaT1Write => {
                writeln!(
                    writer,
                    "cycle={} write addr={:04X} val={:02X}",
                    event.cycle, event.addr, event.val
                )?;
            }
            renderer::VideoEventKind::UserViaT1Timeout => {
                writeln!(
                    writer,
                    "cycle={} timeout ifr={:02X}",
                    event.cycle, event.val
                )?;
            }
            _ => {}
        }
    }
    writeln!(writer)?;
    Ok(())
}

fn summarize_visible_ram_writes(
    writes: &[VisibleRamWriteTrace],
) -> BTreeMap<usize, VisibleRamWriteSummary> {
    let mut per_line: BTreeMap<usize, (VisibleRamWriteSummary, BTreeMap<usize, ()>)> =
        BTreeMap::new();
    for write in writes {
        let (summary, cols) = per_line.entry(write.source_line).or_insert_with(|| {
            (
                VisibleRamWriteSummary {
                    first_cycle: write.cycle,
                    last_cycle: write.cycle,
                    ..VisibleRamWriteSummary::default()
                },
                BTreeMap::new(),
            )
        });
        summary.writes += 1;
        summary.first_cycle = summary.first_cycle.min(write.cycle);
        summary.last_cycle = summary.last_cycle.max(write.cycle);
        cols.insert(write.col, ());
    }
    per_line
        .into_iter()
        .map(|(source_line, (mut summary, cols))| {
            summary.unique_cols = cols.len();
            (source_line, summary)
        })
        .collect()
}

fn summarize_teletext_ram_writes(
    writes: &[TeletextRamWriteTrace],
) -> BTreeMap<usize, VisibleRamWriteSummary> {
    let mut per_row: BTreeMap<usize, (VisibleRamWriteSummary, BTreeMap<usize, ()>)> =
        BTreeMap::new();
    for write in writes {
        let (summary, cols) = per_row.entry(write.row).or_insert_with(|| {
            (
                VisibleRamWriteSummary {
                    first_cycle: write.cycle,
                    last_cycle: write.cycle,
                    ..VisibleRamWriteSummary::default()
                },
                BTreeMap::new(),
            )
        });
        summary.writes += 1;
        summary.first_cycle = summary.first_cycle.min(write.cycle);
        summary.last_cycle = summary.last_cycle.max(write.cycle);
        cols.insert(write.col, ());
    }
    per_row
        .into_iter()
        .map(|(row, (mut summary, cols))| {
            summary.unique_cols = cols.len();
            (row, summary)
        })
        .collect()
}

fn summarize_near_beam_writes(
    writes: &[VisibleRamWriteTrace],
    threshold: i32,
) -> NearBeamWriteSummary {
    let mut summary = NearBeamWriteSummary::default();
    for write in writes
        .iter()
        .filter(|write| write.cycle_delta.abs() <= threshold)
    {
        summary.count += 1;
        summary.min_delta = Some(
            summary
                .min_delta
                .map_or(write.cycle_delta, |v| v.min(write.cycle_delta)),
        );
        summary.max_delta = Some(
            summary
                .max_delta
                .map_or(write.cycle_delta, |v| v.max(write.cycle_delta)),
        );
        summary.first_line = Some(
            summary
                .first_line
                .map_or(write.source_line, |v| v.min(write.source_line)),
        );
        summary.last_line = Some(
            summary
                .last_line
                .map_or(write.source_line, |v| v.max(write.source_line)),
        );
        summary.left_col = Some(summary.left_col.map_or(write.col, |v| v.min(write.col)));
        summary.right_col = Some(summary.right_col.map_or(write.col, |v| v.max(write.col)));
    }
    summary
}

fn build_frame_diff_overlay(previous: &[u8], current: &[u8]) -> (FrameDiffSummary, Vec<u8>) {
    let mut summary = FrameDiffSummary::default();
    let pixel_count = previous.len().min(current.len()) / 4;
    let mut overlay = vec![0u8; renderer::SCREEN_WIDTH * renderer::SCREEN_HEIGHT * 4];
    for i in 0..pixel_count {
        let a = &previous[i * 4..i * 4 + 4];
        let b = &current[i * 4..i * 4 + 4];
        let idx = i * 4;
        if a != b {
            let x = i % renderer::SCREEN_WIDTH;
            let y = i / renderer::SCREEN_WIDTH;
            summary.diff_pixels += 1;
            summary.min_x = Some(summary.min_x.map_or(x, |v| v.min(x)));
            summary.max_x = Some(summary.max_x.map_or(x, |v| v.max(x)));
            summary.min_y = Some(summary.min_y.map_or(y, |v| v.min(y)));
            summary.max_y = Some(summary.max_y.map_or(y, |v| v.max(y)));
            let prev_luma = a[0] as u16 + a[1] as u16 + a[2] as u16;
            let curr_luma = b[0] as u16 + b[1] as u16 + b[2] as u16;
            let (r, g, b) = if curr_luma >= prev_luma {
                (0x00, 0xFF, 0xFF)
            } else {
                (0xFF, 0x60, 0x00)
            };
            overlay[idx] = r;
            overlay[idx + 1] = g;
            overlay[idx + 2] = b;
            overlay[idx + 3] = 0xFF;
        } else {
            overlay[idx + 3] = 0xFF;
        }
    }
    (summary, overlay)
}

pub(crate) fn write_frame_series_bundle(base: &Path, captures: &[FrameCapture]) -> Result<PathBuf> {
    let series_path = base.with_file_name(format!(
        "{}-series.txt",
        base.file_name().unwrap_or_default().to_string_lossy()
    ));
    let file = File::create(&series_path)
        .with_context(|| format!("Failed to create trace series '{}'", series_path.display()))?;
    let mut writer = BufWriter::new(file);
    writeln!(
        writer,
        "frame cpu_cycles pc ula screen_start pixel_hash line_hash edge_hash events ram_writes visible_writes near_beam near_min_delta near_max_delta near_first_line near_last_line near_left_col near_right_col nonzero_lines first_nonzero last_nonzero first_x last_x first_y last_y"
    )?;
    for summary in captures
        .iter()
        .enumerate()
        .map(|(i, c)| summarize_capture(i, c))
    {
        writeln!(
            writer,
            "{} {} {:04X} {:02X} {:04X} {:016X} {:016X} {:016X} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {}",
            summary.frame_index,
            summary.cpu_cycles,
            summary.pc,
            summary.start_ula_control,
            summary.start_screen_start,
            summary.pixel_hash,
            summary.line_hash,
            summary.edge_profile_hash,
            summary.event_count,
            summary.ram_write_count,
            summary.visible_write_count,
            summary.near_beam_write_count,
            summary
                .near_beam_min_delta
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            summary
                .near_beam_max_delta
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            summary
                .near_beam_first_line
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            summary
                .near_beam_last_line
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            summary
                .near_beam_left_col
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            summary
                .near_beam_right_col
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            summary.nonzero_lines,
            summary
                .first_nonzero_line
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            summary
                .last_nonzero_line
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            summary
                .first_nonblack_x
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            summary
                .last_nonblack_x
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            summary
                .first_nonblack_y
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            summary
                .last_nonblack_y
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
        )?;
    }
    writer.flush()?;
    Ok(series_path)
}

pub(crate) fn write_frame_series_details(
    base: &Path,
    captures: &[FrameCapture],
) -> Result<PathBuf> {
    let stem = base.file_name().unwrap_or_default().to_string_lossy();
    let dir = base.with_file_name(format!("{stem}-series"));
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("Failed to create trace series dir '{}'", dir.display()))?;
    for (i, capture) in captures.iter().enumerate() {
        let frame_base = dir.join(format!("frame-{i:02}"));
        let _ = write_trace_bundle(&frame_base, capture)?;
    }
    let suspect_lines = [
        24usize, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 48, 49, 50, 51, 52,
        53, 54, 55,
    ];
    let lines_path = dir.join("changing-lines.txt");
    let file = File::create(&lines_path)
        .with_context(|| format!("Failed to create line trace '{}'", lines_path.display()))?;
    let mut writer = BufWriter::new(file);
    for (i, capture) in captures.iter().enumerate() {
        writeln!(writer, "[frame-{i:02}]")?;
        for line in renderer::trace_bitmap_line_bytes(
            &capture.start_crtc,
            &capture.start_ula,
            &capture.ram,
            capture.bitmap_screen_len,
            &suspect_lines,
        ) {
            let byte_dump = line
                .bytes
                .iter()
                .map(|b| format!("{:02X}", b))
                .collect::<Vec<_>>()
                .join(",");
            writeln!(
                writer,
                "source_line={} row={} scan={} bytes={}",
                line.source_line, line.row, line.scan, byte_dump
            )?;
        }
        writeln!(writer)?;
    }
    writer.flush()?;
    let diffs_path = dir.join("frame-diffs.txt");
    let file = File::create(&diffs_path).with_context(|| {
        format!(
            "Failed to create frame diff trace '{}'",
            diffs_path.display()
        )
    })?;
    let mut writer = BufWriter::new(file);
    writeln!(writer, "pair diff_pixels min_x max_x min_y max_y")?;
    for i in 1..captures.len() {
        let (diff, overlay) =
            build_frame_diff_overlay(&captures[i - 1].pixels, &captures[i].pixels);
        writeln!(
            writer,
            "{:02}->{:02} {} {} {} {} {}",
            i - 1,
            i,
            diff.diff_pixels,
            diff.min_x
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            diff.max_x
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            diff.min_y
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            diff.max_y
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
        )?;
        let diff_path = dir.join(format!("diff-{:02}-{:02}.png", i - 1, i));
        write_rgba_png(
            &diff_path,
            renderer::SCREEN_WIDTH as u32,
            renderer::SCREEN_HEIGHT as u32,
            &overlay,
        )?;
    }
    writer.flush()?;
    Ok(dir)
}

pub(crate) fn write_rgba_png(path: &Path, width: u32, height: u32, pixels: &[u8]) -> Result<()> {
    let file =
        File::create(path).with_context(|| format!("Failed to create PNG '{}'", path.display()))?;
    let writer = BufWriter::new(file);
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder
        .write_header()
        .with_context(|| format!("Failed to write PNG header '{}'", path.display()))?;
    png_writer
        .write_image_data(pixels)
        .with_context(|| format!("Failed to write PNG data '{}'", path.display()))?;
    Ok(())
}

pub(crate) fn write_trace_bundle(
    base: &Path,
    capture: &FrameCapture,
) -> Result<(PathBuf, PathBuf)> {
    let png_path = base.with_extension("png");
    let txt_path = base.with_extension("txt");
    if let Some(parent) = base.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create trace directory '{}'", parent.display()))?;
    }
    write_rgba_png(
        &png_path,
        renderer::SCREEN_WIDTH as u32,
        renderer::SCREEN_HEIGHT as u32,
        &capture.pixels,
    )?;
    let file = File::create(&txt_path)
        .with_context(|| format!("Failed to create trace '{}'", txt_path.display()))?;
    let mut writer = BufWriter::new(file);
    writeln!(writer, "cpu_cycles={}", capture.cpu_cycles)?;
    writeln!(writer, "pc={:04X}", capture.pc)?;
    writeln!(
        writer,
        "start_ula_control={:02X}",
        capture.start_ula.control
    )?;
    writeln!(writer, "end_ula_control={:02X}", capture.end_ula.control)?;
    writeln!(writer, "start_palette={:02X?}", capture.start_ula.palette)?;
    writeln!(writer, "end_palette={:02X?}", capture.end_ula.palette)?;
    writeln!(
        writer,
        "start_screen_start={:04X}",
        capture.start_crtc.screen_start()
    )?;
    writeln!(
        writer,
        "end_screen_start={:04X}",
        capture.end_crtc.screen_start()
    )?;
    writeln!(
        writer,
        "start_cursor_pos={:04X}",
        capture.start_crtc.cursor_pos()
    )?;
    writeln!(
        writer,
        "end_cursor_pos={:04X}",
        capture.end_crtc.cursor_pos()
    )?;
    writeln!(
        writer,
        "start_live hc={} vc={} ra={} ma={:04X} phase={} de={} vsync={}",
        capture.start_crtc.current_h_count(),
        capture.start_crtc.current_vc(),
        capture.start_crtc.current_ra(),
        capture.start_crtc.current_ma(),
        capture.start_crtc.current_cpu_phase(),
        capture.start_crtc.display_enabled() as u8,
        capture.start_crtc.vsync_active() as u8
    )?;
    writeln!(
        writer,
        "end_live hc={} vc={} ra={} ma={:04X} phase={} de={} vsync={}",
        capture.end_crtc.current_h_count(),
        capture.end_crtc.current_vc(),
        capture.end_crtc.current_ra(),
        capture.end_crtc.current_ma(),
        capture.end_crtc.current_cpu_phase(),
        capture.end_crtc.display_enabled() as u8,
        capture.end_crtc.vsync_active() as u8
    )?;
    writeln!(
        writer,
        "geometry hdisp={} vdisp={} scanlines={}",
        capture.end_crtc.h_displayed(),
        capture.end_crtc.v_displayed(),
        capture.end_crtc.scanlines_per_row()
    )?;
    let pixel_bounds = summarize_pixel_bounds(&capture.pixels);
    writeln!(
        writer,
        "pixel_bounds first_x={} last_x={} first_y={} last_y={} edge_hash={:016X}",
        pixel_bounds
            .first_nonblack_x
            .map(|v| v.to_string())
            .unwrap_or_else(|| "-".to_string()),
        pixel_bounds
            .last_nonblack_x
            .map(|v| v.to_string())
            .unwrap_or_else(|| "-".to_string()),
        pixel_bounds
            .first_nonblack_y
            .map(|v| v.to_string())
            .unwrap_or_else(|| "-".to_string()),
        pixel_bounds
            .last_nonblack_y
            .map(|v| v.to_string())
            .unwrap_or_else(|| "-".to_string()),
        pixel_bounds.edge_profile_hash
    )?;
    writeln!(writer, "sysvia_ifr={:02X}", capture.sysvia_ifr)?;
    writeln!(writer, "sysvia_ier={:02X}", capture.sysvia_ier)?;
    writeln!(writer, "uservia_ifr={:02X}", capture.uservia_ifr)?;
    writeln!(writer, "uservia_ier={:02X}", capture.uservia_ier)?;
    let fetch_trace_count = (capture.start_crtc.h_displayed() as usize)
        .saturating_mul(capture.start_crtc.v_displayed() as usize)
        .saturating_mul(capture.start_crtc.scanlines_per_row().max(1) as usize);
    let fetches = renderer::trace_bitmap_fetches(
        &capture.start_crtc,
        &capture.start_ula,
        &capture.ram,
        capture.bitmap_screen_len,
        fetch_trace_count,
    );
    writeln!(writer)?;
    writeln!(writer, "[fetches]")?;
    for fetch in fetches.iter().take(512) {
        let decoded_trace = fetch
            .decoded_indices
            .iter()
            .take(fetch.ppb.min(8))
            .map(|v| format!("{:X}", v))
            .collect::<Vec<_>>()
            .join("");
        let shift_palette_trace = fetch
            .shift_palette_indices
            .iter()
            .take(fetch.ppb.min(8))
            .map(|v| format!("{:X}", v))
            .collect::<Vec<_>>()
            .join("");
        let shiftreg_trace = fetch
            .shiftregs
            .iter()
            .take(fetch.ppb.min(8))
            .map(|v| format!("{:02X}", v))
            .collect::<Vec<_>>()
            .join(",");
        writeln!(
            writer,
            "col={} fetch_cycle={} row={} scan={} source_line={} y={}..{} de={} char_addr={:04X} ram_addr={:04X} byte={:02X} ppb={} decoded={} shiftpal={} shift={}",
            fetch.col,
            fetch.fetch_cycle,
            fetch.row,
            fetch.scan,
            fetch.source_line,
            fetch.y0,
            fetch.y1,
            fetch.display_enabled as u8,
            fetch.char_addr,
            fetch.ram_addr,
            fetch.byte,
            fetch.ppb,
            decoded_trace,
            shift_palette_trace,
            shiftreg_trace
        )?;
    }
    let line_summaries = renderer::summarize_bitmap_lines(
        &capture.start_crtc,
        &capture.start_ula,
        &capture.ram,
        capture.bitmap_screen_len,
    );
    let phase_sample_lines = select_phase_sample_lines(&line_summaries);
    let phase_lines = trace_phase_lines(&capture.pixels, &fetches, &phase_sample_lines);
    writeln!(writer)?;
    writeln!(writer, "[phase_lines]")?;
    for line in phase_lines {
        writeln!(
            writer,
            "source_line={} row={} scan={} y={}..{} fetch_cycle={} col={} char_addr={:04X} ram_addr={:04X} byte={:02X} shiftreg={:02X} row_first_x={} row_last_x={}",
            line.source_line,
            line.row,
            line.scan,
            line.y0,
            line.y1,
            line.first_fetch_cycle,
            line.first_col,
            line.first_char_addr,
            line.first_ram_addr,
            line.first_byte,
            line.first_shiftreg,
            line.row_first_x
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            line.row_last_x
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
        )?;
    }
    writeln!(writer)?;
    write_ula_section_trace(&mut writer, capture, &fetches)?;
    write_palette_position_trace(&mut writer, capture, &fetches)?;
    write_user_via_t1_trace(&mut writer, capture)?;
    writeln!(writer)?;
    writeln!(writer, "[line_summary]")?;
    for line in line_summaries {
        writeln!(
            writer,
            "source_line={} row={} scan={} y={}..{} nonzero={} first_col={} last_col={} byte_hash={:08X} decoded_hash={:08X}",
            line.source_line,
            line.row,
            line.scan,
            line.y0,
            line.y1,
            line.nonzero_fetches,
            line.first_nonzero_col
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            line.last_nonzero_col
                .map(|v| v.to_string())
                .unwrap_or_else(|| "-".to_string()),
            line.byte_hash,
            line.decoded_hash
        )?;
    }
    if capture.start_ula.is_teletext() {
        let teletext_rows = trace_teletext_rows(capture);
        let teletext_ram_writes = trace_teletext_ram_writes(capture);
        let teletext_ram_write_summary = summarize_teletext_ram_writes(&teletext_ram_writes);
        writeln!(writer)?;
        writeln!(writer, "[teletext_screen]")?;
        for row in &teletext_rows {
            writeln!(
                writer,
                "row={:02} text='{}' bytes={}",
                row.row, row.text, row.hex_bytes
            )?;
        }
        writeln!(writer)?;
        writeln!(writer, "[teletext_ram_write_summary]")?;
        for (row, summary) in &teletext_ram_write_summary {
            writeln!(
                writer,
                "row={} writes={} unique_cols={} first_cycle={} last_cycle={}",
                row, summary.writes, summary.unique_cols, summary.first_cycle, summary.last_cycle
            )?;
        }
        writeln!(writer)?;
        writeln!(writer, "[teletext_ram_writes]")?;
        for write in &teletext_ram_writes {
            writeln!(
                writer,
                "{:6} addr={:04X} {:02X}->{:02X} row={} col={} old='{}' new='{}'",
                write.cycle,
                write.addr,
                write.old_val,
                write.new_val,
                write.row,
                write.col,
                teletext_display_char(write.old_val),
                teletext_display_char(write.new_val)
            )?;
        }
    } else {
        let visible_ram_writes = trace_visible_ram_writes(capture);
        let visible_ram_write_summary = summarize_visible_ram_writes(&visible_ram_writes);
        writeln!(writer)?;
        writeln!(writer, "[visible_ram_write_summary]")?;
        for (source_line, summary) in &visible_ram_write_summary {
            writeln!(
                writer,
                "source_line={} writes={} unique_cols={} first_cycle={} last_cycle={}",
                source_line,
                summary.writes,
                summary.unique_cols,
                summary.first_cycle,
                summary.last_cycle
            )?;
        }
        writeln!(writer)?;
        writeln!(writer, "[visible_ram_writes]")?;
        for write in &visible_ram_writes {
            writeln!(
                writer,
                "{:6} fetch={:6} delta={:6} addr={:04X} {:02X}->{:02X} source_line={} row={} scan={} col={} char_addr={:04X}",
                write.cycle,
                write.fetch_cycle,
                write.cycle_delta,
                write.addr,
                write.old_val,
                write.new_val,
                write.source_line,
                write.row,
                write.scan,
                write.col,
                write.char_addr
            )?;
        }
    }
    writeln!(writer)?;
    writeln!(writer, "[events]")?;
    for event in &capture.events {
        writeln!(
            writer,
            "{:6} {:?} addr={:04X} val={:02X}",
            event.cycle, event.kind, event.addr, event.val
        )?;
    }
    writer.flush()?;
    Ok((png_path, txt_path))
}

pub(crate) struct PendingOsbyteTrace {
    pub(crate) return_pc: u16,
    pub(crate) a: u8,
    pub(crate) x: u8,
    pub(crate) y: u8,
    pub(crate) caller_jsr: u16,
    pub(crate) stack_callers: [u16; 4],
}

#[allow(dead_code)]
pub(crate) struct StartupLog {
    path: PathBuf,
    writer: BufWriter<File>,
    frame_index: u64,
    last_ula_control: Option<u8>,
    last_screen_start: Option<u16>,
    saw_pc_3400: bool,
    saw_pc_10a0: bool,
    saw_pc_10a8: bool,
    saw_pc_e594: bool,
    saw_pc_dcef: bool,
    rom_path_hits: BTreeMap<u16, u32>,
    e772_hits: u32,
    osbyte_hits: u32,
    pending_osbyte: Vec<PendingOsbyteTrace>,
    last_watched_vars: Option<[u8; 10]>,
    teletext_write_logs: usize,
    teletext_screen_logs: usize,
}

#[allow(dead_code)]
impl StartupLog {
    pub(crate) fn create() -> Result<Self> {
        let dir = debug_dir();
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("Failed to create debug dir '{}'", dir.display()))?;
        let path = dir.join(format!(
            "startup-{}.txt",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
        ));
        let file = File::create(&path)
            .with_context(|| format!("Failed to create startup log '{}'", path.display()))?;
        let mut writer = BufWriter::new(file);
        writeln!(writer, "startup_log={}", path.display())?;
        Ok(Self {
            path,
            writer,
            frame_index: 0,
            last_ula_control: None,
            last_screen_start: None,
            saw_pc_3400: false,
            saw_pc_10a0: false,
            saw_pc_10a8: false,
            saw_pc_e594: false,
            saw_pc_dcef: false,
            rom_path_hits: BTreeMap::new(),
            e772_hits: 0,
            osbyte_hits: 0,
            pending_osbyte: Vec::new(),
            last_watched_vars: None,
            teletext_write_logs: 0,
            teletext_screen_logs: 0,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn log<S: AsRef<str>>(&mut self, line: S) {
        let _ = writeln!(self.writer, "{}", line.as_ref());
    }

    pub(crate) fn log_sys_via_snapshot(
        &mut self,
        cpu_cycles: u64,
        pc: u16,
        label: &str,
        bbc: &Bbc,
    ) {
        let via = &bbc.sheila.sys_via.via;
        self.log(format!(
            "cy={} pc={:04X} {} sysvia t1={:04X} t2={:04X} ifr={:02X} ier={:02X} acr={:02X} pcr={:02X} irq={} t1_active={} t1_irq_en={} t2_active={} t2_irq_en={}",
            cpu_cycles, pc, label, via.t1_counter, via.t2_counter, via.ifr, via.ier, via.acr, via.pcr,
            u8::from(via.irq), u8::from(via.t1_active), u8::from(via.t1_irq_enabled), u8::from(via.t2_active), u8::from(via.t2_irq_enabled)
        ));
        self.log(format!(
            "cy={} pc={:04X} {} vars 031D={:02X} 031F={:02X} 0320={:02X} 0321={:02X} 0322={:02X} 0323={:02X} 034C={:02X} 034D={:02X} 0355={:02X} 0250={:02X} 0251={:02X} 0252={:02X} 0253={:02X}",
            cpu_cycles, pc, label,
            bbc.peek_byte(0x031D), bbc.peek_byte(0x031F), bbc.peek_byte(0x0320), bbc.peek_byte(0x0321),
            bbc.peek_byte(0x0322), bbc.peek_byte(0x0323), bbc.peek_byte(0x034C), bbc.peek_byte(0x034D),
            bbc.peek_byte(0x0355), bbc.peek_byte(0x0250), bbc.peek_byte(0x0251), bbc.peek_byte(0x0252), bbc.peek_byte(0x0253),
        ));
    }

    pub(crate) fn log_branch_dump(&mut self, cpu_cycles: u64, pc: u16, label: &str, bbc: &Bbc) {
        let cpu = &bbc.cpu;
        self.log(format!(
            "cy={} pc={:04X} {} cpu a={:02X} x={:02X} y={:02X} sp={:02X} p={:02X}",
            cpu_cycles, pc, label, cpu.a, cpu.x, cpu.y, cpu.sp, cpu.p
        ));
        let stack_base = 0x0100u16 + cpu.sp as u16;
        let stack = (0..8u16)
            .map(|i| format!("{:02X}", bbc.peek_byte(stack_base.wrapping_add(i))))
            .collect::<Vec<_>>()
            .join(" ");
        self.log(format!(
            "cy={} pc={:04X} {} stack {:04X}: {}",
            cpu_cycles, pc, label, stack_base, stack
        ));
        let zp = [
            0x0070u16, 0x0071, 0x0072, 0x0073, 0x0074, 0x0075, 0x0076, 0x0077, 0x0078, 0x0079,
            0x007A, 0x007B, 0x007C, 0x007D,
        ]
        .into_iter()
        .map(|addr| format!("{addr:04X}={:02X}", bbc.peek_byte(addr)))
        .collect::<Vec<_>>()
        .join(" ");
        self.log(format!(
            "cy={} pc={:04X} {} zp {}",
            cpu_cycles, pc, label, zp
        ));
        self.log_sys_via_snapshot(cpu_cycles, pc, label, bbc);
    }

    pub(crate) fn log_key(
        &mut self,
        cpu_cycles: u64,
        pc: u16,
        row: u8,
        col: u8,
        pressed: bool,
        bbc: &Bbc,
    ) {
        self.log(format!(
            "cy={} pc={:04X} key {} row={} col={}",
            cpu_cycles,
            pc,
            if pressed { "down" } else { "up" },
            row,
            col
        ));
        self.log_sys_via_snapshot(
            cpu_cycles,
            pc,
            if pressed {
                "after_key_down"
            } else {
                "after_key_up"
            },
            bbc,
        );
    }

    pub(crate) fn log_marker(&mut self, cpu_cycles: u64, pc: u16, label: &str) {
        self.log(format!("cy={} pc={:04X} {}", cpu_cycles, pc, label));
    }

    pub(crate) fn observe_watched_vars(&mut self, bbc: &Bbc) {
        let current = [
            bbc.peek_byte(0x031D),
            bbc.peek_byte(0x031F),
            bbc.peek_byte(0x0320),
            bbc.peek_byte(0x0321),
            bbc.peek_byte(0x0322),
            bbc.peek_byte(0x0323),
            bbc.peek_byte(0x034C),
            bbc.peek_byte(0x034D),
            bbc.peek_byte(0x0355),
            bbc.peek_byte(0x0248),
        ];
        let previous = self.last_watched_vars.replace(current);
        let Some(previous) = previous else {
            return;
        };
        let names = [
            "031D", "031F", "0320", "0321", "0322", "0323", "034C", "034D", "0355", "0248",
        ];
        for (idx, (&before, &after)) in previous.iter().zip(current.iter()).enumerate() {
            if before != after {
                self.log(format!(
                    "cy={} pc={:04X} var_write {} {:02X}->{:02X}",
                    bbc.cpu.cycles, bbc.cpu.pc, names[idx], before, after
                ));
            }
        }
    }

    pub(crate) fn observe_startup_pc(&mut self, bbc: &Bbc) {
        if !bbc.cpu.at_instruction_boundary() {
            return;
        }
        if !self.pending_osbyte.is_empty() {
            let mut idx = 0usize;
            while idx < self.pending_osbyte.len() {
                if self.pending_osbyte[idx].return_pc == bbc.cpu.pc {
                    let pending = self.pending_osbyte.remove(idx);
                    self.log(format!(
                        "cy={} pc={:04X} osbyte_return A={:02X} X={:02X} Y={:02X} call_a={:02X} call_x={:02X} call_y={:02X} caller_jsr={:04X} stack_callers={:04X},{:04X},{:04X},{:04X}",
                        bbc.cpu.cycles, bbc.cpu.pc, bbc.cpu.a, bbc.cpu.x, bbc.cpu.y, pending.a,
                        pending.x, pending.y, pending.caller_jsr, pending.stack_callers[0],
                        pending.stack_callers[1], pending.stack_callers[2], pending.stack_callers[3],
                    ));
                    continue;
                }
                idx += 1;
            }
        }
        if bbc.cpu.pc == 0xFFF4 && self.osbyte_hits < 128 {
            let a = bbc.cpu.a;
            if matches!(a, 0x03 | 0x8F | 0xA1 | 0xEC) {
                self.osbyte_hits += 1;
                let sp = bbc.cpu.sp;
                let low = bbc.peek_byte(0x0100 + sp.wrapping_add(1) as u16);
                let high = bbc.peek_byte(0x0100 + sp.wrapping_add(2) as u16);
                let pushed = u16::from_le_bytes([low, high]);
                let return_pc = pushed.wrapping_add(1);
                let caller_jsr = pushed.wrapping_sub(2);
                let mut stack_callers = [0u16; 4];
                for (idx, caller) in stack_callers.iter_mut().enumerate() {
                    let stack_offset = 1u8.wrapping_add((idx as u8) * 2);
                    let lo = bbc.peek_byte(0x0100 + sp.wrapping_add(stack_offset) as u16);
                    let hi = bbc.peek_byte(0x0100 + sp.wrapping_add(stack_offset + 1) as u16);
                    let ret_minus_1 = u16::from_le_bytes([lo, hi]);
                    *caller = ret_minus_1.wrapping_sub(2);
                }
                self.log(format!(
                    "cy={} pc={:04X} osbyte_entry A={:02X} X={:02X} Y={:02X} SP={:02X} caller_jsr={:04X} return_pc={:04X} stack_callers={:04X},{:04X},{:04X},{:04X}",
                    bbc.cpu.cycles, bbc.cpu.pc, a, bbc.cpu.x, bbc.cpu.y, bbc.cpu.sp, caller_jsr,
                    return_pc, stack_callers[0], stack_callers[1], stack_callers[2], stack_callers[3],
                ));
                self.pending_osbyte.push(PendingOsbyteTrace {
                    return_pc,
                    a,
                    x: bbc.cpu.x,
                    y: bbc.cpu.y,
                    caller_jsr,
                    stack_callers,
                });
            }
        }
        if bbc.cpu.pc == 0xE772 && self.e772_hits < 48 {
            self.e772_hits += 1;
            let sp = bbc.cpu.sp;
            let low = bbc.peek_byte(0x0100 + sp.wrapping_add(1) as u16);
            let high = bbc.peek_byte(0x0100 + sp.wrapping_add(2) as u16);
            let pushed = u16::from_le_bytes([low, high]);
            let caller_next = pushed.wrapping_add(1);
            let caller_jsr = pushed.wrapping_sub(2);
            let via = &bbc.sheila.sys_via.via;
            let port_b_pins = (via.orb & via.ddrb) | !via.ddrb;
            self.log(format!(
                "cy={} pc={:04X} pc_hit_E772 caller_jsr={:04X} caller_next={:04X} A={:02X} X={:02X} Y={:02X} SP={:02X} ORA={:02X} ORB={:02X} DDRA={:02X} DDRB={:02X} portbpins={:02X} IC32={:02X} IFR={:02X} IER={:02X}",
                bbc.cpu.cycles, bbc.cpu.pc, caller_jsr, caller_next, bbc.cpu.a, bbc.cpu.x, bbc.cpu.y,
                bbc.cpu.sp, via.ora, via.orb, via.ddra, via.ddrb, port_b_pins, bbc.sheila.sys_via.ic32,
                via.ifr, via.ier,
            ));
        }
        if matches!(bbc.cpu.pc, 0x8F37 | 0x8F45 | 0x8F48) {
            let hits = self.rom_path_hits.entry(bbc.cpu.pc).or_insert(0);
            if *hits < 8 {
                *hits += 1;
                self.log(format!(
                    "cy={} pc={:04X} dfs_probe A={:02X} X={:02X} Y={:02X} SP={:02X} zp_a0={:02X} zp_a1={:02X} zp_a4={:02X} zp_a5={:02X} zp_a7={:02X} zp_cf={:02X} fe28={:02X} fe2a={:02X} fe2b={:02X} fee5={:02X}",
                    bbc.cpu.cycles, bbc.cpu.pc, bbc.cpu.a, bbc.cpu.x, bbc.cpu.y, bbc.cpu.sp,
                    bbc.peek_byte(0x00A0), bbc.peek_byte(0x00A1), bbc.peek_byte(0x00A4), bbc.peek_byte(0x00A5),
                    bbc.peek_byte(0x00A7), bbc.peek_byte(0x00CF), bbc.peek_byte(0xFE28), bbc.peek_byte(0xFE2A),
                    bbc.peek_byte(0xFE2B), bbc.peek_byte(0xFEE5),
                ));
            }
        }
        let label = match bbc.cpu.pc {
            0xCBA3 => "pc_hit_CBA3_mode_switch",
            0xCBA6 => "pc_hit_CBA6_mode_switch",
            0xC95E => "pc_hit_C95E_crtc_prog",
            0xDD06 => "pc_hit_DD06_sysvia_irq",
            0xDD37 => "pc_hit_DD37_flash_toggle",
            0xEA00 => "pc_hit_EA00_ula_write",
            _ => return,
        };
        let hits = self.rom_path_hits.entry(bbc.cpu.pc).or_insert(0);
        if *hits >= 8 {
            return;
        }
        *hits += 1;
        self.log_marker(bbc.cpu.cycles, bbc.cpu.pc, label);
        self.log_sys_via_snapshot(bbc.cpu.cycles, bbc.cpu.pc, label, bbc);
    }

    pub(crate) fn log_capture(&mut self, capture: &FrameCapture, bbc: &Bbc) {
        let start_screen = capture.start_crtc.screen_start();
        let end_screen = capture.end_crtc.screen_start();
        if self.last_ula_control != Some(capture.end_ula.control)
            || self.last_screen_start != Some(end_screen)
        {
            self.log(format!(
                "frame={} cy={} pc={:04X} mode start_ula={:02X} end_ula={:02X} start_scr={:04X} end_scr={:04X}",
                self.frame_index, capture.cpu_cycles, capture.pc, capture.start_ula.control,
                capture.end_ula.control, start_screen, end_screen
            ));
            self.last_ula_control = Some(capture.end_ula.control);
            self.last_screen_start = Some(end_screen);
        }
        for event in &capture.events {
            match event.kind {
                renderer::VideoEventKind::UlaControl => self.log(format!(
                    "frame={} cy={} pc={:04X} FE20={:02X}",
                    self.frame_index,
                    capture.cpu_cycles + event.cycle as u64,
                    capture.pc,
                    event.val
                )),
                renderer::VideoEventKind::CrtcAddress | renderer::VideoEventKind::CrtcData => {
                    self.log(format!(
                        "frame={} cy={} pc={:04X} {:04X}={:02X}",
                        self.frame_index,
                        capture.cpu_cycles + event.cycle as u64,
                        capture.pc,
                        event.addr,
                        event.val
                    ));
                }
                _ => {}
            }
        }
        if capture.start_ula.is_teletext() {
            let screen_offset = capture.start_crtc.screen_start() as usize & 0x03FF;
            let mut teletext_writes = 0usize;
            let mut row_hits = BTreeMap::<usize, usize>::new();
            for event in capture
                .events
                .iter()
                .filter(|event| matches!(event.kind, renderer::VideoEventKind::RamWrite))
            {
                if !(0x7C00..=0x7FFF).contains(&event.addr) {
                    continue;
                }
                let offset = event.addr as usize - 0x7C00;
                let rel = offset.wrapping_sub(screen_offset) & 0x03FF;
                let row = rel / teletext::COLS;
                let col = rel % teletext::COLS;
                if row >= teletext::ROWS {
                    continue;
                }
                teletext_writes += 1;
                *row_hits.entry(row).or_default() += 1;
                if self.teletext_write_logs < 128 {
                    self.log(format!(
                        "frame={} cy={} pc={:04X} teletext_write row={} col={} addr={:04X} val={:02X} '{}'",
                        self.frame_index, capture.cpu_cycles + event.cycle as u64, capture.pc, row,
                        col, event.addr, event.val & 0x7F, teletext_display_char(event.val)
                    ));
                    self.teletext_write_logs += 1;
                }
            }
            if teletext_writes != 0 {
                let row_summary = row_hits
                    .into_iter()
                    .map(|(row, count)| format!("{row}:{count}"))
                    .collect::<Vec<_>>()
                    .join(",");
                self.log(format!(
                    "frame={} cy={} pc={:04X} teletext_write_summary total={} rows={}",
                    self.frame_index, capture.cpu_cycles, capture.pc, teletext_writes, row_summary
                ));
                if teletext_writes >= 500 && self.teletext_screen_logs < 4 {
                    self.log(format!(
                        "frame={} cy={} pc={:04X} teletext_screen_snapshot",
                        self.frame_index, capture.cpu_cycles, capture.pc
                    ));
                    for row in trace_teletext_rows(capture)
                        .into_iter()
                        .take(teletext::ROWS)
                    {
                        self.log(format!(
                            "frame={} row={:02} '{}'",
                            self.frame_index, row.row, row.text
                        ));
                    }
                    self.teletext_screen_logs += 1;
                }
            }
        }
        if !self.saw_pc_3400 && capture.pc == 0x3400 {
            self.saw_pc_3400 = true;
            self.log_marker(capture.cpu_cycles, capture.pc, "pc_hit_3400");
            self.log_sys_via_snapshot(capture.cpu_cycles, capture.pc, "pc_hit_3400", bbc);
        }
        if !self.saw_pc_10a0 && capture.pc == 0x10A0 {
            self.saw_pc_10a0 = true;
            self.log_marker(capture.cpu_cycles, capture.pc, "pc_hit_10A0");
            self.log_sys_via_snapshot(capture.cpu_cycles, capture.pc, "pc_hit_10A0", bbc);
        }
        if !self.saw_pc_10a8 && capture.pc == 0x10A8 {
            self.saw_pc_10a8 = true;
            self.log_marker(capture.cpu_cycles, capture.pc, "pc_hit_10A8");
            self.log_sys_via_snapshot(capture.cpu_cycles, capture.pc, "pc_hit_10A8", bbc);
        }
        if !self.saw_pc_e594 && capture.pc == 0xE594 {
            self.saw_pc_e594 = true;
            self.log_marker(capture.cpu_cycles, capture.pc, "pc_hit_E594");
            self.log_branch_dump(capture.cpu_cycles, capture.pc, "pc_hit_E594", bbc);
        }
        if !self.saw_pc_dcef && capture.pc == 0xDCEF {
            self.saw_pc_dcef = true;
            self.log_marker(capture.cpu_cycles, capture.pc, "pc_hit_DCEF");
            self.log_branch_dump(capture.cpu_cycles, capture.pc, "pc_hit_DCEF", bbc);
        }
        self.frame_index += 1;
    }

    pub(crate) fn flush(&mut self) {
        let _ = self.writer.flush();
    }
}
