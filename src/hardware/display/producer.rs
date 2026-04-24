use crate::display::{
    DisplayFrame, DisplayFrameEnd, DisplayFrameStart, DisplayInterpretation, DisplayProducerJob,
    DisplayProducerOutput, DisplayUpdateBatch, ScanlineBatch, batch_scanline_spans,
    expand_scanline_spans,
};
use crate::renderer;
use std::time::Instant;

pub struct ProducedDisplayStream {
    pub batches: Vec<DisplayUpdateBatch>,
    pub raster_ms: f32,
    pub crt_blur_ms: f32,
}

pub struct DisplayStreamProducer {
    blur_scratch: Vec<[u8; 3]>,
    max_spans_per_batch: usize,
    has_surface: bool,
    last_interpretation: Option<DisplayInterpretation>,
    active_frame: Option<ActiveDisplayFrame>,
}

struct ActiveDisplayFrame {
    start: DisplayFrameStart,
    blur_enabled: bool,
    can_stream_incremental: bool,
    events: Vec<renderer::VideoEvent>,
    live_renderer: Option<renderer::LiveFrameRenderer>,
    pending_batches: Vec<ScanlineBatch>,
}

impl DisplayStreamProducer {
    pub fn new(max_spans_per_batch: usize) -> Self {
        Self {
            blur_scratch: vec![[0u8; 3]; renderer::SCREEN_WIDTH],
            max_spans_per_batch: max_spans_per_batch.max(1),
            has_surface: false,
            last_interpretation: None,
            active_frame: None,
        }
    }

    pub fn clear(&mut self) {
        self.has_surface = false;
        self.last_interpretation = None;
        self.active_frame = None;
    }

    pub fn produce(
        &mut self,
        display: &DisplayProducerJob,
        blur_enabled: bool,
    ) -> ProducedDisplayStream {
        self.begin_frame(
            DisplayFrameStart {
                sequence: display.sequence,
                blink_on: display.blink_on,
                bitmap_screen_len: display.bitmap_screen_len,
                crtc: display.start_crtc.clone(),
                ula: display.start_ula.clone(),
                ram: display.start_ram.clone(),
            },
            blur_enabled,
        );
        let incremental = self.push_video_events(display.events.clone());
        debug_assert!(incremental.batches.is_empty());
        self.end_frame(
            DisplayFrameEnd {
                crtc: display.end_crtc.clone(),
                ula: display.end_ula.clone(),
                ram: display.end_ram.clone(),
            },
            blur_enabled,
        )
    }

    pub fn begin_frame(&mut self, start: DisplayFrameStart, blur_enabled: bool) {
        let can_stream_incremental = !blur_enabled
            && self.has_surface
            && !start.ula.is_teletext()
            && self.last_interpretation == Some(start.display_interpretation());
        self.active_frame = Some(ActiveDisplayFrame {
            start,
            blur_enabled,
            can_stream_incremental,
            events: Vec::new(),
            live_renderer: None,
            pending_batches: Vec::new(),
        });
    }

    pub fn push_video_events(
        &mut self,
        events: Vec<renderer::VideoEvent>,
    ) -> ProducedDisplayStream {
        let max_spans_per_batch = self.max_spans_per_batch;
        let Some(frame) = self.active_frame.as_mut() else {
            return ProducedDisplayStream {
                batches: Vec::new(),
                raster_ms: 0.0,
                crt_blur_ms: 0.0,
            };
        };
        if events.is_empty() {
            return ProducedDisplayStream {
                batches: Vec::new(),
                raster_ms: 0.0,
                crt_blur_ms: 0.0,
            };
        }

        if frame.live_renderer.is_none() {
            frame.events.extend(events);
            if renderer::events_need_live_renderer(&frame.events, &frame.start.ula) {
                let mut live = renderer::LiveFrameRenderer::new(
                    frame.start.crtc.clone(),
                    frame.start.ula.clone(),
                    frame.start.ram.clone(),
                    frame.start.blink_on,
                    frame.start.bitmap_screen_len,
                );
                for &event in &frame.events {
                    live.apply_event(event);
                    frame
                        .pending_batches
                        .extend(live.take_scanline_batches(max_spans_per_batch));
                }
                frame.live_renderer = Some(live);
            }
            return ProducedDisplayStream {
                batches: Vec::new(),
                raster_ms: 0.0,
                crt_blur_ms: 0.0,
            };
        }

        if let Some(live) = frame.live_renderer.as_mut() {
            for event in events {
                live.apply_event(event);
                let batches = live.take_scanline_batches(max_spans_per_batch);
                frame.pending_batches.extend(batches);
            }
        }
        flush_incremental_batches(frame)
    }

