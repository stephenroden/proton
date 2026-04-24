use crate::{crtc, renderer, video_ula};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayInterpretation {
    pub ula_control: u8,
    pub h_displayed: u8,
    pub v_displayed: u8,
    pub scanlines_per_row: u8,
    pub bitmap_screen_len: usize,
}

#[inline]
fn interpretation_ula_control(ula_control: u8) -> u8 {
    // Bit 0 is the flash phase selector and does not change framebuffer
    // geometry. Excluding it keeps display-surface interpretation stable across
    // flash toggles and avoids unnecessary clear/rebuild churn.
    ula_control & 0xFE
}

#[derive(Clone)]
pub struct DisplayProducerJob {
    pub sequence: u64,
    pub blink_on: bool,
    pub bitmap_screen_len: usize,
    pub start_crtc: crtc::Crtc,
    pub start_ula: video_ula::VideoUla,
    pub end_crtc: crtc::Crtc,
    pub end_ula: video_ula::VideoUla,
    pub events: Vec<renderer::VideoEvent>,
    pub start_ram: Vec<u8>,
    pub end_ram: Vec<u8>,
}

impl DisplayProducerJob {
    pub fn from_frame_parts(
        start: &DisplayFrameStart,
        events: Vec<renderer::VideoEvent>,
        end: DisplayFrameEnd,
    ) -> Self {
        Self {
            sequence: start.sequence,
            blink_on: start.blink_on,
            bitmap_screen_len: start.bitmap_screen_len,
            start_crtc: start.crtc.clone(),
            start_ula: start.ula.clone(),
            end_crtc: end.crtc,
            end_ula: end.ula,
            events,
            start_ram: start.ram.clone(),
            end_ram: end.ram,
        }
    }

    pub fn display_interpretation(&self) -> DisplayInterpretation {
        DisplayInterpretation {
            ula_control: interpretation_ula_control(self.end_ula.control),
            h_displayed: self.end_crtc.h_displayed(),
            v_displayed: self.end_crtc.v_displayed(),
            scanlines_per_row: self.end_crtc.scanlines_per_row(),
            bitmap_screen_len: self.bitmap_screen_len,
        }
    }
}

#[derive(Clone)]
pub struct DisplayFrameStart {
    pub sequence: u64,
    pub blink_on: bool,
    pub bitmap_screen_len: usize,
    pub crtc: crtc::Crtc,
    pub ula: video_ula::VideoUla,
    pub ram: Vec<u8>,
}

impl DisplayFrameStart {
    pub fn display_interpretation(&self) -> DisplayInterpretation {
        DisplayInterpretation {
            ula_control: interpretation_ula_control(self.ula.control),
            h_displayed: self.crtc.h_displayed(),
            v_displayed: self.crtc.v_displayed(),
            scanlines_per_row: self.crtc.scanlines_per_row(),
            bitmap_screen_len: self.bitmap_screen_len,
        }
    }
}

#[derive(Clone)]
pub struct DisplayFrameEnd {
    pub crtc: crtc::Crtc,
    pub ula: video_ula::VideoUla,
    pub ram: Vec<u8>,
}

pub struct DisplayFrame {
    pub sequence: u64,
    pub pixels: Arc<[u8]>,
    pub raster_ms: f32,
    pub crt_blur_ms: f32,
    pub interpretation: DisplayInterpretation,
}

#[derive(Clone)]
pub struct DisplaySnapshot {
    pub sequence: u64,
    pub pixels: Arc<[u8]>,
    pub raster_ms: f32,
    pub crt_blur_ms: f32,
    pub interpretation: DisplayInterpretation,
}
