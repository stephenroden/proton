use crate::app::assets::{MissingAsset, RequiredAsset};
use crate::app::ui::types::{DEBUG_WINDOW_WIDTH, DebugStats};
use ab_glyph::{Font, FontArc, PxScale, ScaleFont, point};
use image::ImageReader;
use std::io::Cursor;
use std::sync::OnceLock;

const SPLASH_FONT_PATHS: &[&str] = &[
    "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
    "/System/Library/Fonts/Supplemental/Arial.ttf",
];

#[derive(Clone, Copy)]
pub struct StartupRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl StartupRect {
    pub fn contains(self, x: f64, y: f64) -> bool {
        x >= self.x && x <= self.x + self.width && y >= self.y && y <= self.y + self.height
    }
}

#[derive(Clone)]
pub struct StartupAssetPrompt {
    pub required_missing: Vec<MissingAsset>,
    pub optional_downloads: Vec<RequiredAsset>,
    pub optional_checked: Vec<bool>,
    pub error_message: Option<String>,
    pub cursor_pos: Option<(f64, f64)>,
}

impl StartupAssetPrompt {
    pub fn new(
        required_missing: Vec<MissingAsset>,
        optional_downloads: Vec<RequiredAsset>,
    ) -> Self {
        Self {
            optional_checked: vec![true; optional_downloads.len()],
            required_missing,
            optional_downloads,
            error_message: None,
            cursor_pos: None,
        }
    }

    pub fn selected_assets(&self) -> Vec<RequiredAsset> {
        let mut selected = self
            .required_missing
            .iter()
            .map(|missing| missing.required)
            .collect::<Vec<_>>();
        for (index, asset) in self.optional_downloads.iter().copied().enumerate() {
            if self.optional_checked.get(index).copied().unwrap_or(false) {
                selected.push(asset);
            }
        }
        selected
    }

    pub fn checkbox_rect(index: usize) -> StartupRect {
        StartupRect {
            x: 72.0,
            y: 244.0 + index as f64 * 32.0,
            width: 24.0,
            height: 24.0,
        }
    }

    pub fn quit_button_rect() -> StartupRect {
        StartupRect {
            x: 362.0,
            y: 340.0,
            width: 92.0,
            height: 34.0,
        }
    }

    pub fn download_button_rect() -> StartupRect {
        StartupRect {
            x: 468.0,
            y: 340.0,
            width: 112.0,
            height: 34.0,
        }
    }

    pub fn toggle_checkbox_at(&mut self, x: f64, y: f64) -> bool {
        for index in 0..self.optional_downloads.len() {
            if Self::checkbox_rect(index).contains(x, y) {
                if let Some(checked) = self.optional_checked.get_mut(index) {
                    *checked = !*checked;
                }
                return true;
            }
        }
        false
    }
}

pub enum StartupScreen {
    Splash,
    AssetPrompt(StartupAssetPrompt),
    Downloading(StartupAssetPrompt),
}

pub fn build_splash_frame(width: usize, height: usize) -> Vec<u8> {
    let mut frame = vec![0xFF; width * height * 4];
    for pixel in frame.chunks_exact_mut(4) {
        pixel[0] = 0xFF;
        pixel[1] = 0xFF;
        pixel[2] = 0xFF;
        pixel[3] = 0xFF;
    }

    if let Some((logo, logo_width, logo_height)) = splash_logo_rgba() {
        let target_width = width.min(300);
        let scale = target_width as f32 / logo_width as f32;
        let target_height = ((logo_height as f32 * scale).round() as usize).max(1);
        let logo_x = (width.saturating_sub(target_width)) / 2;
        let logo_y = height.saturating_mul(12) / 100;
        blit_scaled_rgba(
            &mut frame,
            width,
            height,
            logo,
            logo_width,
            logo_height,
            logo_x,
            logo_y,
            target_width,
            target_height,
        );
    }

    let title = "Acorn Proton";
    if let Some(title_width) = splash_text_width(title, 34.0) {
        let title_x = (width.saturating_sub(title_width)) / 2;
        let title_y = height.saturating_mul(76) / 100;
        draw_splash_text(
            &mut frame,
            width,
            title_x,
            title_y,
            title,
            [0x22, 0x22, 0x28],
            34.0,
        );
    }

    frame
}

