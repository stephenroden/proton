use crate::display::{DisplayFrame, DisplayInterpretation, DisplaySnapshot, ScanlineSpan};

use super::surface::DisplaySurface;

pub struct DisplayPipeline {
    surface: DisplaySurface,
}

impl DisplayPipeline {
    pub fn new() -> Self {
        Self {
            surface: DisplaySurface::new(),
        }
    }

    pub fn publish_frame(&self, frame: DisplayFrame) -> bool {
        self.surface.publish_frame(frame)
    }

    pub fn snapshot(&self) -> Option<DisplaySnapshot> {
        self.surface.snapshot()
    }

    pub fn publish_scanline_spans(
        &self,
        sequence: u64,
        interpretation: DisplayInterpretation,
        spans: Vec<ScanlineSpan>,
        raster_ms: f32,
        crt_blur_ms: f32,
    ) -> bool {
        let mut replaced = false;
        for span in spans {
            replaced = self.surface.publish_scanline_span(
                sequence,
                raster_ms,
                crt_blur_ms,
                interpretation,
                &span,
            );
        }
        replaced
    }

    pub fn clear(&self) {
        self.surface.clear();
    }
}