    pub fn end_frame(&mut self, end: DisplayFrameEnd, blur_enabled: bool) -> ProducedDisplayStream {
        let Some(mut frame) = self.active_frame.take() else {
            return ProducedDisplayStream {
                batches: Vec::new(),
                raster_ms: 0.0,
                crt_blur_ms: 0.0,
            };
        };

        let incremental_allowed =
            !self.requires_full_frame_publish(&frame.start, &end, blur_enabled);
        let rendered = if let Some(mut live) = frame.live_renderer.take() {
            let raster_start = Instant::now();
            live.finish_frame();
            frame
                .pending_batches
                .extend(live.take_scanline_batches(self.max_spans_per_batch));
            let raster_ms = raster_start.elapsed().as_secs_f32() * 1000.0;
            let interpretation = DisplayInterpretation {
                ula_control: end.ula.control & 0xFE,
                h_displayed: end.crtc.h_displayed(),
                v_displayed: end.crtc.v_displayed(),
                scanlines_per_row: end.crtc.scanlines_per_row(),
                bitmap_screen_len: frame.start.bitmap_screen_len,
            };

            if incremental_allowed && !frame.blur_enabled {
                RenderedDisplayOutput {
                    output: DisplayProducerOutput::ScanlineBatches {
                        sequence: frame.start.sequence,
                        raster_ms,
                        crt_blur_ms: 0.0,
                        interpretation,
                        batches: frame.pending_batches,
                    },
                    raster_ms,
                    crt_blur_ms: 0.0,
                }
            } else {
                let blur_start = Instant::now();
                let mut pixels = live.into_pixels();
                if blur_enabled {
                    renderer::apply_crt_blur_with_scratch(
                        &mut pixels,
                        renderer::SCREEN_WIDTH,
                        renderer::SCREEN_HEIGHT,
                        &mut self.blur_scratch,
                    );
                }
                let crt_blur_ms = blur_start.elapsed().as_secs_f32() * 1000.0;
                RenderedDisplayOutput {
                    output: DisplayProducerOutput::Frame(DisplayFrame {
                        sequence: frame.start.sequence,
                        pixels: pixels.into(),
                        raster_ms,
                        crt_blur_ms,
                        interpretation,
                    }),
                    raster_ms,
                    crt_blur_ms,
                }
            }
        } else {
            let display = DisplayProducerJob::from_frame_parts(&frame.start, frame.events, end);
            produce_display_output(
                &display,
                incremental_allowed,
                frame.blur_enabled,
                &mut self.blur_scratch,
                self.max_spans_per_batch,
            )
        };

        let interpretation = match &rendered.output {
            DisplayProducerOutput::Frame(frame) => frame.interpretation,
            DisplayProducerOutput::ScanlineBatches { interpretation, .. } => *interpretation,
        };
        let batches = DisplayUpdateBatch::from_producer_output(rendered.output);
        if !batches.is_empty() {
            self.has_surface = true;
            self.last_interpretation = Some(interpretation);
        }

        ProducedDisplayStream {
            batches,
            raster_ms: rendered.raster_ms,
            crt_blur_ms: rendered.crt_blur_ms,
        }
    }

    fn requires_full_frame_publish(
        &self,
        start: &DisplayFrameStart,
        end: &DisplayFrameEnd,
        blur_enabled: bool,
    ) -> bool {
        if blur_enabled || !self.has_surface {
            return true;
        }

        // Teletext always uses a full-frame publish: the live renderer marks
        // every row dirty each frame (via render_to), so incremental scanline
        // batches would require ~512 × 1.3 MB buffer clones — far more
        // expensive than a single full-frame Arc move.
        if end.ula.is_teletext() {
            return true;
        }

        let interpretation = DisplayInterpretation {
            ula_control: end.ula.control & 0xFE,
            h_displayed: end.crtc.h_displayed(),
            v_displayed: end.crtc.v_displayed(),
            scanlines_per_row: end.crtc.scanlines_per_row(),
            bitmap_screen_len: start.bitmap_screen_len,
        };
        if self.last_interpretation != Some(interpretation) {
            return true;
        }

        if start.ula.is_teletext() != end.ula.is_teletext() {
            return true;
        }

        ((start.ula.control ^ end.ula.control) & 0x1E) != 0
    }
}