fn splash_logo_rgba() -> Option<(&'static [u8], usize, usize)> {
    static LOGO: OnceLock<Option<(Box<[u8]>, usize, usize)>> = OnceLock::new();
    LOGO.get_or_init(|| {
        let reader = ImageReader::new(Cursor::new(include_bytes!(
            "../../assets/images/proton.png"
        )))
        .with_guessed_format()
        .ok()?;
        let image = reader.decode().ok()?.to_rgba8();
        let width = image.width() as usize;
        let height = image.height() as usize;
        Some((image.into_raw().into_boxed_slice(), width, height))
    })
    .as_ref()
    .map(|(pixels, width, height)| (pixels.as_ref(), *width, *height))
}

fn blit_scaled_rgba(
    frame: &mut [u8],
    frame_width: usize,
    frame_height: usize,
    src: &[u8],
    src_width: usize,
    src_height: usize,
    dest_x: usize,
    dest_y: usize,
    dest_width: usize,
    dest_height: usize,
) {
    if dest_width == 0 || dest_height == 0 {
        return;
    }

    for dy in 0..dest_height {
        let py = dest_y + dy;
        if py >= frame_height {
            break;
        }
        let sy = dy * src_height / dest_height;
        for dx in 0..dest_width {
            let px = dest_x + dx;
            if px >= frame_width {
                break;
            }
            let sx = dx * src_width / dest_width;
            let src_idx = (sy * src_width + sx) * 4;
            let dst_idx = (py * frame_width + px) * 4;
            if src_idx + 3 >= src.len() || dst_idx + 3 >= frame.len() {
                continue;
            }
            let alpha = src[src_idx + 3] as f32 / 255.0;
            let inv_alpha = 1.0 - alpha;
            frame[dst_idx] =
                (src[src_idx] as f32 * alpha + frame[dst_idx] as f32 * inv_alpha) as u8;
            frame[dst_idx + 1] =
                (src[src_idx + 1] as f32 * alpha + frame[dst_idx + 1] as f32 * inv_alpha) as u8;
            frame[dst_idx + 2] =
                (src[src_idx + 2] as f32 * alpha + frame[dst_idx + 2] as f32 * inv_alpha) as u8;
            frame[dst_idx + 3] = 0xFF;
        }
    }
}

fn fill_rect(frame: &mut [u8], width: usize, rect: StartupRect, colour: [u8; 3]) {
    let x0 = rect.x.max(0.0) as usize;
    let y0 = rect.y.max(0.0) as usize;
    let x1 = (rect.x + rect.width).max(0.0) as usize;
    let y1 = (rect.y + rect.height).max(0.0) as usize;
    let height = frame.len() / 4 / width;
    for y in y0.min(height)..y1.min(height) {
        for x in x0.min(width)..x1.min(width) {
            let idx = (y * width + x) * 4;
            frame[idx] = colour[0];
            frame[idx + 1] = colour[1];
            frame[idx + 2] = colour[2];
            frame[idx + 3] = 0xFF;
        }
    }
}

fn stroke_rect(frame: &mut [u8], width: usize, rect: StartupRect, colour: [u8; 3]) {
    fill_rect(
        frame,
        width,
        StartupRect {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: 1.0,
        },
        colour,
    );
    fill_rect(
        frame,
        width,
        StartupRect {
            x: rect.x,
            y: rect.y + rect.height - 1.0,
            width: rect.width,
            height: 1.0,
        },
        colour,
    );
    fill_rect(
        frame,
        width,
        StartupRect {
            x: rect.x,
            y: rect.y,
            width: 1.0,
            height: rect.height,
        },
        colour,
    );
    fill_rect(
        frame,
        width,
        StartupRect {
            x: rect.x + rect.width - 1.0,
            y: rect.y,
            width: 1.0,
            height: rect.height,
        },
        colour,
    );
}

fn draw_checkbox(frame: &mut [u8], width: usize, rect: StartupRect, checked: bool, hovered: bool) {
    let border = if hovered {
        [0x1E, 0x61, 0xC3]
    } else {
        [0x96, 0xA3, 0xB6]
    };
    fill_rect(frame, width, rect, [0xFF, 0xFF, 0xFF]);
    stroke_rect(frame, width, rect, border);
    if checked {
        fill_rect(
            frame,
            width,
            StartupRect {
                x: rect.x + 5.0,
                y: rect.y + 5.0,
                width: rect.width - 10.0,
                height: rect.height - 10.0,
            },
            [0x2E, 0x73, 0xD9],
        );
    }
}

