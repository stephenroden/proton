use crate::display::{DisplayFrame, DisplayInterpretation, DisplaySnapshot, ScanlineSpan};
use crate::renderer;
use std::sync::Mutex;

struct DisplayState {
    frame: Option<DisplaySnapshot>,
    previous_frame_available: bool,
}

pub(crate) struct DisplaySurface {
    state: Mutex<DisplayState>,
}

impl DisplaySurface {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(DisplayState {
                frame: None,
                previous_frame_available: false,
            }),
        }
    }

    pub(crate) fn publish_frame(&self, frame: DisplayFrame) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };

        let replaced = state.previous_frame_available;
        state.previous_frame_available = true;
        state.frame = Some(DisplaySnapshot {
            sequence: frame.sequence,
            pixels: frame.pixels,
            raster_ms: frame.raster_ms,
            crt_blur_ms: frame.crt_blur_ms,
            interpretation: frame.interpretation,
        });
        replaced
    }

    pub(crate) fn snapshot(&self) -> Option<DisplaySnapshot> {
        self.state.lock().ok()?.frame.clone()
    }

    pub(crate) fn publish_scanline_span(
        &self,
        sequence: u64,
        raster_ms: f32,
        crt_blur_ms: f32,
        interpretation: DisplayInterpretation,
        span: &ScanlineSpan,
    ) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };

        if let Some(frame) = state.frame.as_ref() {
            if frame.interpretation != interpretation {
                state.frame = None;
                state.previous_frame_available = false;
                return false;
            }
        }

        let mut pixels = state
            .frame
            .as_ref()
            .map(|frame| frame.pixels.as_ref().to_vec())
            .unwrap_or_else(|| vec![0; renderer::SCREEN_WIDTH * renderer::SCREEN_HEIGHT * 4]);

        apply_scanline_span(&mut pixels, span);

        let replaced = state.previous_frame_available;
        state.previous_frame_available = true;
        state.frame = Some(DisplaySnapshot {
            sequence,
            pixels: pixels.into(),
            raster_ms,
            crt_blur_ms,
            interpretation,
        });
        replaced
    }

    pub(crate) fn clear(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.frame = None;
            state.previous_frame_available = false;
        }
    }
}

fn apply_scanline_span(frame_pixels: &mut [u8], span: &ScanlineSpan) {
    if span.y >= renderer::SCREEN_HEIGHT || span.width == 0 {
        return;
    }

    let available_width = renderer::SCREEN_WIDTH.saturating_sub(span.x);
    let copy_width = span.width.min(available_width);
    let copy_bytes = copy_width.saturating_mul(4).min(span.pixels.len());
    if copy_bytes == 0 {
        return;
    }

    let row_start = span.y * renderer::SCREEN_WIDTH * 4;
    let dest_start = row_start + span.x * 4;
    let dest_end = dest_start + copy_bytes;
    if dest_end > frame_pixels.len() {
        return;
    }

    frame_pixels[dest_start..dest_end].copy_from_slice(&span.pixels[..copy_bytes]);
}

#[cfg(test)]
mod tests {
    use super::DisplaySurface;
    use crate::display::{DisplayFrame, DisplayInterpretation, ScanlineSpan};
    use std::sync::Arc;

    fn test_interpretation(ula_control: u8) -> DisplayInterpretation {
        DisplayInterpretation {
            ula_control,
            h_displayed: 80,
            v_displayed: 25,
            scanlines_per_row: 8,
            bitmap_screen_len: 0x4000,
        }
    }

    #[test]
    fn display_surface_keeps_latest_frame() {
        let surface = DisplaySurface::new();

        assert!(!surface.publish_frame(DisplayFrame {
            sequence: 1,
            pixels: Arc::<[u8]>::from(vec![1, 2, 3, 4]),
            raster_ms: 1.0,
            crt_blur_ms: 0.5,
            interpretation: test_interpretation(0x9C),
        }));
        assert!(surface.publish_frame(DisplayFrame {
            sequence: 2,
            pixels: Arc::<[u8]>::from(vec![5, 6, 7, 8]),
            raster_ms: 2.0,
            crt_blur_ms: 1.0,
            interpretation: test_interpretation(0x9C),
        }));

        let snapshot = surface.snapshot().expect("latest frame should exist");
        assert_eq!(snapshot.sequence, 2);
        assert_eq!(snapshot.pixels.as_ref(), &[5, 6, 7, 8]);
    }

    #[test]
    fn display_surface_applies_scanline_spans_to_existing_frame() {
        let surface = DisplaySurface::new();
        let base_pixels =
            vec![0u8; crate::renderer::SCREEN_WIDTH * crate::renderer::SCREEN_HEIGHT * 4];
        surface.publish_frame(DisplayFrame {
            sequence: 1,
            pixels: base_pixels.into(),
            raster_ms: 0.0,
            crt_blur_ms: 0.0,
            interpretation: test_interpretation(0x9C),
        });

        let span = ScanlineSpan {
            x: 2,
            y: 3,
            width: 2,
            pixels: Arc::<[u8]>::from(vec![0x10, 0x20, 0x30, 0xFF, 0x40, 0x50, 0x60, 0xFF]),
        };
        surface.publish_scanline_span(2, 1.0, 0.5, test_interpretation(0x9C), &span);

        let snapshot = surface.snapshot().expect("updated frame should exist");
        let row_start = (3 * crate::renderer::SCREEN_WIDTH + 2) * 4;
        assert_eq!(
            &snapshot.pixels[row_start..row_start + 8],
            &[0x10, 0x20, 0x30, 0xFF, 0x40, 0x50, 0x60, 0xFF]
        );
    }

    #[test]
    fn display_surface_rejects_mismatched_scanline_interpretation() {
        let surface = DisplaySurface::new();
        let base_pixels =
            vec![0u8; crate::renderer::SCREEN_WIDTH * crate::renderer::SCREEN_HEIGHT * 4];
        surface.publish_frame(DisplayFrame {
            sequence: 1,
            pixels: base_pixels.into(),
            raster_ms: 0.0,
            crt_blur_ms: 0.0,
            interpretation: test_interpretation(0x4B),
        });

        let span = ScanlineSpan {
            x: 0,
            y: 0,
            width: 1,
            pixels: Arc::<[u8]>::from(vec![0x10, 0x20, 0x30, 0xFF]),
        };

        assert!(!surface.publish_scanline_span(2, 1.0, 0.5, test_interpretation(0x9C), &span,));
        assert!(surface.snapshot().is_none());
    }
}