fn flush_incremental_batches(frame: &mut ActiveDisplayFrame) -> ProducedDisplayStream {
    if !frame.can_stream_incremental || frame.pending_batches.is_empty() {
        return ProducedDisplayStream {
            batches: Vec::new(),
            raster_ms: 0.0,
            crt_blur_ms: 0.0,
        };
    }

    let interpretation = frame.start.display_interpretation();
    let output = DisplayProducerOutput::ScanlineBatches {
        sequence: frame.start.sequence,
        raster_ms: 0.0,
        crt_blur_ms: 0.0,
        interpretation,
        batches: std::mem::take(&mut frame.pending_batches),
    };
    ProducedDisplayStream {
        batches: DisplayUpdateBatch::from_producer_output(output),
        raster_ms: 0.0,
        crt_blur_ms: 0.0,
    }
}

pub struct RenderedDisplayOutput {
    pub output: DisplayProducerOutput,
    pub raster_ms: f32,
    pub crt_blur_ms: f32,
}

pub fn render_display_pixels(display: &DisplayProducerJob) -> Vec<u8> {
    let mut pixels = vec![0u8; renderer::SCREEN_WIDTH * renderer::SCREEN_HEIGHT * 4];
    renderer::render_frame(
        &display.start_crtc,
        &display.start_ula,
        &display.end_crtc,
        &display.end_ula,
        &display.events,
        &display.start_ram,
        &display.end_ram,
        &mut pixels,
        display.blink_on,
        display.bitmap_screen_len,
    );
    pixels
}

pub fn render_display_output(
    display: &DisplayProducerJob,
) -> (Option<Vec<u8>>, Option<Vec<crate::display::ScanlineSpan>>) {
    render_display_output_with_mode(display, true)
}

fn render_display_output_with_mode(
    display: &DisplayProducerJob,
    require_pixels: bool,
) -> (Option<Vec<u8>>, Option<Vec<crate::display::ScanlineSpan>>) {
    renderer::render_frame_output(
        &display.start_crtc,
        &display.start_ula,
        &display.end_crtc,
        &display.end_ula,
        &display.events,
        &display.start_ram,
        &display.end_ram,
        display.blink_on,
        display.bitmap_screen_len,
        require_pixels,
    )
}

fn render_display_batches(
    display: &DisplayProducerJob,
    max_spans_per_batch: usize,
) -> Vec<crate::display::ScanlineBatch> {
    renderer::render_frame_scanline_batches(
        &display.start_crtc,
        &display.start_ula,
        &display.end_crtc,
        &display.end_ula,
        &display.events,
        &display.start_ram,
        &display.end_ram,
        display.blink_on,
        display.bitmap_screen_len,
        max_spans_per_batch,
    )
}