fn draw_button(
    frame: &mut [u8],
    width: usize,
    rect: StartupRect,
    label: &str,
    hovered: bool,
    primary: bool,
) {
    let background = if primary {
        if hovered {
            [0x1E, 0x61, 0xC3]
        } else {
            [0x2E, 0x73, 0xD9]
        }
    } else if hovered {
        [0xE8, 0xEC, 0xF2]
    } else {
        [0xF3, 0xF5, 0xF8]
    };
    let border = if primary {
        [0x1E, 0x61, 0xC3]
    } else {
        [0xC8, 0xD0, 0xDB]
    };
    fill_rect(frame, width, rect, background);
    stroke_rect(frame, width, rect, border);
    let text_colour = if primary {
        [0xFF, 0xFF, 0xFF]
    } else {
        [0x35, 0x3B, 0x45]
    };
    if let Some(label_width) = splash_text_width(label, 16.0) {
        draw_splash_text(
            frame,
            width,
            (rect.x + (rect.width - label_width as f64) / 2.0).max(0.0) as usize,
            (rect.y + 8.0).max(0.0) as usize,
            label,
            text_colour,
            16.0,
        );
    }
}

pub fn build_asset_prompt_frame(
    width: usize,
    height: usize,
    prompt: &StartupAssetPrompt,
) -> Vec<u8> {
    let mut frame = vec![0xFF; width * height * 4];
    for pixel in frame.chunks_exact_mut(4) {
        pixel[0] = 0xF8;
        pixel[1] = 0xF8;
        pixel[2] = 0xFB;
        pixel[3] = 0xFF;
    }

    fill_rect(
        &mut frame,
        width,
        StartupRect {
            x: 36.0,
            y: 28.0,
            width: (width as f64) - 72.0,
            height: (height as f64) - 56.0,
        },
        [0xFF, 0xFF, 0xFF],
    );
    stroke_rect(
        &mut frame,
        width,
        StartupRect {
            x: 36.0,
            y: 28.0,
            width: (width as f64) - 72.0,
            height: (height as f64) - 56.0,
        },
        [0xDF, 0xE5, 0xEC],
    );

    draw_splash_text(
        &mut frame,
        width,
        58,
        50,
        "Proton Needs ROMs and Sample Discs",
        [0x22, 0x2B, 0x36],
        24.0,
    );
    draw_splash_text(
        &mut frame,
        width,
        58,
        86,
        "Required ROMs will be downloaded now. Optional items can be included too.",
        [0x5B, 0x66, 0x74],
        15.0,
    );

    draw_splash_text(
        &mut frame,
        width,
        58,
        126,
        "Required downloads",
        [0x40, 0x47, 0x55],
        16.0,
    );
    let mut y = 152usize;
    for missing in &prompt.required_missing {
        draw_splash_text(
            &mut frame,
            width,
            74,
            y,
            missing.required.display_name,
            [0x22, 0x2B, 0x36],
            17.0,
        );
        y += 28;
    }

    if !prompt.optional_downloads.is_empty() {
        draw_splash_text(
            &mut frame,
            width,
            58,
            220,
            "Optional downloads",
            [0x40, 0x47, 0x55],
            16.0,
        );
        let cursor = prompt.cursor_pos;
        for (index, asset) in prompt.optional_downloads.iter().enumerate() {
            let rect = StartupAssetPrompt::checkbox_rect(index);
            let hovered = cursor.map(|(x, y)| rect.contains(x, y)).unwrap_or(false);
            draw_checkbox(
                &mut frame,
                width,
                rect,
                prompt.optional_checked.get(index).copied().unwrap_or(false),
                hovered,
            );
            draw_splash_text(
                &mut frame,
                width,
                106,
                (rect.y - 1.0).max(0.0) as usize,
                asset.display_name,
                [0x22, 0x2B, 0x36],
                17.0,
            );
        }
    }

    if let Some(error_message) = prompt.error_message.as_ref() {
        draw_splash_text(
            &mut frame,
            width,
            58,
            308,
            error_message,
            [0xB4, 0x23, 0x18],
            14.0,
        );
    }

    let cursor = prompt.cursor_pos;
    let quit_rect = StartupAssetPrompt::quit_button_rect();
    let download_rect = StartupAssetPrompt::download_button_rect();
    draw_button(
        &mut frame,
        width,
        quit_rect,
        "Quit",
        cursor
            .map(|(x, y)| quit_rect.contains(x, y))
            .unwrap_or(false),
        false,
    );
    draw_button(
        &mut frame,
        width,
        download_rect,
        "Download",
        cursor
            .map(|(x, y)| download_rect.contains(x, y))
            .unwrap_or(false),
        true,
    );

    frame
}