pub fn produce_display_output(
    display: &DisplayProducerJob,
    incremental_allowed: bool,
    blur_enabled: bool,
    blur_scratch: &mut Vec<[u8; 3]>,
    max_spans_per_batch: usize,
) -> RenderedDisplayOutput {
    let interpretation = display.display_interpretation();

    if incremental_allowed && !blur_enabled {
        let raster_start = Instant::now();
        let scanline_batches = render_display_batches(display, max_spans_per_batch);
        let raster_ms = raster_start.elapsed().as_secs_f32() * 1000.0;
        return RenderedDisplayOutput {
            output: DisplayProducerOutput::ScanlineBatches {
                sequence: display.sequence,
                raster_ms,
                crt_blur_ms: 0.0,
                interpretation,
                batches: scanline_batches,
            },
            raster_ms,
            crt_blur_ms: 0.0,
        };
    }

    let raster_start = Instant::now();
    let (pixels, scanline_spans) = render_display_output(display);
    let raster_ms = raster_start.elapsed().as_secs_f32() * 1000.0;
    let blur_start = Instant::now();
    let mut pixels = pixels;
    if let Some(frame_pixels) = pixels.as_mut().filter(|_| blur_enabled) {
        renderer::apply_crt_blur_with_scratch(
            frame_pixels,
            renderer::SCREEN_WIDTH,
            renderer::SCREEN_HEIGHT,
            blur_scratch,
        );
    }
    let crt_blur_ms = blur_start.elapsed().as_secs_f32() * 1000.0;
    let spans = scanline_spans.map(|spans| {
        if blur_enabled {
            expand_scanline_spans(
                pixels
                    .as_ref()
                    .expect("blurred incremental publish requires frame pixels"),
                &spans,
                renderer::SCREEN_WIDTH,
                renderer::SCREEN_HEIGHT,
                1,
            )
        } else {
            spans
        }
    });

    let output = if let Some(spans) = spans.filter(|_| incremental_allowed) {
        DisplayProducerOutput::ScanlineBatches {
            sequence: display.sequence,
            raster_ms,
            crt_blur_ms,
            interpretation,
            batches: batch_scanline_spans(spans, max_spans_per_batch),
        }
    } else {
        DisplayProducerOutput::Frame(DisplayFrame {
            sequence: display.sequence,
            pixels: pixels
                .expect("full-frame publish requires rendered pixels")
                .into(),
            raster_ms,
            crt_blur_ms,
            interpretation,
        })
    };

    RenderedDisplayOutput {
        output,
        raster_ms,
        crt_blur_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::{DisplayStreamProducer, produce_display_output};
    use crate::crtc::Crtc;
    use crate::display::{DisplayProducerJob, DisplayProducerOutput};
    use crate::video_ula::VideoUla;

    fn mode0_crtc() -> Crtc {
        let mut c = Crtc::new();
        c.write_address(0);
        c.write_data(127);
        c.write_address(2);
        c.write_data(98);
        c.write_address(3);
        c.write_data(0x28);
        c.write_address(4);
        c.write_data(38);
        c.write_address(5);
        c.write_data(0);
        c.write_address(7);
        c.write_data(34);
        c.write_address(1);
        c.write_data(80);
        c.write_address(6);
        c.write_data(32);
        c.write_address(9);
        c.write_data(7);
        c.write_address(12);
        c.write_data(0x06);
        c.write_address(13);
        c.write_data(0x00);
        c
    }

    fn mode0_ula() -> VideoUla {
        let mut u = VideoUla::new();
        u.write_control(0x9C);
        u
    }

    fn simple_producer_job() -> DisplayProducerJob {
        let crtc = mode0_crtc();
        let ula = mode0_ula();
        let mut end_ram = vec![0u8; 0x8000];
        end_ram[0x3000] = 0xFF;
        DisplayProducerJob {
            sequence: 1,
            blink_on: true,
            bitmap_screen_len: 0x4000,
            start_crtc: crtc.clone(),
            start_ula: ula.clone(),
            end_crtc: crtc,
            end_ula: ula,
            events: Vec::new(),
            start_ram: vec![0u8; 0x8000],
            end_ram,
        }
    }

    #[test]
    fn display_batches_use_scanline_batch_event_when_incremental_allowed() {
        let job = simple_producer_job();
        let mut blur_scratch = vec![[0u8; 3]; crate::renderer::SCREEN_WIDTH];

        let rendered = produce_display_output(&job, true, false, &mut blur_scratch, 32);

        assert_eq!(rendered.crt_blur_ms, 0.0);
        assert!(matches!(
            rendered.output,
            DisplayProducerOutput::ScanlineBatches { .. }
        ));
    }

    #[test]
    fn display_batches_use_frame_event_when_incremental_disallowed() {
        let job = simple_producer_job();
        let mut blur_scratch = vec![[0u8; 3]; crate::renderer::SCREEN_WIDTH];

        let rendered = produce_display_output(&job, false, false, &mut blur_scratch, 32);

        assert!(matches!(rendered.output, DisplayProducerOutput::Frame(_)));
    }

    #[test]
    fn stream_producer_bootstraps_with_full_frame_then_goes_incremental() {
        let job = simple_producer_job();
        let mut producer = DisplayStreamProducer::new(32);

        let first = producer.produce(&job, false);
        assert!(
            first
                .batches
                .iter()
                .flat_map(|batch| batch.events().iter())
                .any(|event| matches!(event, crate::display::DisplayStreamEvent::Frame(_)))
        );

        let second = producer.produce(&job, false);
        assert!(
            second
                .batches
                .iter()
                .flat_map(|batch| batch.events().iter())
                .all(|event| !matches!(event, crate::display::DisplayStreamEvent::Frame(_)))
        );
    }

    #[test]
    fn flash_phase_toggle_does_not_force_full_frame_publish() {
        let mut producer = DisplayStreamProducer::new(32);
        let baseline = simple_producer_job();

        let first = producer.produce(&baseline, false);
        assert!(
            first
                .batches
                .iter()
                .flat_map(|batch| batch.events().iter())
                .any(|event| matches!(event, crate::display::DisplayStreamEvent::Frame(_)))
        );

        let mut flash_phase_flip = baseline.clone();
        flash_phase_flip.sequence = 2;
        flash_phase_flip.start_ula.write_control(0x9D);
        flash_phase_flip.end_ula.write_control(0x9D);

        let second = producer.produce(&flash_phase_flip, false);
        assert!(
            second
                .batches
                .iter()
                .flat_map(|batch| batch.events().iter())
                .all(|event| !matches!(event, crate::display::DisplayStreamEvent::Frame(_))),
            "flash phase bit-only ULA changes should not invalidate the full frame surface"
        );
    }
}