pub fn render_debug_window(frame: &mut [u8], stats: DebugStats) {
    for chunk in frame.chunks_exact_mut(4) {
        chunk[0] = 0x10;
        chunk[1] = 0x14;
        chunk[2] = 0x18;
        chunk[3] = 0xFF;
    }

    draw_text(
        frame,
        DEBUG_WINDOW_WIDTH as usize,
        16,
        16,
        &format!("SPEED {:>5.1}%", stats.speed_percent),
        [0xE8, 0xEE, 0xF2],
    );
    draw_text(
        frame,
        DEBUG_WINDOW_WIDTH as usize,
        16,
        34,
        &format!("MHZ   {:>5.2}", stats.effective_mhz),
        [0x9C, 0xE8, 0xAE],
    );
    draw_text(
        frame,
        DEBUG_WINDOW_WIDTH as usize,
        16,
        52,
        &format!("FPS   {:>5.1}", stats.fps),
        [0xF0, 0xD0, 0x8A],
    );
    draw_text(
        frame,
        DEBUG_WINDOW_WIDTH as usize,
        16,
        70,
        &format!("FRAME {:>5.1}MS", stats.frame_ms),
        [0xE8, 0xC0, 0x7A],
    );
    draw_text(
        frame,
        DEBUG_WINDOW_WIDTH as usize,
        16,
        88,
        &format!("VSY  {:>5.1}MS", stats.vsync_align_ms),
        [0xA8, 0xD8, 0xF2],
    );
    draw_text(
        frame,
        DEBUG_WINDOW_WIDTH as usize,
        16,
        106,
        &format!("EMU  {:>5.1}MS", stats.frame_emulation_ms),
        [0xF2, 0xA8, 0xA8],
    );
    draw_text(
        frame,
        DEBUG_WINDOW_WIDTH as usize,
        16,
        124,
        &format!("SNP  {:>5.1}MS", stats.snapshot_ms),
        [0xC8, 0xE0, 0x9A],
    );
    draw_text(
        frame,
        DEBUG_WINDOW_WIDTH as usize,
        16,
        142,
        &format!("RAS  {:>5.1}MS", stats.raster_ms),
        [0xE0, 0xB8, 0xF0],
    );
    draw_text(
        frame,
        DEBUG_WINDOW_WIDTH as usize,
        16,
        160,
        &format!("BLR  {:>5.1}MS", stats.crt_blur_ms),
        [0xB6, 0xCF, 0xFF],
    );
    draw_text(
        frame,
        DEBUG_WINDOW_WIDTH as usize,
        16,
        178,
        &format!("UI   {:>5.1}MS", stats.ui_present_ms),
        [0xE0, 0xB8, 0xF0],
    );
    draw_text(
        frame,
        DEBUG_WINDOW_WIDTH as usize,
        132,
        88,
        &format!("PC    {:04X}", stats.pc),
        [0xD6, 0xB3, 0xFF],
    );
    draw_text(
        frame,
        DEBUG_WINDOW_WIDTH as usize,
        132,
        106,
        &format!("P {:>3}", stats.frames_produced.min(999)),
        [0xC9, 0xF7, 0xC2],
    );
    draw_text(
        frame,
        DEBUG_WINDOW_WIDTH as usize,
        132,
        124,
        &format!("S {:>3}", stats.frames_presented.min(999)),
        [0xF7, 0xD9, 0x9D],
    );
    draw_text(
        frame,
        DEBUG_WINDOW_WIDTH as usize,
        132,
        142,
        &format!("D {:>3}", stats.frames_dropped.min(999)),
        [0xF7, 0xB1, 0xB1],
    );
    draw_text(
        frame,
        DEBUG_WINDOW_WIDTH as usize,
        132,
        160,
        &format!("I {:>3}", stats.ui_idle_redraws.min(999)),
        [0xD7, 0xC7, 0xF5],
    );
}

pub fn clear_main_frame(frame: &mut [u8]) {
    for chunk in frame.chunks_exact_mut(4) {
        chunk[0] = 0x00;
        chunk[1] = 0x00;
        chunk[2] = 0x00;
        chunk[3] = 0xFF;
    }
}

fn draw_text(frame: &mut [u8], width: usize, x: usize, y: usize, text: &str, colour: [u8; 3]) {
    let mut cursor_x = x;
    for ch in text.chars() {
        draw_glyph(frame, width, cursor_x, y, ch, colour);
        cursor_x += 6;
    }
}

fn splash_font() -> Option<&'static FontArc> {
    static FONT: OnceLock<Option<FontArc>> = OnceLock::new();
    FONT.get_or_init(|| {
        SPLASH_FONT_PATHS.iter().find_map(|path| {
            std::fs::read(path)
                .ok()
                .and_then(|bytes| FontArc::try_from_vec(bytes).ok())
        })
    })
    .as_ref()
}

fn splash_text_width(text: &str, px: f32) -> Option<usize> {
    let font = splash_font()?;
    let scale = PxScale::from(px);
    let scaled = font.as_scaled(scale);
    let mut width = 0.0f32;
    for ch in text.chars() {
        width += scaled.h_advance(font.glyph_id(ch));
    }
    Some(width.ceil() as usize)
}

fn draw_splash_text(
    frame: &mut [u8],
    width: usize,
    x: usize,
    y: usize,
    text: &str,
    colour: [u8; 3],
    px: f32,
) {
    let Some(font) = splash_font() else {
        return;
    };

    let scale = PxScale::from(px);
    let scaled = font.as_scaled(scale);
    let baseline_y = y as f32 + scaled.ascent();
    let mut pen_x = x as f32;

    for ch in text.chars() {
        let glyph_id = font.glyph_id(ch);
        let glyph = glyph_id.with_scale_and_position(scale, point(pen_x, baseline_y));
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bounds = outlined.px_bounds();
            outlined.draw(|gx, gy, coverage| {
                let px = bounds.min.x.max(0.0) as usize + gx as usize;
                let py = bounds.min.y.max(0.0) as usize + gy as usize;
                let idx = (py * width + px) * 4;
                if idx + 3 >= frame.len() {
                    return;
                }
                let alpha = coverage.clamp(0.0, 1.0);
                let inv_alpha = 1.0 - alpha;
                frame[idx] = (colour[0] as f32 * alpha + frame[idx] as f32 * inv_alpha) as u8;
                frame[idx + 1] =
                    (colour[1] as f32 * alpha + frame[idx + 1] as f32 * inv_alpha) as u8;
                frame[idx + 2] =
                    (colour[2] as f32 * alpha + frame[idx + 2] as f32 * inv_alpha) as u8;
                frame[idx + 3] = 0xFF;
            });
        }
        pen_x += scaled.h_advance(glyph_id);
    }
}

fn draw_glyph(frame: &mut [u8], width: usize, x: usize, y: usize, ch: char, colour: [u8; 3]) {
    let ch = ch.to_ascii_uppercase();
    let glyph = match ch {
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b00001, 0b00001, 0b11110,
        ],
        '6' => [
            0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b11100,
        ],
        'D' => [
            0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100,
        ],
        'E' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
        ],
        'F' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'A' => [
            0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'C' => [
            0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110,
        ],
        'I' => [
            0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        'M' => [
            0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001,
        ],
        'R' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001,
        ],
        'P' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'S' => [
            0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        'X' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001,
        ],
        '.' => [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100,
        ],
        '%' => [
            0b11001, 0b11010, 0b00100, 0b00100, 0b01000, 0b10110, 0b00110,
        ],
        ' ' => [0, 0, 0, 0, 0, 0, 0],
        _ => [0, 0, 0, 0, 0, 0, 0],
    };

    for (row, bits) in glyph.iter().enumerate() {
        for col in 0..5 {
            if (bits >> (4 - col)) & 1 == 0 {
                continue;
            }
            let px = x + col;
            let py = y + row;
            let idx = (py * width + px) * 4;
            if idx + 3 >= frame.len() {
                continue;
            }
            frame[idx] = colour[0];
            frame[idx + 1] = colour[1];
            frame[idx + 2] = colour[2];
            frame[idx + 3] = 0xFF;
        }
    }
}
