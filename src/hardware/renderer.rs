use crate::crtc::Crtc;
use crate::display::{ScanlineBatch, ScanlineSpan, batch_scanline_spans, frame_to_scanline_spans};
use crate::teletext;
use crate::video_ula::VideoUla;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoEventKind {
    CrtcAddress,
    CrtcData,
    UlaControl,
    UlaPalette,
    Ic32,
    UserViaT1Write,
    UserViaT1Timeout,
    RamWrite,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoEvent {
    pub cycle: u32,
    pub kind: VideoEventKind,
    pub addr: u16,
    pub val: u8,
}

/// Returns true if the cursor should be visible given its mode and the current blink phase.
fn cursor_visible(mode: u8, blink_on: bool) -> bool {
    match mode {
        0 => true,     // steady
        1 => false,    // always off
        _ => blink_on, // 2 = fast blink, 3 = slow blink
    }
}

/// Draw the hardware cursor in bitmap modes.
fn draw_cursor_bitmap(crtc: &Crtc, ula: &VideoUla, blink_on: bool, pixels: &mut [u8]) {
    if !cursor_visible(crtc.cursor_mode(), blink_on) {
        return;
    }

    let h_chars = crtc.h_displayed() as usize;
    let v_chars = crtc.v_displayed() as usize;
    let scanlines = (crtc.scanlines_per_row() as usize).max(1);
    let ppb = ula.pixels_per_byte() as usize;
    if h_chars == 0 || v_chars == 0 {
        return;
    }

    // Character-address offset of cursor from screen start (14-bit wrap)
    let char_offset = crtc.cursor_pos().wrapping_sub(crtc.screen_start()) as usize & 0x3FFF;
    let cur_row = char_offset / h_chars;
    let cur_col = char_offset % h_chars;
    if cur_row >= v_chars {
        return;
    }

    let pixel_width = h_chars * ppb;
    let active_lines = v_chars * scanlines;

    let start_scan = crtc.cursor_start_line() as usize;
    let end_scan = crtc.cursor_end_line() as usize;

    for scan in start_scan..=end_scan {
        if scan >= scanlines {
            break;
        }
        let y_src = cur_row * scanlines + scan;
        let y0 = y_src * SCREEN_HEIGHT / active_lines.max(1);
        let y1 = ((y_src + 1) * SCREEN_HEIGHT / active_lines.max(1)).max(y0 + 1);
        for p in 0..ppb {
            let src_x = cur_col * ppb + p;
            let x0 = src_x * SCREEN_WIDTH / pixel_width.max(1);
            let x1 = ((src_x + 1) * SCREEN_WIDTH / pixel_width.max(1)).max(x0 + 1);
            for y in y0..y1.min(SCREEN_HEIGHT) {
                for x in x0..x1.min(SCREEN_WIDTH) {
                    let idx = (y * SCREEN_WIDTH + x) * 4;
                    if idx + 3 < pixels.len() {
                        pixels[idx] = 0xFF;
                        pixels[idx + 1] = 0xFF;
                        pixels[idx + 2] = 0xFF;
                        pixels[idx + 3] = 0xFF;
                    }
                }
            }
        }
    }
}

/// Draw the hardware cursor in Mode 7 (teletext).
///
/// The teletext cursor follows the CRTC cursor start/end scanlines and inverts
/// the cell pixels on those rows rather than painting a synthetic white bar.
fn draw_cursor_teletext(crtc: &Crtc, _screen_offset: usize, blink_on: bool, pixels: &mut [u8]) {
    use teletext::{CELL_H, CELL_W, COLS, ROWS};
    if !cursor_visible(crtc.cursor_mode(), blink_on) {
        return;
    }

    let offset = crtc.cursor_pos().wrapping_sub(crtc.screen_start()) as usize & 0x3FF;
    let cur_col = offset % COLS;
    let cur_row = offset / COLS;
    if cur_row >= ROWS {
        return;
    }

    let stored_rows = (CELL_H / 2).max(1);
    let start_scan = (crtc.cursor_start_line() as usize).min(stored_rows - 1);
    let end_scan = (crtc.cursor_end_line() as usize)
        .min(stored_rows - 1)
        .max(start_scan);
    let logical_width = COLS * CELL_W;
    let logical_x0 = cur_col * CELL_W;
    let logical_x1 = logical_x0 + CELL_W;
    let x0 = logical_x0 * SCREEN_WIDTH / logical_width.max(1);
    let y0 = cur_row * CELL_H + start_scan * 2;
    let x1 = (logical_x1 * SCREEN_WIDTH / logical_width.max(1))
        .max(x0 + 1)
        .min(SCREEN_WIDTH);
    let y1 = (cur_row * CELL_H + ((end_scan + 1) * 2)).min(SCREEN_HEIGHT);

    for y in y0..y1 {
        for x in x0..x1 {
            let idx = (y * SCREEN_WIDTH + x) * 4;
            if idx + 3 < pixels.len() {
                pixels[idx] ^= 0xFF;
                pixels[idx + 1] ^= 0xFF;
                pixels[idx + 2] ^= 0xFF;
                pixels[idx + 3] = 0xFF;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crtc::Crtc;
    use crate::via::Via;
    use crate::video_ula::VideoUla;

    // -----------------------------------------------------------------
    // Helpers
    // -----------------------------------------------------------------

    /// CRTC programmed with Mode 0 values (80×32 chars, 8 scan lines).
    /// screen_start() = 0x0600 → RAM base = 0x0600 << 3 = 0x3000.
    fn mode0_crtc() -> Crtc {
        let mut c = Crtc::new();
        c.write_address(0);
        c.write_data(127); // H_TOTAL
        c.write_address(2);
        c.write_data(98); // HSYNC_POS
        c.write_address(3);
        c.write_data(0x28); // Sync widths
        c.write_address(4);
        c.write_data(38); // V_TOTAL
        c.write_address(5);
        c.write_data(0); // V_TOTAL_ADJ
        c.write_address(7);
        c.write_data(34); // VSYNC_POS
        c.write_address(1);
        c.write_data(80); // H_DISPLAYED
        c.write_address(6);
        c.write_data(32); // V_DISPLAYED
        c.write_address(9);
        c.write_data(7); // MAX_SCANLINE (= 8 scan lines)
        c.write_address(12);
        c.write_data(0x06); // START_HIGH
        c.write_address(13);
        c.write_data(0x00); // START_LOW
        c.reset_timing();
        c
    }

    /// VideoUla set to Mode 0 (control=0x9C, 8ppb / 1bpp).
    ///
    /// In 1bpp modes, the ULA uses palette entries 0..7 for colour 0 and 8..15
    /// for colour 1, depending on pixel phase within the byte.
    fn mode0_ula() -> VideoUla {
        let mut u = VideoUla::new();
        u.write_control(0x9C);
        for logical in 0x0..=0x7 {
            u.write_palette((logical << 4) | 0x07);
        }
        for logical in 0x8..=0xF {
            u.write_palette(logical << 4);
        }
        u
    }

    fn rgb_at(pixels: &[u8], x: usize, y: usize) -> [u8; 3] {
        let idx = (y * SCREEN_WIDTH + x) * 4;
        [pixels[idx], pixels[idx + 1], pixels[idx + 2]]
    }

    fn mid_visible_display_cycle(crtc: &Crtc, ula: &VideoUla) -> u32 {
        let crtc_2mhz = ula.crtc_2mhz();
        let frame_cycles = crtc.cpu_cycles_per_frame_with_clock(crtc_2mhz).max(1);
        let display_phase_offset =
            frame_cycles.saturating_sub(crtc.vsync_cycle_with_clock(crtc_2mhz).min(frame_cycles));
        let visible_cycles = crtc.v_displayed() as u32
            * crtc.scanlines_per_row() as u32
            * crtc.cpu_cycles_per_scanline_with_clock(crtc_2mhz);
        display_phase_offset
            .saturating_add(visible_cycles / 2)
            .wrapping_rem(frame_cycles)
    }

    // -----------------------------------------------------------------
    // Mode 0 ULA sanity
    // -----------------------------------------------------------------

    #[test]
    fn mode0_ula_control() {
        let u = mode0_ula();
        assert!(
            !u.is_teletext(),
            "Mode 0 should not be teletext (control=0x9C)"
        );
        assert_eq!(u.pixels_per_byte(), 8, "Mode 0 should be 8ppb (1bpp)");
    }

    // -----------------------------------------------------------------
    // Address formula: first character cell at RAM 0x3000
    // -----------------------------------------------------------------

    #[test]
    fn mode0_first_char_address_is_0x3000() {
        let crtc = mode0_crtc();
        let ula = mode0_ula();

        // Write 0xFF only to address 0x3000 (first char, scan 0).
        let mut ram = vec![0u8; 0x8000];
        ram[0x3000] = 0xFF;

        let mut pixels = vec![0u8; SCREEN_WIDTH * SCREEN_HEIGHT * 4];
        render(&crtc, &ula, &ram, &mut pixels, true, 0x4000);

        // Top-left pixel should be white (first byte = 0xFF = all pixels on)
        assert_eq!(
            rgb_at(&pixels, 0, 0),
            [255, 255, 255],
            "Top-left pixel should be white when RAM[0x3000]=0xFF"
        );
        // Pixel 8 (second character, col=1) should be black (RAM[0x3008]=0x00)
        assert_eq!(
            rgb_at(&pixels, 8, 0),
            [0, 0, 0],
            "Second character (pixel x=8) should be black"
        );
    }

    #[test]
    fn bitmap_wrap_translation_matches_bbc_hardware_layout() {
        // MA=0x1000 → addr=0x8000 before subtraction
        let crtc = mode0_crtc();

        // C1=0 C0=0 → screenlen=0x4000 → 0x8000-0x4000=0x4000 (Mode 3)
        assert_eq!(bitmap_byte_addr(&crtc, 0x4000, 0x1000, 0), 0x4000);
        // C1=0 C0=1 → screenlen=0x2000 → 0x8000-0x2000=0x6000 (Mode 6)
        assert_eq!(bitmap_byte_addr(&crtc, 0x2000, 0x1000, 0), 0x6000);
        // C1=1 C0=0 → screenlen=0x5000 → 0x8000-0x5000=0x3000 (Mode 0/1/2)
        assert_eq!(bitmap_byte_addr(&crtc, 0x5000, 0x1000, 0), 0x3000);
        // C1=1 C0=1 → screenlen=0x2800 → 0x8000-0x2800=0x5800 (Mode 4/5)
        assert_eq!(bitmap_byte_addr(&crtc, 0x2800, 0x1000, 0), 0x5800);

        // Non-wrapping cases: MA=0x0B00 (Mode 5 screen start) → RAM 0x5800
        assert_eq!(bitmap_byte_addr(&crtc, 0x2800, 0x0B00, 0), 0x5800);
        // MA=0x0600 (Mode 0/1/2 screen start) → RAM 0x3000
        assert_eq!(bitmap_byte_addr(&crtc, 0x5000, 0x0600, 0), 0x3000);
        // MA=0x0C00 (Mode 6 screen start) → RAM 0x6000
        assert_eq!(bitmap_byte_addr(&crtc, 0x2000, 0x0C00, 0), 0x6000);
        // Sentinel: MA=0x0FF0 → RAM 0x7F80 (screen_start for hw-scrolled Mode 5/6)
        assert_eq!(bitmap_byte_addr(&crtc, 0x2000, 0x0FF0, 0), 0x7F80);
    }

    // -----------------------------------------------------------------
    // Full white screen in Mode 0
    // -----------------------------------------------------------------

    #[test]
    fn mode0_full_white_screen() {
        let crtc = mode0_crtc();
        let ula = mode0_ula();

        let mut ram = vec![0u8; 0x8000];
        for b in &mut ram[0x3000..] {
            *b = 0xFF;
        }

        let mut pixels = vec![0u8; SCREEN_WIDTH * SCREEN_HEIGHT * 4];
        render(&crtc, &ula, &ram, &mut pixels, true, 0x4000);

        // Every pixel should be white
        let non_white = pixels
            .chunks_exact(4)
            .filter(|p| p[0] != 255 || p[1] != 255 || p[2] != 255)
            .count();
        assert_eq!(non_white, 0, "{} pixels were not white", non_white);
    }

    // -----------------------------------------------------------------
    // Mode 1 (2bpp, 4ppb) address: screen at 0x3000 with control=0xD8
    // -----------------------------------------------------------------

    #[test]
    fn mode1_first_char_address_is_0x3000() {
        let mut crtc = Crtc::new();
        crtc.write_address(1);
        crtc.write_data(80);
        crtc.write_address(6);
        crtc.write_data(32);
        crtc.write_address(9);
        crtc.write_data(7);
        crtc.write_address(12);
        crtc.write_data(0x06);
        crtc.write_address(13);
        crtc.write_data(0x00);

        let mut ula = VideoUla::new();
        ula.write_control(0xD8); // Mode 1: bits[6:5]=0b10 → 4ppb
        for logical in [0x0u8, 0x1, 0x4, 0x5] {
            ula.write_palette((logical << 4) | 0x07);
        }
        for logical in [0x2u8, 0x3, 0x6, 0x7, 0x8, 0x9, 0xC, 0xD, 0xA, 0xB, 0xE, 0xF] {
            ula.write_palette((logical << 4) | 0x07);
        }

        assert_eq!(ula.pixels_per_byte(), 4, "Mode 1 should be 4ppb");

        let mut ram = vec![0u8; 0x8000];
        // 0xAA = 1010 1010. In 2bpp: pixel 0 = bits(7,3) = (1,0) = 2, pixel 1 = bits(6,2) = (0,0) = 0
        // 0xFF: pixel 0 = bits(7,3) = (1,1) = 3, pixel 1 = bits(6,2) = (1,1) = 3
        ram[0x3000] = 0xFF; // scan line 0 of first char: all colour-3 pixels

        let mut pixels = vec![0u8; SCREEN_WIDTH * SCREEN_HEIGHT * 4];
        render(&crtc, &ula, &ram, &mut pixels, true, 0x4000);

        // Set all phase variants of colour 3 to white so 0xFF renders white.
        let mut ula2 = VideoUla::new();
        ula2.write_control(0xD8);
        for logical in [0x0u8, 0x1, 0x4, 0x5] {
            ula2.write_palette((logical << 4) | 0x07);
        }
        for logical in [0xA_u8, 0xB, 0xE, 0xF] {
            ula2.write_palette(logical << 4);
        }

        let mut pixels2 = vec![0u8; SCREEN_WIDTH * SCREEN_HEIGHT * 4];
        render(&crtc, &ula2, &ram, &mut pixels2, true, 0x4000);

        assert_eq!(
            rgb_at(&pixels2, 0, 0),
            [255, 255, 255],
            "Mode 1 top-left pixel should be white when RAM[0x3000]=0xFF and palette[3]=white"
        );
    }

    #[test]
    fn mid_frame_palette_change_only_affects_lower_screen() {
        let crtc = mode0_crtc();
        let mut ula = mode0_ula();
        for logical in 0x8..=0xF {
            ula.write_palette((logical << 4) | 0x07);
        }

        let mut ram = vec![0u8; 0x8000];
        for b in &mut ram[0x3000..] {
            *b = 0xFF;
        }

        let mut events = Vec::new();
        let event_cycle = mid_visible_display_cycle(&crtc, &ula);
        for logical in 0x8u8..=0xFu8 {
            events.push(VideoEvent {
                cycle: event_cycle,
                kind: VideoEventKind::UlaPalette,
                addr: 0,
                val: logical << 4, // logical n -> physical 7 (white)
            });
        }

        let mut pixels = vec![0u8; SCREEN_WIDTH * SCREEN_HEIGHT * 4];
        render_with_video_events(&crtc, &ula, &events, &ram, &mut pixels, true, 0x4000);

        assert_eq!(rgb_at(&pixels, 10, SCREEN_HEIGHT / 4), [0, 0, 0]);
        assert_eq!(rgb_at(&pixels, 10, SCREEN_HEIGHT * 5 / 6), [255, 255, 255]);
    }

    #[test]
    fn cycle_zero_palette_change_affects_top_of_frame() {
        let crtc = mode0_crtc();
        let mut ula = mode0_ula();
        for logical in 0x8..=0xF {
            ula.write_palette((logical << 4) | 0x07);
        }

        let mut ram = vec![0u8; 0x8000];
        for b in &mut ram[0x3000..] {
            *b = 0xFF;
        }

        let events: Vec<_> = (0x8u8..=0xFu8)
            .map(|logical| VideoEvent {
                cycle: 0,
                kind: VideoEventKind::UlaPalette,
                addr: 0,
                val: logical << 4,
            })
            .collect();

        let mut pixels = vec![0u8; SCREEN_WIDTH * SCREEN_HEIGHT * 4];
        render_with_video_events(&crtc, &ula, &events, &ram, &mut pixels, true, 0x4000);

        assert_eq!(rgb_at(&pixels, 10, 10), [255, 255, 255]);
    }

    #[test]
    fn render_frame_cycle_zero_palette_change_affects_top_of_frame() {
        let crtc = mode0_crtc();
        let mut start_ula = mode0_ula();
        for logical in 0x8..=0xF {
            start_ula.write_palette((logical << 4) | 0x07);
        }

        let mut end_ula = start_ula.clone();
        let events: Vec<_> = (0x8u8..=0xFu8)
            .map(|logical| VideoEvent {
                cycle: 0,
                kind: VideoEventKind::UlaPalette,
                addr: 0,
                val: logical << 4,
            })
            .collect();
        for event in &events {
            end_ula.write_palette(event.val);
        }

        let mut ram = vec![0u8; 0x8000];
        for b in &mut ram[0x3000..] {
            *b = 0xFF;
        }

        let mut pixels = vec![0u8; SCREEN_WIDTH * SCREEN_HEIGHT * 4];
        render_frame(
            &crtc,
            &start_ula,
            &crtc,
            &end_ula,
            &events,
            &ram,
            &ram,
            &mut pixels,
            true,
            0x4000,
        );

        assert_eq!(rgb_at(&pixels, 10, 10), [255, 255, 255]);
    }

    #[test]
    fn segmented_slot_render_matches_whole_slot_render() {
        let geometry = ActiveBitmapGeometry {
            col: 0,
            h_chars: 1,
            y0: 0,
            y1: 1,
        };
        let mut ula = VideoUla::new();
        ula.write_control(0xC4);
        for logical in 0u8..=15 {
            ula.write_palette((logical << 4) | (logical & 0x07));
        }
        let fetched = ActiveBitmapSlot::new(
            0x6F,
            0x6F,
            geometry.col,
            geometry.h_chars,
            0,
            0,
            0,
            geometry.y0,
            geometry.y1,
            true,
            0,
            0,
            &ula,
        );

        let mut whole = vec![0u8; SCREEN_WIDTH * SCREEN_HEIGHT * 4];
        let mut split = vec![0u8; SCREEN_WIDTH * SCREEN_HEIGHT * 4];

        render_bitmap_slot_span(&fetched, &ula, 0, fetched.dots_per_char, &mut whole);
        render_bitmap_slot_span(&fetched, &ula, 0, 2, &mut split);
        render_bitmap_slot_span(&fetched, &ula, 2, fetched.dots_per_char, &mut split);

        assert_eq!(
            whole, split,
            "split slot rendering must preserve shift position"
        );
    }

    #[test]
    fn first_visible_slot_does_not_inherit_shift_state_from_border() {
        let mut ula = VideoUla::new();
        ula.write_control(0xC4);

        let hidden = ActiveBitmapSlot::new(0x55, 0x55, 79, 80, 0, 0, 0, 0, 1, false, 0, 0, &ula);
        let visible = ActiveBitmapSlot::new(0xAA, 0xAA, 0, 80, 0, 0, 0, 0, 1, true, 0, 0, &ula);

        let entry = next_bitmap_entry_shiftreg(Some(&hidden), &visible, &ula);
        assert_eq!(
            entry, visible.loaded_byte,
            "first visible slot should start from its own loaded byte, not border carry-over"
        );
    }

    #[test]
    fn consecutive_visible_slots_keep_shift_state() {
        let mut ula = VideoUla::new();
        ula.write_control(0xC4);

        let first = ActiveBitmapSlot::new(0x3C, 0x3C, 0, 80, 0, 0, 0, 0, 1, true, 0, 0, &ula);
        let second = ActiveBitmapSlot::new(0xF0, 0xF0, 1, 80, 0, 0, 0, 0, 1, true, 0, 0, &ula);

        let entry = next_bitmap_entry_shiftreg(Some(&first), &second, &ula);
        assert_eq!(
            entry,
            first.end_shiftreg(&ula),
            "adjacent visible slots on the same source line should preserve shift state"
        );
    }

    #[test]
    fn mid_frame_ram_write_only_affects_later_scanlines() {
        let crtc = mode0_crtc();
        let mut ula = mode0_ula();
        for logical in 0x8..=0xF {
            ula.write_palette(logical << 4);
        }

        let ram = vec![0u8; 0x8000];
        let lower_y = SCREEN_HEIGHT * 3 / 4;
        let active_lines = crtc.v_displayed() as usize * crtc.scanlines_per_row() as usize;
        let y_src = lower_y * active_lines / SCREEN_HEIGHT;
        let row = y_src / crtc.scanlines_per_row() as usize;
        let addr = 0x3000 + row * crtc.h_displayed() as usize * 8;
        let events = vec![VideoEvent {
            cycle: mid_visible_display_cycle(&crtc, &ula),
            kind: VideoEventKind::RamWrite,
            addr: addr as u16,
            val: 0xFF,
        }];

        let mut pixels = vec![0u8; SCREEN_WIDTH * SCREEN_HEIGHT * 4];
        render_with_video_events(&crtc, &ula, &events, &ram, &mut pixels, true, 0x4000);

        assert_eq!(rgb_at(&pixels, 1, SCREEN_HEIGHT / 4), [0, 0, 0]);
        assert_eq!(rgb_at(&pixels, 1, lower_y), [255, 255, 255]);
    }

    #[test]
    fn render_frame_output_emits_scanline_spans_for_live_bitmap_changes() {
        let crtc = mode0_crtc();
        let mut ula = mode0_ula();
        for logical in 0x8..=0xF {
            ula.write_palette(logical << 4);
        }

        let ram = vec![0u8; 0x8000];
        let lower_y = SCREEN_HEIGHT * 3 / 4;
        let active_lines = crtc.v_displayed() as usize * crtc.scanlines_per_row() as usize;
        let y_src = lower_y * active_lines / SCREEN_HEIGHT;
        let row = y_src / crtc.scanlines_per_row() as usize;
        let addr = 0x3000 + row * crtc.h_displayed() as usize * 8;
        let events = vec![VideoEvent {
            cycle: mid_visible_display_cycle(&crtc, &ula),
            kind: VideoEventKind::RamWrite,
            addr: addr as u16,
            val: 0xFF,
        }];

        let (pixels, spans) = render_frame_output(
            &crtc, &ula, &crtc, &ula, &events, &ram, &ram, true, 0x4000, true,
        );

        let pixels = pixels.expect("live render output should include pixels when requested");
        assert_eq!(rgb_at(&pixels, 1, lower_y), [255, 255, 255]);
        let spans = spans.expect("live renderer should emit spans");
        assert!(
            spans.iter().any(|span| span.y == lower_y),
            "expected a scanline span covering the changed lower line"
        );
    }

    #[test]
    fn render_frame_output_emits_full_width_spans_for_fast_path() {
        let crtc = mode0_crtc();
        let ula = mode0_ula();
        let mut ram = vec![0u8; 0x8000];
        ram[0x3000] = 0xFF;

        let (pixels, spans) = render_frame_output(
            &crtc,
            &ula,
            &crtc,
            &ula,
            &[],
            &ram,
            &ram,
            true,
            0x4000,
            true,
        );

        let pixels = pixels.expect("fast render output should include pixels when requested");
        assert_eq!(rgb_at(&pixels, 0, 0), [255, 255, 255]);
        let spans = spans.expect("fast path should emit spans");
        assert_eq!(spans.len(), SCREEN_HEIGHT);
        assert_eq!(spans[0].x, 0);
        assert_eq!(spans[0].width, SCREEN_WIDTH);
        assert_eq!(spans[0].pixels.len(), SCREEN_WIDTH * 4);
    }

    #[test]
    fn render_frame_output_can_skip_pixels_for_live_incremental_path() {
        let crtc = mode0_crtc();
        let mut ula = mode0_ula();
        for logical in 0x8..=0xF {
            ula.write_palette(logical << 4);
        }

        let ram = vec![0u8; 0x8000];
        let lower_y = SCREEN_HEIGHT * 3 / 4;
        let active_lines = crtc.v_displayed() as usize * crtc.scanlines_per_row() as usize;
        let y_src = lower_y * active_lines / SCREEN_HEIGHT;
        let row = y_src / crtc.scanlines_per_row() as usize;
        let addr = 0x3000 + row * crtc.h_displayed() as usize * 8;
        let events = vec![VideoEvent {
            cycle: mid_visible_display_cycle(&crtc, &ula),
            kind: VideoEventKind::RamWrite,
            addr: addr as u16,
            val: 0xFF,
        }];

        let (pixels, spans) = render_frame_output(
            &crtc, &ula, &crtc, &ula, &events, &ram, &ram, true, 0x4000, false,
        );

        assert!(
            pixels.is_none(),
            "incremental live path should skip frame pixels"
        );
        let spans = spans.expect("live renderer should emit spans");
        assert!(
            spans.iter().any(|span| span.y == lower_y),
            "expected a scanline span covering the changed lower line"
        );
    }

    #[test]
    fn render_frame_output_can_skip_pixels_for_fast_bitmap_path() {
        let crtc = mode0_crtc();
        let ula = mode0_ula();
        let mut ram = vec![0u8; 0x8000];
        ram[0x3000] = 0xFF;

        let (pixels, spans) = render_frame_output(
            &crtc,
            &ula,
            &crtc,
            &ula,
            &[],
            &ram,
            &ram,
            true,
            0x4000,
            false,
        );

        assert!(
            pixels.is_none(),
            "fast bitmap path should skip frame pixels"
        );
        let spans = spans.expect("fast bitmap path should emit spans");
        assert_eq!(spans.len(), SCREEN_HEIGHT);
        assert_eq!(spans[0].x, 0);
        assert_eq!(spans[0].width, SCREEN_WIDTH);
        assert_eq!(&spans[0].pixels[0..3], &[0xFF, 0xFF, 0xFF]);
    }

    #[test]
    fn render_frame_scanline_batches_split_fast_bitmap_output() {
        let crtc = mode0_crtc();
        let ula = mode0_ula();
        let mut ram = vec![0u8; 0x8000];
        ram[0x3000] = 0xFF;

        let batches = render_frame_scanline_batches(
            &crtc,
            &ula,
            &crtc,
            &ula,
            &[],
            &ram,
            &ram,
            true,
            0x4000,
            32,
        );

        assert!(batches.len() > 1);
        assert_eq!(batches[0].spans().len(), 32);
        assert_eq!(batches[0].spans()[0].y, 0);
        let last_batch = batches.last().expect("scanline batches should exist");
        assert_eq!(
            last_batch
                .spans()
                .last()
                .expect("last batch should have spans")
                .y,
            SCREEN_HEIGHT - 1
        );
    }

    #[test]
    fn render_frame_scanline_batches_emit_live_dirty_rows() {
        let crtc = mode0_crtc();
        let mut ula = mode0_ula();
        for logical in 0x8..=0xF {
            ula.write_palette(logical << 4);
        }

        let ram = vec![0u8; 0x8000];
        let upper_y = SCREEN_HEIGHT / 4;
        let lower_y = SCREEN_HEIGHT * 3 / 4;
        let active_lines = crtc.v_displayed() as usize * crtc.scanlines_per_row() as usize;
        let upper_y_src = upper_y * active_lines / SCREEN_HEIGHT;
        let lower_y_src = lower_y * active_lines / SCREEN_HEIGHT;
        let upper_row = upper_y_src / crtc.scanlines_per_row() as usize;
        let lower_row = lower_y_src / crtc.scanlines_per_row() as usize;
        let events = vec![
            VideoEvent {
                cycle: mid_visible_display_cycle(&crtc, &ula) / 2,
                kind: VideoEventKind::RamWrite,
                addr: (0x3000 + upper_row * crtc.h_displayed() as usize * 8) as u16,
                val: 0xFF,
            },
            VideoEvent {
                cycle: mid_visible_display_cycle(&crtc, &ula),
                kind: VideoEventKind::RamWrite,
                addr: (0x3000 + lower_row * crtc.h_displayed() as usize * 8) as u16,
                val: 0xFF,
            },
        ];

        let batches = render_frame_scanline_batches(
            &crtc, &ula, &crtc, &ula, &events, &ram, &ram, true, 0x4000, 8,
        );

        assert!(batches.len() > 1);
        assert!(
            batches
                .iter()
                .flat_map(|batch| batch.spans().iter())
                .any(|span| span.y == upper_y),
            "expected a live dirty-row batch covering the updated upper line"
        );
        assert!(
            batches
                .iter()
                .flat_map(|batch| batch.spans().iter())
                .any(|span| span.y == lower_y),
            "expected a live dirty-row batch covering the updated lower line"
        );
    }

    #[test]
    fn render_frame_output_can_skip_pixels_for_teletext_path() {
        let mut crtc = Crtc::new();
        crtc.write_address(1);
        crtc.write_data(40);
        crtc.write_address(6);
        crtc.write_data(25);
        crtc.write_address(9);
        crtc.write_data(9);
        crtc.write_address(12);
        crtc.write_data(0x28);
        crtc.write_address(13);
        crtc.write_data(0x00);

        let mut ula = VideoUla::new();
        ula.write_control(0x02);

        let mut ram = vec![0u8; 0x8000];
        ram[0x7C00] = b'A';

        let (pixels, spans) = render_frame_output(
            &crtc,
            &ula,
            &crtc,
            &ula,
            &[],
            &ram,
            &ram,
            true,
            0x4000,
            false,
        );

        assert!(pixels.is_none(), "teletext path should skip frame pixels");
        let spans = spans.expect("teletext path should emit spans");
        assert_eq!(spans.len(), SCREEN_HEIGHT);
        assert_eq!(spans[0].x, 0);
        assert_eq!(spans[0].width, SCREEN_WIDTH);
        assert_eq!(spans[0].pixels.len(), SCREEN_WIDTH * 4);
    }

    #[test]
    fn user_via_t1_timeout_phase_matches_target_visible_fetch_within_one_cpu_cycle() {
        let crtc = mode0_crtc();
        let ula = mode0_ula();

        let mut ram = vec![0u8; 0x8000];
        for b in &mut ram[0x3000..] {
            *b = 0xFF;
        }

        let visible_fetches = trace_bitmap_fetches(
            &crtc,
            &ula,
            &ram,
            0x4000,
            crtc.h_displayed() as usize * crtc.displayed_scanlines() as usize,
        );

        let target_line = 24usize;
        let target = visible_fetches
            .iter()
            .find(|trace| trace.source_line == target_line && trace.col == 0)
            .expect("target source line must have a first visible fetch");
        let mut via = Via::new();
        let timer_ticks = target.fetch_cycle / 2;
        assert!(
            timer_ticks >= 2,
            "target fetch cycle too early for T1 setup"
        );
        let timer_load = (timer_ticks - 1) as u16;
        via.write(0x4, timer_load as u8);
        via.write(0x5, (timer_load >> 8) as u8);

        let mut timeout_cycle = None;
        for tick in 1..=(timer_ticks + 2) {
            via.tick_phi2();
            if via.ifr & 0x40 != 0 {
                timeout_cycle = Some(tick * 2);
                break;
            }
        }
        let timeout_cycle = timeout_cycle.expect("T1 should time out before target fetch");
        let cycle_delta = timeout_cycle.abs_diff(target.fetch_cycle);
        assert!(
            cycle_delta <= 1,
            "T1 expiry should land within one CPU cycle of the target line's first visible fetch (delta={cycle_delta}, timeout={timeout_cycle}, fetch={})",
            target.fetch_cycle
        );
    }

    #[test]
    fn user_via_t1_palette_change_first_affects_target_visible_scanline() {
        let crtc = mode0_crtc();
        let mut ula = mode0_ula();
        for logical in 0x8..=0xF {
            ula.write_palette((logical << 4) | 0x07);
        }

        let mut ram = vec![0u8; 0x8000];
        for b in &mut ram[0x3000..] {
            *b = 0xFF;
        }

        let visible_fetches = trace_bitmap_fetches(
            &crtc,
            &ula,
            &ram,
            0x4000,
            crtc.h_displayed() as usize * crtc.displayed_scanlines() as usize,
        );

        let target_line = 24usize;
        let target = visible_fetches
            .iter()
            .find(|trace| trace.source_line == target_line && trace.col == 0)
            .expect("target source line must have a first visible fetch");
        let previous = visible_fetches
            .iter()
            .find(|trace| trace.source_line == target_line - 1 && trace.col == 0)
            .expect("previous source line must have a first visible fetch");

        let mut via = Via::new();
        let timer_ticks = target.fetch_cycle / 2;
        let timer_load = (timer_ticks - 1) as u16;
        via.write(0x4, timer_load as u8);
        via.write(0x5, (timer_load >> 8) as u8);

        let mut timeout_cycle = None;
        for tick in 1..=(timer_ticks + 2) {
            via.tick_phi2();
            if via.ifr & 0x40 != 0 {
                timeout_cycle = Some(tick * 2);
                break;
            }
        }
        let timeout_cycle = timeout_cycle.expect("T1 should time out before target fetch");

        let events: Vec<_> = (0x8u8..=0xFu8)
            .map(|logical| VideoEvent {
                cycle: timeout_cycle,
                kind: VideoEventKind::UlaPalette,
                addr: 0,
                val: logical << 4,
            })
            .collect();

        let mut end_ula = ula.clone();
        for event in &events {
            if let VideoEventKind::UlaPalette = event.kind {
                end_ula.write_palette(event.val);
            }
        }

        let mut pixels = vec![0u8; SCREEN_WIDTH * SCREEN_HEIGHT * 4];
        render_frame(
            &crtc,
            &ula,
            &crtc,
            &end_ula,
            &events,
            &ram,
            &ram,
            &mut pixels,
            true,
            0x4000,
        );

        let prev_y = (previous.y0 + previous.y1) / 2;
        let target_y = (target.y0 + target.y1) / 2;
        assert_eq!(rgb_at(&pixels, 10, prev_y), [0, 0, 0]);
        assert_eq!(rgb_at(&pixels, 10, target_y), [255, 255, 255]);
    }

    #[test]
    fn screen_start_only_updates_use_final_crtc_state() {
        let start_crtc = mode0_crtc();
        let mut end_crtc = mode0_crtc();
        end_crtc.write_address(crate::crtc::reg::START_HIGH as u8);
        end_crtc.write_data(0x06);
        end_crtc.write_address(crate::crtc::reg::START_LOW as u8);
        end_crtc.write_data(0x01);

        let ula = mode0_ula();
        let mut ram = vec![0u8; 0x8000];
        ram[0x3000] = 0xFF;
        ram[0x3008] = 0x00;

        let events = vec![
            VideoEvent {
                cycle: 10_000,
                kind: VideoEventKind::CrtcAddress,
                addr: 0,
                val: crate::crtc::reg::START_HIGH as u8,
            },
            VideoEvent {
                cycle: 10_001,
                kind: VideoEventKind::CrtcData,
                addr: 0,
                val: 0x06,
            },
            VideoEvent {
                cycle: 10_002,
                kind: VideoEventKind::CrtcAddress,
                addr: 0,
                val: crate::crtc::reg::START_LOW as u8,
            },
            VideoEvent {
                cycle: 10_003,
                kind: VideoEventKind::CrtcData,
                addr: 0,
                val: 0x01,
            },
        ];

        let mut pixels = vec![0u8; SCREEN_WIDTH * SCREEN_HEIGHT * 4];
        render_frame(
            &start_crtc,
            &ula,
            &end_crtc,
            &ula,
            &events,
            &ram,
            &ram,
            &mut pixels,
            true,
            0x4000,
        );

        assert_eq!(rgb_at(&pixels, 0, 0), [0, 0, 0]);
    }
}

pub const SCREEN_WIDTH: usize = 640;
pub const SCREEN_HEIGHT: usize = 512;

pub fn apply_crt_blur(pixels: &mut [u8], width: usize, height: usize) {
    let mut scratch = vec![[0u8; 3]; width];
    apply_crt_blur_with_scratch(pixels, width, height, &mut scratch);
}

pub fn apply_crt_blur_with_scratch(
    pixels: &mut [u8],
    width: usize,
    height: usize,
    scratch: &mut Vec<[u8; 3]>,
) {
    if scratch.len() < width {
        scratch.resize(width, [0u8; 3]);
    }
    for y in 0..height {
        let base = y * width * 4;
        for (x, rgb) in scratch.iter_mut().take(width).enumerate() {
            let i = base + x * 4;
            *rgb = [pixels[i], pixels[i + 1], pixels[i + 2]];
        }
        for x in 0..width {
            let l = if x > 0 { scratch[x - 1] } else { scratch[x] };
            let m = scratch[x];
            let r = if x + 1 < width {
                scratch[x + 1]
            } else {
                scratch[x]
            };
            for c in 0..3 {
                pixels[base + x * 4 + c] =
                    ((l[c] as u32 + m[c] as u32 * 2 + r[c] as u32 + 2) / 4) as u8;
            }
        }
    }
}

pub fn bitmap_screen_len(ic32: u8) -> usize {
    // IC32 Q4 (bit 4 = C0) and Q5 (bit 5 = C1) are the two "address modifier"
    // bits that control the hardware scroll wrap-around address (BBC AUG 23.2):
    //
    //   C1(Q5)  C0(Q4)  Amount added  Screen start  Modes
    //   0       0       16 K          &4000         3
    //   0       1       24 K          &6000         6
    //   1       0       12 K          &3000         0,1,2
    //   1       1       22 K          &5800         4,5
    //
    // These map to the "screenlen" subtracted when the 15-bit address exceeds
    // 0x7FFF (bit 15 of MA<<3 is set):
    //   addr = (MA << 3) | RA[2:0];  if addr >= 0x8000: addr -= screenlen
    //
    //   C1  C0  screenlen   wrap address
    //   0   0   0x4000      0x8000-0x4000 = 0x4000  (Mode 3)
    //   0   1   0x2000      0x8000-0x2000 = 0x6000  (Mode 6)
    //   1   0   0x5000      0x8000-0x5000 = 0x3000  (Mode 0/1/2)
    //   1   1   0x2800      0x8000-0x2800 = 0x5800  (Mode 4/5)
    //
    // Q6 (bit 6) = Caps Lock LED, Q7 (bit 7) = Shift Lock LED — these are
    // irrelevant to screen addressing.
    match ((ic32 & 0x10) != 0, (ic32 & 0x20) != 0) {
        (false, false) => 0x4000, // C1=0 C0=0 → Mode 3  → wrap to 0x4000
        (true, false) => 0x2000,  // C1=0 C0=1 → Mode 6  → wrap to 0x6000
        (false, true) => 0x5000,  // C1=1 C0=0 → Mode 0/1/2 → wrap to 0x3000
        (true, true) => 0x2800,   // C1=1 C0=1 → Mode 4/5 → wrap to 0x5800
    }
}

fn bitmap_byte_addr(crtc: &Crtc, bitmap_screen_len: usize, char_addr: usize, scan: usize) -> usize {
    // BBC Micro video address translation:
    //   addr = (MA << 3) | RA[2:0]
    //   if addr >= 0x8000: addr -= screenlen   (hardware scroll wrap)
    //   RAM[addr & 0x7FFF]
    let scan_addr_bits = if crtc.interlace_mode() == 3 {
        (scan & 3) << 1
    } else {
        scan & 7
    };
    let mut addr = (char_addr << 3) | scan_addr_bits;
    if addr & 0x8000 != 0 {
        addr -= bitmap_screen_len;
    }
    addr & 0x7FFF
}

fn crtc_cycles_per_character(ula: &VideoUla) -> u32 {
    if ula.crtc_2mhz() { 1 } else { 2 }
}

fn dots_per_character(ula: &VideoUla) -> usize {
    if ula.crtc_2mhz() { 8 } else { 16 }
}

fn shift_period_dots(ula: &VideoUla) -> usize {
    match ula.pixel_rate_select() {
        0 => 8,
        1 => 4,
        2 => 2,
        _ => 1,
    }
}

/// Render one frame. `blink_on` drives cursor and flash visibility.
pub fn render(
    crtc: &Crtc,
    ula: &VideoUla,
    ram: &[u8],
    pixels: &mut [u8],
    blink_on: bool,
    initial_bitmap_screen_len: usize,
) {
    // Clear to black
    pixels.fill(0);
    for chunk in pixels.chunks_exact_mut(4) {
        chunk[3] = 0xFF;
    }

    if ula.is_teletext() {
        // Mode 7 screen memory is always at $7C00–$7FFF (1 KB).
        // The lower 10 bits of the CRTC start address give the scroll offset
        // within that 1 KB ring buffer.  crtc_start=0x2800 → offset=0 → $7C00.
        let screen_offset = crtc.screen_start() as usize & 0x3FF;
        teletext::render(ram, screen_offset, pixels, SCREEN_WIDTH, blink_on);
        draw_cursor_teletext(crtc, screen_offset, blink_on, pixels);
        return;
    }

    render_bitmap(crtc, ula, ram, pixels, initial_bitmap_screen_len);
    draw_cursor_bitmap(crtc, ula, blink_on, pixels);
}

#[allow(dead_code)]
pub fn render_with_video_events(
    start_crtc: &Crtc,
    start_ula: &VideoUla,
    events: &[VideoEvent],
    start_ram: &[u8],
    pixels: &mut [u8],
    blink_on: bool,
    initial_bitmap_screen_len: usize,
) {
    if events.is_empty() {
        render(
            start_crtc,
            start_ula,
            start_ram,
            pixels,
            blink_on,
            initial_bitmap_screen_len,
        );
        return;
    }

    pixels.fill(0);
    for chunk in pixels.chunks_exact_mut(4) {
        chunk[3] = 0xFF;
    }

    let mut crtc = start_crtc.clone();
    let mut ula = start_ula.clone();
    let mut ram = start_ram.to_vec();
    let mut current_bitmap_screen_len = initial_bitmap_screen_len;
    let mut event_idx = 0usize;
    let crtc_2mhz = ula.crtc_2mhz();
    let frame_cycles = crtc.cpu_cycles_per_frame_with_clock(crtc_2mhz).max(1);
    let display_phase_offset =
        frame_cycles.saturating_sub(crtc.vsync_cycle_with_clock(crtc_2mhz).min(frame_cycles));

    while event_idx < events.len() && events[event_idx].cycle == 0 {
        apply_video_event(&mut crtc, &mut ula, &mut ram, events[event_idx]);
        if matches!(events[event_idx].kind, VideoEventKind::Ic32) {
            current_bitmap_screen_len = bitmap_screen_len(events[event_idx].val);
        }
        event_idx += 1;
    }

    if ula.is_teletext() {
        let total_pixels = SCREEN_WIDTH * SCREEN_HEIGHT;
        let mut current_pos = 0usize;

        while current_pos < total_pixels {
            while event_idx < events.len()
                && cycle_to_pixel_pos(&crtc, &ula, events[event_idx].cycle) < current_pos
            {
                apply_video_event(&mut crtc, &mut ula, &mut ram, events[event_idx]);
                if matches!(events[event_idx].kind, VideoEventKind::Ic32) {
                    current_bitmap_screen_len =
                        crate::renderer::bitmap_screen_len(events[event_idx].val);
                }
                event_idx += 1;
            }

            let next_pos = events
                .get(event_idx)
                .map(|e| cycle_to_pixel_pos(&crtc, &ula, e.cycle))
                .unwrap_or(total_pixels)
                .min(total_pixels);

            let span_end = next_pos.max(current_pos + 1).min(total_pixels);
            render_segment(
                &crtc,
                &ula,
                &ram,
                pixels,
                current_pos,
                span_end,
                current_bitmap_screen_len,
                blink_on,
            );
            current_pos = span_end;
        }
    } else {
        let scanlines = (start_crtc.scanlines_per_row() as usize).max(1);
        let active_lines = start_crtc.v_displayed() as usize * scanlines;
        let mut line_start_cycle = display_phase_offset;

        for source_line in 0..active_lines {
            while event_idx < events.len()
                && event_cycle_for_display(
                    events[event_idx].cycle,
                    display_phase_offset,
                    frame_cycles,
                ) <= line_start_cycle
            {
                apply_video_event(&mut crtc, &mut ula, &mut ram, events[event_idx]);
                if matches!(events[event_idx].kind, VideoEventKind::Ic32) {
                    current_bitmap_screen_len =
                        crate::renderer::bitmap_screen_len(events[event_idx].val);
                }
                event_idx += 1;
            }

            let total_cycles_per_line = crtc.cpu_cycles_per_scanline_with_clock(crtc_2mhz).max(1);
            let visible_cycles_per_line = ((crtc.h_displayed() as u32)
                * crtc_cycles_per_character(&ula))
            .min(total_cycles_per_line)
            .max(1);
            let line_visible_end = line_start_cycle.saturating_add(visible_cycles_per_line);
            let line_end = line_start_cycle.saturating_add(total_cycles_per_line);
            let y0 = source_line * SCREEN_HEIGHT / active_lines.max(1);
            let y1 = ((source_line + 1) * SCREEN_HEIGHT / active_lines.max(1)).max(y0 + 1);

            let mut segment_cycle = line_start_cycle;
            while segment_cycle < line_visible_end {
                while event_idx < events.len()
                    && event_cycle_for_display(
                        events[event_idx].cycle,
                        display_phase_offset,
                        frame_cycles,
                    ) <= segment_cycle
                {
                    apply_video_event(&mut crtc, &mut ula, &mut ram, events[event_idx]);
                    event_idx += 1;
                }

                let next_cycle = events
                    .get(event_idx)
                    .map(|e| {
                        event_cycle_for_display(e.cycle, display_phase_offset, frame_cycles)
                            .min(line_visible_end)
                    })
                    .unwrap_or(line_visible_end)
                    .max(segment_cycle + 1);

                let x0 = ((segment_cycle - line_start_cycle) as usize * SCREEN_WIDTH)
                    / visible_cycles_per_line as usize;
                let x1 = (((next_cycle - line_start_cycle) as usize * SCREEN_WIDTH)
                    / visible_cycles_per_line as usize)
                    .max(x0 + 1)
                    .min(SCREEN_WIDTH);

                for y in y0..y1.min(SCREEN_HEIGHT) {
                    render_bitmap_scanline_span(
                        &crtc,
                        &ula,
                        &ram,
                        pixels,
                        y,
                        x0,
                        x1,
                        current_bitmap_screen_len,
                    );
                }

                segment_cycle = next_cycle;
            }

            while event_idx < events.len()
                && event_cycle_for_display(
                    events[event_idx].cycle,
                    display_phase_offset,
                    frame_cycles,
                ) < line_end
            {
                apply_video_event(&mut crtc, &mut ula, &mut ram, events[event_idx]);
                if matches!(events[event_idx].kind, VideoEventKind::Ic32) {
                    current_bitmap_screen_len =
                        crate::renderer::bitmap_screen_len(events[event_idx].val);
                }
                event_idx += 1;
            }

            line_start_cycle = line_end;
        }
    }

    if ula.is_teletext() {
        let screen_offset = crtc.screen_start() as usize & 0x3FF;
        draw_cursor_teletext(&crtc, screen_offset, blink_on, pixels);
    } else {
        draw_cursor_bitmap(&crtc, &ula, blink_on, pixels);
    }
}

fn apply_video_event(crtc: &mut Crtc, ula: &mut VideoUla, ram: &mut [u8], event: VideoEvent) {
    match event.kind {
        VideoEventKind::CrtcAddress => crtc.write_address(event.val),
        VideoEventKind::CrtcData => crtc.write_data(event.val),
        VideoEventKind::UlaControl => ula.write_control(event.val),
        VideoEventKind::UlaPalette => ula.write_palette(event.val),
        VideoEventKind::Ic32 => {}
        VideoEventKind::UserViaT1Write | VideoEventKind::UserViaT1Timeout => {}
        VideoEventKind::RamWrite => {
            if let Some(cell) = ram.get_mut(event.addr as usize) {
                *cell = event.val;
            }
        }
    }
}

#[allow(dead_code)]
fn event_cycle_for_display(event_cycle: u32, display_phase_offset: u32, frame_cycles: u32) -> u32 {
    if event_cycle < display_phase_offset {
        event_cycle.saturating_add(frame_cycles)
    } else {
        event_cycle
    }
}

/// Returns true if the events require cycle-accurate LiveFrameRenderer.
///
/// The fast path (simple `render`) is used when nothing in the frame changes
/// the visible output mid-frame.  RamWrite and palette/IC32 events always
/// require the live renderer.  UlaControl events are only relevant when they
/// change the rendering bits (bits 4:1); bit 0 is a clock-select signal the
/// BBC OS toggles every 25 frames with no visual effect and must be ignored.
/// CRTC and UserVia timer events never require the live renderer on their own.
pub(crate) fn events_need_live_renderer(events: &[VideoEvent], start_ula: &VideoUla) -> bool {
    let mut ctrl = start_ula.control;
    for event in events {
        match event.kind {
            VideoEventKind::UlaPalette | VideoEventKind::Ic32 | VideoEventKind::RamWrite => {
                return true;
            }
            VideoEventKind::UlaControl => {
                if (ctrl ^ event.val) & 0x1E != 0 {
                    return true;
                }
                ctrl = event.val;
            }
            VideoEventKind::CrtcAddress
            | VideoEventKind::CrtcData
            | VideoEventKind::UserViaT1Write
            | VideoEventKind::UserViaT1Timeout => {}
        }
    }
    false
}

pub fn render_frame(
    start_crtc: &Crtc,
    start_ula: &VideoUla,
    end_crtc: &Crtc,
    end_ula: &VideoUla,
    events: &[VideoEvent],
    start_ram: &[u8],
    end_ram: &[u8],
    pixels: &mut [u8],
    blink_on: bool,
    initial_bitmap_screen_len: usize,
) {
    if start_ula.is_teletext() {
        render(
            end_crtc,
            end_ula,
            end_ram,
            pixels,
            blink_on,
            initial_bitmap_screen_len,
        );
        return;
    }

    if !events_need_live_renderer(events, start_ula) {
        render(
            end_crtc,
            end_ula,
            end_ram,
            pixels,
            blink_on,
            initial_bitmap_screen_len,
        );
    } else {
        let mut live = LiveFrameRenderer::new(
            start_crtc.clone(),
            start_ula.clone(),
            start_ram.to_vec(),
            blink_on,
            initial_bitmap_screen_len,
        );
        for &event in events {
            live.apply_event(event);
        }
        live.finish_frame();
        pixels.copy_from_slice(live.pixels());
    }
}

pub fn render_frame_output(
    start_crtc: &Crtc,
    start_ula: &VideoUla,
    end_crtc: &Crtc,
    end_ula: &VideoUla,
    events: &[VideoEvent],
    start_ram: &[u8],
    end_ram: &[u8],
    blink_on: bool,
    initial_bitmap_screen_len: usize,
    require_pixels: bool,
) -> (Option<Vec<u8>>, Option<Vec<ScanlineSpan>>) {
    let mut pixels = vec![0u8; SCREEN_WIDTH * SCREEN_HEIGHT * 4];
    if start_ula.is_teletext() && !require_pixels {
        let spans = render_teletext_full_width_scanline_spans(end_crtc, end_ram, blink_on);
        return (None, Some(spans));
    }

    if !start_ula.is_teletext() && !events_need_live_renderer(events, start_ula) && !require_pixels
    {
        let spans = render_bitmap_full_width_scanline_spans(
            end_crtc,
            end_ula,
            end_ram,
            blink_on,
            initial_bitmap_screen_len,
        );
        return (None, Some(spans));
    }

    if start_ula.is_teletext() || !events_need_live_renderer(events, start_ula) {
        render_frame(
            start_crtc,
            start_ula,
            end_crtc,
            end_ula,
            events,
            start_ram,
            end_ram,
            &mut pixels,
            blink_on,
            initial_bitmap_screen_len,
        );
        let spans = frame_to_scanline_spans(&pixels, SCREEN_WIDTH, SCREEN_HEIGHT);
        return (require_pixels.then_some(pixels), Some(spans));
    }

    let mut live = LiveFrameRenderer::new(
        start_crtc.clone(),
        start_ula.clone(),
        start_ram.to_vec(),
        blink_on,
        initial_bitmap_screen_len,
    );
    for &event in events {
        live.apply_event(event);
    }
    live.finish_frame();
    let spans = live.take_scanline_spans();
    let pixels = require_pixels.then(|| live.into_pixels());
    (pixels, Some(spans))
}

pub fn render_frame_scanline_batches(
    start_crtc: &Crtc,
    start_ula: &VideoUla,
    end_crtc: &Crtc,
    end_ula: &VideoUla,
    events: &[VideoEvent],
    start_ram: &[u8],
    end_ram: &[u8],
    blink_on: bool,
    initial_bitmap_screen_len: usize,
    max_spans_per_batch: usize,
) -> Vec<ScanlineBatch> {
    if start_ula.is_teletext() {
        return batch_scanline_spans(
            render_teletext_full_width_scanline_spans(end_crtc, end_ram, blink_on),
            max_spans_per_batch,
        );
    }

    if !events_need_live_renderer(events, start_ula) {
        return batch_scanline_spans(
            render_bitmap_full_width_scanline_spans(
                end_crtc,
                end_ula,
                end_ram,
                blink_on,
                initial_bitmap_screen_len,
            ),
            max_spans_per_batch,
        );
    }

    let mut live = LiveFrameRenderer::new(
        start_crtc.clone(),
        start_ula.clone(),
        start_ram.to_vec(),
        blink_on,
        initial_bitmap_screen_len,
    );
    let mut batches = Vec::new();
    for &event in events {
        live.apply_event(event);
        batches.extend(live.take_scanline_batches(max_spans_per_batch));
    }
    live.finish_frame();
    batches.extend(live.take_scanline_batches(max_spans_per_batch));
    batches
}

pub struct LiveFrameRenderer {
    crtc: Crtc,
    ula: VideoUla,
    ram: Vec<u8>,
    pixels: Vec<u8>,
    blink_on: bool,
    bitmap_screen_len: usize,
    frame_cycles: u32,
    last_cycle: u32,
    fetch_phase_offset: u32,
    display_bitmap: Option<ActiveBitmapSlot>,
    dirty_bounds: Vec<Option<(usize, usize)>>,
}

impl LiveFrameRenderer {
    pub fn new(
        crtc: Crtc,
        ula: VideoUla,
        ram: Vec<u8>,
        blink_on: bool,
        bitmap_screen_len: usize,
    ) -> Self {
        let mut pixels = vec![0u8; SCREEN_WIDTH * SCREEN_HEIGHT * 4];
        pixels.fill(0);
        for chunk in pixels.chunks_exact_mut(4) {
            chunk[3] = 0xFF;
        }
        let frame_cycles = crtc.cpu_cycles_per_frame_with_clock(ula.crtc_2mhz()).max(1);
        let initial_bitmap = sample_live_bitmap_slot(&crtc, &ram, bitmap_screen_len, &ula);
        Self {
            fetch_phase_offset: crtc.current_cpu_phase() as u32,
            crtc,
            ula,
            ram,
            pixels,
            blink_on,
            bitmap_screen_len,
            frame_cycles,
            last_cycle: 0,
            display_bitmap: initial_bitmap,
            dirty_bounds: vec![None; SCREEN_HEIGHT],
        }
    }

    pub fn apply_event(&mut self, event: VideoEvent) {
        let event_cycle = if self.ula.is_teletext() {
            event.cycle
        } else {
            match event.kind {
                VideoEventKind::UlaControl
                | VideoEventKind::UlaPalette
                | VideoEventKind::RamWrite => event.cycle,
                _ => quantize_bitmap_event_cycle(
                    event.cycle,
                    self.fetch_phase_offset,
                    self.crtc
                        .cpu_cycles_per_scanline_with_clock(self.ula.crtc_2mhz())
                        .max(1),
                    ((self.crtc.h_displayed() as u32) * crtc_cycles_per_character(&self.ula))
                        .min(
                            self.crtc
                                .cpu_cycles_per_scanline_with_clock(self.ula.crtc_2mhz())
                                .max(1),
                        )
                        .max(1),
                ),
            }
        };
        self.render_to(event_cycle);
        apply_video_event(&mut self.crtc, &mut self.ula, &mut self.ram, event);
        if matches!(event.kind, VideoEventKind::Ic32) {
            self.bitmap_screen_len = bitmap_screen_len(event.val);
        }
        self.frame_cycles = self
            .crtc
            .cpu_cycles_per_frame_with_clock(self.ula.crtc_2mhz())
            .max(1);
    }

    pub fn finish_frame(&mut self) {
        let target_cycle = if self.ula.is_teletext() {
            self.frame_cycles
        } else {
            self.frame_cycles
        };
        self.render_to(target_cycle);
        if let Some(active) = self.display_bitmap.take() {
            render_bitmap_slot_span(
                &active,
                &self.ula,
                0,
                active.dots_per_char,
                &mut self.pixels,
            );
            self.mark_bitmap_slot_range(&active, 0, active.dots_per_char);
        }
        if self.ula.is_teletext() {
            let screen_offset = self.crtc.screen_start() as usize & 0x3FF;
            draw_cursor_teletext(&self.crtc, screen_offset, self.blink_on, &mut self.pixels);
            self.mark_teletext_cursor();
        } else {
            draw_cursor_bitmap(&self.crtc, &self.ula, self.blink_on, &mut self.pixels);
            self.mark_bitmap_cursor();
        }
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub fn into_pixels(self) -> Vec<u8> {
        self.pixels
    }

    pub fn take_scanline_spans(&mut self) -> Vec<ScanlineSpan> {
        let mut spans = Vec::new();
        for (y, bounds) in self.dirty_bounds.iter_mut().enumerate() {
            let Some((x_start, x_end)) = bounds.take() else {
                continue;
            };
            if x_start >= x_end || x_start >= SCREEN_WIDTH {
                continue;
            }
            let clamped_end = x_end.min(SCREEN_WIDTH);
            let row_start = (y * SCREEN_WIDTH + x_start) * 4;
            let row_end = (y * SCREEN_WIDTH + clamped_end) * 4;
            spans.push(ScanlineSpan {
                y,
                x: x_start,
                width: clamped_end - x_start,
                pixels: Arc::<[u8]>::from(self.pixels[row_start..row_end].to_vec()),
            });
        }
        spans
    }

    pub fn take_scanline_batches(&mut self, max_spans_per_batch: usize) -> Vec<ScanlineBatch> {
        let max_spans_per_batch = max_spans_per_batch.max(1);
        let mut batches = Vec::new();
        let mut current_batch = Vec::with_capacity(max_spans_per_batch);
        let mut previous_y = None;

        for (y, bounds) in self.dirty_bounds.iter_mut().enumerate() {
            let Some((x_start, x_end)) = bounds.take() else {
                continue;
            };
            if x_start >= x_end || x_start >= SCREEN_WIDTH {
                continue;
            }
            let clamped_end = x_end.min(SCREEN_WIDTH);
            let row_start = (y * SCREEN_WIDTH + x_start) * 4;
            let row_end = (y * SCREEN_WIDTH + clamped_end) * 4;
            let span = ScanlineSpan {
                y,
                x: x_start,
                width: clamped_end - x_start,
                pixels: Arc::<[u8]>::from(self.pixels[row_start..row_end].to_vec()),
            };

            let starts_new_scanline_group = previous_y.is_some_and(|row| y != row + 1);
            if !current_batch.is_empty()
                && (current_batch.len() >= max_spans_per_batch || starts_new_scanline_group)
            {
                batches.push(ScanlineBatch::new(current_batch));
                current_batch = Vec::with_capacity(max_spans_per_batch);
            }

            previous_y = Some(y);
            current_batch.push(span);
        }

        if !current_batch.is_empty() {
            batches.push(ScanlineBatch::new(current_batch));
        }

        batches
    }

    fn render_to(&mut self, target_cycle: u32) {
        if target_cycle <= self.last_cycle {
            return;
        }

        if self.ula.is_teletext() {
            let total_pixels = SCREEN_WIDTH * SCREEN_HEIGHT;
            let start_pos =
                cycle_to_pixel_pos(&self.crtc, &self.ula, self.last_cycle).min(total_pixels);
            let end_pos = cycle_to_pixel_pos(&self.crtc, &self.ula, target_cycle)
                .max(start_pos + 1)
                .min(total_pixels);
            render_segment(
                &self.crtc,
                &self.ula,
                &self.ram,
                &mut self.pixels,
                start_pos,
                end_pos,
                self.bitmap_screen_len,
                self.blink_on,
            );
            self.mark_pixel_range(start_pos, end_pos);
            self.last_cycle = target_cycle;
            return;
        }

        while self.last_cycle < target_cycle {
            let cycles_per_char = crtc_cycles_per_character(&self.ula);
            let slot_end_cycle = self.last_cycle.saturating_add(
                cycles_per_char
                    - slot_offset_for_cycle(
                        self.last_cycle,
                        self.fetch_phase_offset,
                        cycles_per_char,
                    ),
            );
            let next_cycle = target_cycle.min(slot_end_cycle);
            let pixel_start = pixel_index_for_slot_cycle(
                self.last_cycle,
                self.fetch_phase_offset,
                cycles_per_char,
                dots_per_character(&self.ula) as u8,
            );
            let pixel_end = if next_cycle == slot_end_cycle {
                dots_per_character(&self.ula)
            } else {
                pixel_index_for_slot_cycle(
                    next_cycle,
                    self.fetch_phase_offset,
                    cycles_per_char,
                    dots_per_character(&self.ula) as u8,
                )
            };
            if let Some(active) = self.display_bitmap.clone() {
                render_bitmap_slot_span(
                    &active,
                    &self.ula,
                    pixel_start,
                    pixel_end,
                    &mut self.pixels,
                );
                self.mark_bitmap_slot_range(&active, pixel_start, pixel_end);
            }
            self.last_cycle = next_cycle;

            if next_cycle == slot_end_cycle {
                self.crtc
                    .advance_cpu_cycles_with_clock(cycles_per_char, self.ula.crtc_2mhz());
                self.display_bitmap = sample_live_bitmap_slot(
                    &self.crtc,
                    &self.ram,
                    self.bitmap_screen_len,
                    &self.ula,
                )
                .map(|slot| {
                    let entry_shiftreg =
                        next_bitmap_entry_shiftreg(self.display_bitmap.as_ref(), &slot, &self.ula);
                    ActiveBitmapSlot::new(
                        entry_shiftreg,
                        slot.loaded_byte,
                        slot.col,
                        slot.h_chars,
                        slot.row,
                        slot.scan,
                        slot.source_line,
                        slot.y0,
                        slot.y1,
                        slot.display_enabled,
                        slot.char_addr,
                        slot.ram_addr,
                        &self.ula,
                    )
                });
            }
        }
    }

    fn mark_bitmap_slot_range(
        &mut self,
        fetched: &ActiveBitmapSlot,
        pixel_start: usize,
        pixel_end: usize,
    ) {
        if !fetched.display_enabled
            || pixel_start >= pixel_end
            || pixel_start >= fetched.dots_per_char
            || fetched.y0 >= fetched.y1
        {
            return;
        }

        let dots_per_char = fetched.dots_per_char;
        let pixel_width = fetched.h_chars * dots_per_char;
        let start_src_x = fetched.col * dots_per_char + pixel_start;
        let end_src_x = fetched.col * dots_per_char + pixel_end.min(dots_per_char);
        let x0 = start_src_x * SCREEN_WIDTH / pixel_width.max(1);
        let x1 = (end_src_x * SCREEN_WIDTH).div_ceil(pixel_width.max(1));
        self.mark_rect(x0, x1.max(x0 + 1), fetched.y0, fetched.y1);
    }

    fn mark_pixel_range(&mut self, start_pos: usize, end_pos: usize) {
        if start_pos >= end_pos {
            return;
        }
        let start_y = start_pos / SCREEN_WIDTH;
        let end_y = (end_pos.saturating_sub(1)) / SCREEN_WIDTH;
        for y in start_y..=end_y.min(SCREEN_HEIGHT.saturating_sub(1)) {
            let x_start = if y == start_y {
                start_pos % SCREEN_WIDTH
            } else {
                0
            };
            let x_end = if y == end_y {
                ((end_pos - 1) % SCREEN_WIDTH) + 1
            } else {
                SCREEN_WIDTH
            };
            self.mark_row_range(y, x_start, x_end);
        }
    }

    fn mark_rect(&mut self, x_start: usize, x_end: usize, y_start: usize, y_end: usize) {
        for y in y_start.min(SCREEN_HEIGHT)..y_end.min(SCREEN_HEIGHT) {
            self.mark_row_range(y, x_start, x_end);
        }
    }

    fn mark_row_range(&mut self, y: usize, x_start: usize, x_end: usize) {
        if y >= SCREEN_HEIGHT || x_start >= x_end || x_start >= SCREEN_WIDTH {
            return;
        }
        let clamped_end = x_end.min(SCREEN_WIDTH);
        let entry = &mut self.dirty_bounds[y];
        match entry {
            Some((existing_start, existing_end)) => {
                *existing_start = (*existing_start).min(x_start);
                *existing_end = (*existing_end).max(clamped_end);
            }
            None => *entry = Some((x_start, clamped_end)),
        }
    }

    fn mark_bitmap_cursor(&mut self) {
        if !cursor_visible(self.crtc.cursor_mode(), self.blink_on) {
            return;
        }
        let h_chars = self.crtc.h_displayed() as usize;
        let v_chars = self.crtc.v_displayed() as usize;
        let scanlines = (self.crtc.scanlines_per_row() as usize).max(1);
        let ppb = self.ula.pixels_per_byte() as usize;
        if h_chars == 0 || v_chars == 0 {
            return;
        }

        let char_offset = self
            .crtc
            .cursor_pos()
            .wrapping_sub(self.crtc.screen_start()) as usize
            & 0x3FFF;
        let cur_row = char_offset / h_chars;
        let cur_col = char_offset % h_chars;
        if cur_row >= v_chars {
            return;
        }

        let pixel_width = h_chars * ppb;
        let active_lines = v_chars * scanlines;
        let start_scan = self.crtc.cursor_start_line() as usize;
        let end_scan = self.crtc.cursor_end_line() as usize;

        for scan in start_scan..=end_scan {
            if scan >= scanlines {
                break;
            }
            let y_src = cur_row * scanlines + scan;
            let y0 = y_src * SCREEN_HEIGHT / active_lines.max(1);
            let y1 = ((y_src + 1) * SCREEN_HEIGHT / active_lines.max(1)).max(y0 + 1);
            let start_src_x = cur_col * ppb;
            let end_src_x = start_src_x + ppb;
            let x0 = start_src_x * SCREEN_WIDTH / pixel_width.max(1);
            let x1 = (end_src_x * SCREEN_WIDTH).div_ceil(pixel_width.max(1));
            self.mark_rect(x0, x1.max(x0 + 1), y0, y1);
        }
    }

    fn mark_teletext_cursor(&mut self) {
        use teletext::{CELL_H, CELL_W, COLS, ROWS};
        if !cursor_visible(self.crtc.cursor_mode(), self.blink_on) {
            return;
        }

        let offset = self
            .crtc
            .cursor_pos()
            .wrapping_sub(self.crtc.screen_start()) as usize
            & 0x3FF;
        let cur_col = offset % COLS;
        let cur_row = offset / COLS;
        if cur_row >= ROWS {
            return;
        }

        let stored_rows = (CELL_H / 2).max(1);
        let start_scan = (self.crtc.cursor_start_line() as usize).min(stored_rows - 1);
        let end_scan = (self.crtc.cursor_end_line() as usize)
            .min(stored_rows - 1)
            .max(start_scan);
        let logical_width = COLS * CELL_W;
        let logical_x0 = cur_col * CELL_W;
        let logical_x1 = logical_x0 + CELL_W;
        let x0 = logical_x0 * SCREEN_WIDTH / logical_width.max(1);
        let x1 = (logical_x1 * SCREEN_WIDTH / logical_width.max(1))
            .max(x0 + 1)
            .min(SCREEN_WIDTH);
        let y0 = cur_row * CELL_H + start_scan * 2;
        let y1 = (cur_row * CELL_H + ((end_scan + 1) * 2)).min(SCREEN_HEIGHT);
        self.mark_rect(x0, x1, y0, y1);
    }
}

fn quantize_bitmap_event_cycle(
    event_cycle: u32,
    fetch_phase_offset: u32,
    total_cycles_per_line: u32,
    visible_cycles_per_line: u32,
) -> u32 {
    if total_cycles_per_line == 0 {
        return event_cycle;
    }

    let display_cycle = event_cycle;
    let line_cycle = display_cycle % total_cycles_per_line;
    if line_cycle >= visible_cycles_per_line {
        return event_cycle;
    }

    let phase = (line_cycle + 2 - (fetch_phase_offset % 2)) % 2;
    let next_char_cycle = (line_cycle + ((2 - phase) % 2)).min(visible_cycles_per_line);
    (display_cycle - line_cycle).saturating_add(next_char_cycle)
}

fn slot_offset_for_cycle(cycle: u32, fetch_phase_offset: u32, cycles_per_char: u32) -> u32 {
    (cycle + cycles_per_char - (fetch_phase_offset % cycles_per_char.max(1)))
        % cycles_per_char.max(1)
}

fn pixel_index_for_slot_cycle(
    cycle: u32,
    fetch_phase_offset: u32,
    cycles_per_char: u32,
    pixels_per_byte: u8,
) -> usize {
    let ppb = pixels_per_byte as usize;
    let offset = slot_offset_for_cycle(cycle, fetch_phase_offset, cycles_per_char) as usize;
    offset * ppb / cycles_per_char.max(1) as usize
}

#[allow(dead_code)]
fn current_bitmap_geometry(crtc: &Crtc) -> Option<ActiveBitmapGeometry> {
    if !crtc.display_enabled() {
        return None;
    }

    let h_chars = crtc.h_displayed() as usize;
    let scanlines = crtc.scanlines_per_row().max(1) as usize;
    let v_chars = crtc.v_displayed() as usize;
    let col = crtc.current_h_count() as usize;
    let row = crtc.current_vc() as usize;
    let scan = crtc.current_ra() as usize;
    if col >= h_chars || row >= v_chars || scan >= scanlines {
        return None;
    }

    let source_line = row * scanlines + scan;
    let active_lines = v_chars * scanlines;
    let y0 = source_line * SCREEN_HEIGHT / active_lines.max(1);
    let y1 = ((source_line + 1) * SCREEN_HEIGHT / active_lines.max(1)).max(y0 + 1);
    Some(ActiveBitmapGeometry {
        col,
        h_chars,
        y0,
        y1,
    })
}

#[allow(dead_code)]
fn sample_live_bitmap_slot_byte(crtc: &Crtc, ram: &[u8], bitmap_screen_len: usize) -> Option<u8> {
    let scanlines = crtc.scanlines_per_row().max(1) as usize;
    let scan = crtc.current_ra() as usize;
    if scan >= scanlines {
        return None;
    }

    let char_addr = crtc.current_ma() as usize & 0x3FFF;
    let addr = bitmap_byte_addr(crtc, bitmap_screen_len, char_addr, scan);
    Some(ram[addr])
}

fn sample_live_bitmap_slot(
    crtc: &Crtc,
    ram: &[u8],
    bitmap_screen_len: usize,
    ula: &VideoUla,
) -> Option<ActiveBitmapSlot> {
    let scanlines = crtc.scanlines_per_row().max(1) as usize;
    let h_chars = crtc.h_displayed() as usize;
    let v_chars = crtc.v_displayed() as usize;
    let col = crtc.current_h_count() as usize;
    let row = crtc.current_vc() as usize;
    let scan = crtc.current_ra() as usize;
    if scan >= scanlines {
        return None;
    }

    let char_addr = crtc.current_ma() as usize & 0x3FFF;
    let ram_addr = bitmap_byte_addr(crtc, bitmap_screen_len, char_addr, scan);
    let loaded_byte = ram[ram_addr];
    let source_line = row * scanlines + scan;
    let active_lines = v_chars * scanlines;
    let y0 = source_line * SCREEN_HEIGHT / active_lines.max(1);
    let y1 = ((source_line + 1) * SCREEN_HEIGHT / active_lines.max(1)).max(y0 + 1);
    let display_enabled = crtc.display_enabled() && col < h_chars && row < v_chars;

    Some(ActiveBitmapSlot::new(
        loaded_byte,
        loaded_byte,
        col,
        h_chars,
        row,
        scan,
        source_line,
        y0,
        y1,
        display_enabled,
        char_addr,
        ram_addr,
        ula,
    ))
}

fn next_bitmap_entry_shiftreg(
    previous: Option<&ActiveBitmapSlot>,
    next: &ActiveBitmapSlot,
    ula: &VideoUla,
) -> u8 {
    let Some(previous) = previous else {
        return next.loaded_byte;
    };

    let contiguous_visible_fetch = previous.display_enabled
        && next.display_enabled
        && previous.source_line == next.source_line
        && next.col == previous.col + 1;

    if contiguous_visible_fetch {
        previous.end_shiftreg(ula)
    } else {
        next.loaded_byte
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BitmapFetchTrace {
    pub fetch_cycle: u32,
    pub col: usize,
    pub row: usize,
    pub scan: usize,
    pub source_line: usize,
    pub y0: usize,
    pub y1: usize,
    pub display_enabled: bool,
    pub char_addr: usize,
    pub ram_addr: usize,
    pub byte: u8,
    pub ppb: usize,
    pub decoded_indices: [u8; 8],
    pub shift_palette_indices: [u8; 8],
    pub shiftregs: [u8; 8],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BitmapLineTraceSummary {
    pub source_line: usize,
    pub row: usize,
    pub scan: usize,
    pub y0: usize,
    pub y1: usize,
    pub nonzero_fetches: usize,
    pub first_nonzero_col: Option<usize>,
    pub last_nonzero_col: Option<usize>,
    pub byte_hash: u32,
    pub decoded_hash: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BitmapLineBytesTrace {
    pub source_line: usize,
    pub row: usize,
    pub scan: usize,
    pub cols: Vec<usize>,
    pub bytes: Vec<u8>,
}

pub fn trace_bitmap_fetches(
    crtc: &Crtc,
    ula: &VideoUla,
    ram: &[u8],
    bitmap_screen_len: usize,
    count: usize,
) -> Vec<BitmapFetchTrace> {
    let mut crtc = crtc.clone();
    let mut traces = Vec::new();
    let cycles_per_char = crtc_cycles_per_character(ula);
    let mut fetch_cycle = 0u32;
    let mut display_slot = sample_live_bitmap_slot(&crtc, ram, bitmap_screen_len, ula);

    while traces.len() < count {
        if let Some(active) = &display_slot {
            if active.display_enabled {
                let displayed_byte = display_slot
                    .as_ref()
                    .map(|slot| slot.loaded_byte)
                    .unwrap_or(0);
                let ppb = dots_per_character(ula);
                let mut decoded_indices = [0u8; 8];
                let mut shift_palette_indices = [0u8; 8];
                let mut shiftregs = [0u8; 8];
                let mut shiftreg = active.entry_shiftreg;
                for i in 0..ppb.min(8) {
                    shiftregs[i] = shiftreg;
                    let palette_index = ula.shiftreg_palette_index(shiftreg);
                    decoded_indices[i] = palette_index;
                    shift_palette_indices[i] = palette_index;
                    shiftreg = active.advance_dot(shiftreg, i, ula);
                }
                traces.push(BitmapFetchTrace {
                    fetch_cycle,
                    col: active.col,
                    row: active.row,
                    scan: active.scan,
                    source_line: active.source_line,
                    y0: active.y0,
                    y1: active.y1,
                    display_enabled: active.display_enabled,
                    char_addr: active.char_addr,
                    ram_addr: active.ram_addr,
                    byte: displayed_byte,
                    ppb,
                    decoded_indices,
                    shift_palette_indices,
                    shiftregs,
                });
            }
        }

        crtc.advance_cpu_cycles_with_clock(cycles_per_char, ula.crtc_2mhz());
        display_slot = sample_live_bitmap_slot(&crtc, ram, bitmap_screen_len, ula).map(|slot| {
            let entry_shiftreg = next_bitmap_entry_shiftreg(display_slot.as_ref(), &slot, ula);
            ActiveBitmapSlot::new(
                entry_shiftreg,
                slot.loaded_byte,
                slot.col,
                slot.h_chars,
                slot.row,
                slot.scan,
                slot.source_line,
                slot.y0,
                slot.y1,
                slot.display_enabled,
                slot.char_addr,
                slot.ram_addr,
                ula,
            )
        });
        fetch_cycle = fetch_cycle.saturating_add(cycles_per_char);
    }

    traces
}

pub fn summarize_bitmap_lines(
    crtc: &Crtc,
    ula: &VideoUla,
    ram: &[u8],
    bitmap_screen_len: usize,
) -> Vec<BitmapLineTraceSummary> {
    let h_chars = crtc.h_displayed() as usize;
    let scanlines = crtc.scanlines_per_row().max(1) as usize;
    let v_chars = crtc.v_displayed() as usize;
    let active_lines = v_chars * scanlines;
    let fetches = trace_bitmap_fetches(
        crtc,
        ula,
        ram,
        bitmap_screen_len,
        active_lines.saturating_mul(h_chars),
    );
    let mut summaries = Vec::new();
    let mut current_source_line = None;
    let mut current: Option<BitmapLineTraceSummary> = None;

    for fetch in fetches {
        if current_source_line != Some(fetch.source_line) {
            if let Some(summary) = current.take() {
                summaries.push(summary);
            }
            current_source_line = Some(fetch.source_line);
            current = Some(BitmapLineTraceSummary {
                source_line: fetch.source_line,
                row: fetch.row,
                scan: fetch.scan,
                y0: fetch.y0,
                y1: fetch.y1,
                nonzero_fetches: 0,
                first_nonzero_col: None,
                last_nonzero_col: None,
                byte_hash: 0,
                decoded_hash: 0,
            });
        }

        let summary = current.as_mut().expect("line summary should exist");
        if fetch.byte != 0 {
            summary.nonzero_fetches += 1;
            summary.first_nonzero_col.get_or_insert(fetch.col);
            summary.last_nonzero_col = Some(fetch.col);
        }
        summary.byte_hash =
            summary.byte_hash.rotate_left(5) ^ fetch.byte as u32 ^ ((fetch.col as u32) << 16);
        for &value in fetch.decoded_indices.iter().take(fetch.ppb.min(8)) {
            summary.decoded_hash = summary.decoded_hash.rotate_left(3) ^ value as u32;
        }
    }

    if let Some(summary) = current.take() {
        summaries.push(summary);
    }

    summaries
}

pub fn trace_bitmap_line_bytes(
    crtc: &Crtc,
    ula: &VideoUla,
    ram: &[u8],
    bitmap_screen_len: usize,
    target_lines: &[usize],
) -> Vec<BitmapLineBytesTrace> {
    let h_chars = crtc.h_displayed() as usize;
    let scanlines = crtc.scanlines_per_row().max(1) as usize;
    let v_chars = crtc.v_displayed() as usize;
    let active_lines = v_chars * scanlines;
    let fetches = trace_bitmap_fetches(
        crtc,
        ula,
        ram,
        bitmap_screen_len,
        active_lines.saturating_mul(h_chars),
    );

    let mut out = Vec::new();
    for &source_line in target_lines {
        let mut cols = Vec::new();
        let mut bytes = Vec::new();
        let mut row = 0usize;
        let mut scan = 0usize;
        for fetch in fetches
            .iter()
            .filter(|fetch| fetch.source_line == source_line)
        {
            row = fetch.row;
            scan = fetch.scan;
            cols.push(fetch.col);
            bytes.push(fetch.byte);
        }
        if !bytes.is_empty() {
            out.push(BitmapLineBytesTrace {
                source_line,
                row,
                scan,
                cols,
                bytes,
            });
        }
    }
    out
}

#[derive(Clone)]
struct ActiveBitmapSlot {
    entry_shiftreg: u8,
    loaded_byte: u8,
    dots_per_char: usize,
    shift_period: usize,
    h_chars: usize,
    col: usize,
    row: usize,
    scan: usize,
    source_line: usize,
    y0: usize,
    y1: usize,
    display_enabled: bool,
    char_addr: usize,
    ram_addr: usize,
}

impl ActiveBitmapSlot {
    fn new(
        entry_shiftreg: u8,
        loaded_byte: u8,
        col: usize,
        h_chars: usize,
        row: usize,
        scan: usize,
        source_line: usize,
        y0: usize,
        y1: usize,
        display_enabled: bool,
        char_addr: usize,
        ram_addr: usize,
        ula: &VideoUla,
    ) -> Self {
        Self {
            entry_shiftreg,
            loaded_byte,
            dots_per_char: dots_per_character(ula),
            shift_period: shift_period_dots(ula),
            h_chars,
            col,
            row,
            scan,
            source_line,
            y0,
            y1,
            display_enabled,
            char_addr,
            ram_addr,
        }
    }

    fn advance_dot(&self, shiftreg: u8, dot: usize, ula: &VideoUla) -> u8 {
        if dot == 0 {
            self.loaded_byte
        } else if dot % self.shift_period == 0 {
            ula.shiftreg_next(shiftreg)
        } else {
            shiftreg
        }
    }

    fn end_shiftreg(&self, ula: &VideoUla) -> u8 {
        let mut shiftreg = self.entry_shiftreg;
        for dot in 0..self.dots_per_char {
            shiftreg = self.advance_dot(shiftreg, dot, ula);
        }
        shiftreg
    }
}

#[derive(Clone, Copy)]
#[allow(dead_code)]
struct ActiveBitmapGeometry {
    col: usize,
    h_chars: usize,
    y0: usize,
    y1: usize,
}

fn render_bitmap_slot_span(
    fetched: &ActiveBitmapSlot,
    ula: &VideoUla,
    pixel_start: usize,
    pixel_end: usize,
    pixels: &mut [u8],
) {
    if !fetched.display_enabled || pixel_start >= pixel_end || pixel_start >= fetched.dots_per_char
    {
        return;
    }
    let dots_per_char = fetched.dots_per_char;
    let pixel_width = fetched.h_chars * dots_per_char;
    let mut shiftreg = fetched.entry_shiftreg;

    for dot in 0..pixel_start.min(dots_per_char) {
        shiftreg = fetched.advance_dot(shiftreg, dot, ula);
    }

    for p in pixel_start..pixel_end.min(dots_per_char) {
        shiftreg = fetched.advance_dot(shiftreg, p, ula);
        let rgb = ula.colour_rgb(ula.shiftreg_palette_index(shiftreg));
        let src_x = fetched.col * dots_per_char + p;
        let x0 = src_x * SCREEN_WIDTH / pixel_width.max(1);
        let x1 = ((src_x + 1) * SCREEN_WIDTH / pixel_width.max(1)).max(x0 + 1);
        for y in fetched.y0..fetched.y1.min(SCREEN_HEIGHT) {
            for x in x0..x1.min(SCREEN_WIDTH) {
                let idx = (y * SCREEN_WIDTH + x) * 4;
                if idx + 3 < pixels.len() {
                    pixels[idx] = rgb[0];
                    pixels[idx + 1] = rgb[1];
                    pixels[idx + 2] = rgb[2];
                    pixels[idx + 3] = 0xFF;
                }
            }
        }
    }
}

fn cycle_to_pixel_pos(crtc: &Crtc, ula: &VideoUla, cycle: u32) -> usize {
    let displayed_chars = crtc.h_displayed() as usize;
    let visible_lines = crtc.v_displayed() as usize * (crtc.scanlines_per_row() as usize).max(1);
    let total_cycles_per_line = crtc.cpu_cycles_per_scanline_with_clock(ula.crtc_2mhz()) as usize;
    if displayed_chars == 0 || visible_lines == 0 || total_cycles_per_line == 0 {
        return SCREEN_WIDTH * SCREEN_HEIGHT;
    }

    let visible_cycles_per_line = displayed_chars * crtc_cycles_per_character(ula) as usize;
    let y_scale = (SCREEN_HEIGHT / visible_lines.max(1)).max(1);
    let line = (cycle as usize / total_cycles_per_line).min(visible_lines);
    if line >= visible_lines {
        return SCREEN_WIDTH * SCREEN_HEIGHT;
    }

    let line_cycle = cycle as usize % total_cycles_per_line;
    if line_cycle >= visible_cycles_per_line {
        return (((line + 1) * y_scale) * SCREEN_WIDTH).min(SCREEN_WIDTH * SCREEN_HEIGHT);
    }

    let x = line_cycle * SCREEN_WIDTH / visible_cycles_per_line;
    ((line * y_scale) * SCREEN_WIDTH + x.min(SCREEN_WIDTH - 1)).min(SCREEN_WIDTH * SCREEN_HEIGHT)
}

fn render_segment(
    crtc: &Crtc,
    ula: &VideoUla,
    ram: &[u8],
    pixels: &mut [u8],
    start_pos: usize,
    end_pos: usize,
    bitmap_screen_len: usize,
    blink_on: bool,
) {
    if start_pos >= end_pos {
        return;
    }
    let start_y = start_pos / SCREEN_WIDTH;
    let end_y = (end_pos - 1) / SCREEN_WIDTH;

    for y in start_y..=end_y {
        let x_start = if y == start_y {
            start_pos % SCREEN_WIDTH
        } else {
            0
        };
        let x_end = if y == end_y {
            ((end_pos - 1) % SCREEN_WIDTH) + 1
        } else {
            SCREEN_WIDTH
        };
        if ula.is_teletext() {
            let screen_offset = crtc.screen_start() as usize & 0x3FF;
            teletext::render_scanline_span(
                ram,
                screen_offset,
                pixels,
                SCREEN_WIDTH,
                y,
                x_start,
                x_end,
                blink_on,
            );
        } else {
            render_bitmap_scanline_span(
                crtc,
                ula,
                ram,
                pixels,
                y,
                x_start,
                x_end,
                bitmap_screen_len,
            );
        }
    }
}

fn render_bitmap_scanline_span(
    crtc: &Crtc,
    ula: &VideoUla,
    ram: &[u8],
    pixels: &mut [u8],
    y: usize,
    x_start: usize,
    x_end: usize,
    bitmap_screen_len: usize,
) {
    let ppb = ula.pixels_per_byte() as usize;
    let h_chars = crtc.h_displayed() as usize;
    let v_chars = crtc.v_displayed() as usize;
    let scanlines = (crtc.scanlines_per_row() as usize).max(1);
    if h_chars == 0 || v_chars == 0 {
        return;
    }

    let pixel_width = h_chars * ppb;
    let active_lines = v_chars * scanlines;
    let y_src = y * active_lines.max(1) / SCREEN_HEIGHT.max(1);
    if y_src >= active_lines {
        return;
    }
    if x_start >= x_end || x_start >= SCREEN_WIDTH {
        return;
    }
    let row = y_src / scanlines;
    let scan = y_src % scanlines;
    let base = crtc.screen_start() as usize;
    let mut pixel_buf = [0u8; 8];
    let draw_x_end = x_end.min(SCREEN_WIDTH);
    let src_x_start = x_start * pixel_width / SCREEN_WIDTH.max(1);
    let src_x_end = (draw_x_end * pixel_width).div_ceil(SCREEN_WIDTH.max(1));
    let col_start = src_x_start / ppb;
    let col_end = src_x_end.div_ceil(ppb).min(h_chars);

    for col in col_start..col_end {
        let char_addr = (base + row * h_chars + col) & 0x3FFF;
        let addr = bitmap_byte_addr(crtc, bitmap_screen_len, char_addr, scan);
        let byte = ram[addr];
        ula.decode_byte(byte, &mut pixel_buf[..ppb]);

        let pixel_start = if col == col_start {
            src_x_start.saturating_sub(col * ppb).min(ppb)
        } else {
            0
        };
        let pixel_end = if col + 1 == col_end {
            src_x_end.saturating_sub(col * ppb).min(ppb)
        } else {
            ppb
        };

        for p in pixel_start..pixel_end {
            let rgb = ula.colour_rgb(pixel_buf[p]);
            let src_x = col * ppb + p;
            let pixel_x0 = src_x * SCREEN_WIDTH / pixel_width.max(1);
            let pixel_x1 = ((src_x + 1) * SCREEN_WIDTH / pixel_width.max(1)).max(pixel_x0 + 1);
            let draw_x0 = x_start.max(pixel_x0);
            let draw_x1 = draw_x_end.min(pixel_x1);
            for x in draw_x0..draw_x1 {
                let idx = (y * SCREEN_WIDTH + x) * 4;
                if idx + 3 < pixels.len() {
                    pixels[idx] = rgb[0];
                    pixels[idx + 1] = rgb[1];
                    pixels[idx + 2] = rgb[2];
                    pixels[idx + 3] = 0xFF;
                }
            }
        }
    }
}

fn render_bitmap_full_width_scanline_spans(
    crtc: &Crtc,
    ula: &VideoUla,
    ram: &[u8],
    blink_on: bool,
    bitmap_screen_len: usize,
) -> Vec<ScanlineSpan> {
    let mut spans = Vec::with_capacity(SCREEN_HEIGHT);
    for y in 0..SCREEN_HEIGHT {
        let mut row_pixels = vec![0u8; SCREEN_WIDTH * 4];
        for pixel in row_pixels.chunks_exact_mut(4) {
            pixel[3] = 0xFF;
        }
        render_bitmap_scanline_span_row(
            crtc,
            ula,
            ram,
            &mut row_pixels,
            y,
            0,
            SCREEN_WIDTH,
            bitmap_screen_len,
        );
        if let Some((x0, x1)) = bitmap_cursor_row_range(crtc, ula, blink_on, y) {
            for x in x0..x1.min(SCREEN_WIDTH) {
                let idx = x * 4;
                row_pixels[idx] = 0xFF;
                row_pixels[idx + 1] = 0xFF;
                row_pixels[idx + 2] = 0xFF;
                row_pixels[idx + 3] = 0xFF;
            }
        }
        spans.push(ScanlineSpan {
            y,
            x: 0,
            width: SCREEN_WIDTH,
            pixels: Arc::<[u8]>::from(row_pixels),
        });
    }
    spans
}

fn render_teletext_full_width_scanline_spans(
    crtc: &Crtc,
    ram: &[u8],
    blink_on: bool,
) -> Vec<ScanlineSpan> {
    let screen_offset = crtc.screen_start() as usize & 0x3FF;
    let mut spans = Vec::with_capacity(SCREEN_HEIGHT);

    for y in 0..SCREEN_HEIGHT {
        let mut row_pixels = vec![0u8; SCREEN_WIDTH * 4];
        for pixel in row_pixels.chunks_exact_mut(4) {
            pixel[3] = 0xFF;
        }
        teletext::render_scanline_row(
            ram,
            screen_offset,
            &mut row_pixels,
            SCREEN_WIDTH,
            y,
            0,
            SCREEN_WIDTH,
            blink_on,
        );
        if let Some((x0, x1)) = teletext_cursor_row_range(crtc, blink_on, y) {
            for x in x0..x1.min(SCREEN_WIDTH) {
                let idx = x * 4;
                if idx + 3 < row_pixels.len() {
                    row_pixels[idx] ^= 0xFF;
                    row_pixels[idx + 1] ^= 0xFF;
                    row_pixels[idx + 2] ^= 0xFF;
                    row_pixels[idx + 3] = 0xFF;
                }
            }
        }
        spans.push(ScanlineSpan {
            y,
            x: 0,
            width: SCREEN_WIDTH,
            pixels: Arc::<[u8]>::from(row_pixels),
        });
    }

    spans
}

fn render_bitmap_scanline_span_row(
    crtc: &Crtc,
    ula: &VideoUla,
    ram: &[u8],
    row_pixels: &mut [u8],
    y: usize,
    x_start: usize,
    x_end: usize,
    bitmap_screen_len: usize,
) {
    let ppb = ula.pixels_per_byte() as usize;
    let h_chars = crtc.h_displayed() as usize;
    let v_chars = crtc.v_displayed() as usize;
    let scanlines = (crtc.scanlines_per_row() as usize).max(1);
    if h_chars == 0 || v_chars == 0 {
        return;
    }

    let pixel_width = h_chars * ppb;
    let active_lines = v_chars * scanlines;
    let y_src = y * active_lines.max(1) / SCREEN_HEIGHT.max(1);
    if y_src >= active_lines || x_start >= x_end || x_start >= SCREEN_WIDTH {
        return;
    }

    let row = y_src / scanlines;
    let scan = y_src % scanlines;
    let base = crtc.screen_start() as usize;
    let draw_x_end = x_end.min(SCREEN_WIDTH);
    let src_x_start = x_start * pixel_width / SCREEN_WIDTH.max(1);
    let src_x_end = (draw_x_end * pixel_width).div_ceil(SCREEN_WIDTH.max(1));
    let col_start = src_x_start / ppb;
    let col_end = src_x_end.div_ceil(ppb).min(h_chars);
    let mut pixel_buf = [0u8; 8];

    for col in col_start..col_end {
        let char_addr = (base + row * h_chars + col) & 0x3FFF;
        let addr = bitmap_byte_addr(crtc, bitmap_screen_len, char_addr, scan);
        let byte = ram[addr];
        ula.decode_byte(byte, &mut pixel_buf[..ppb]);

        let pixel_start = if col == col_start {
            src_x_start.saturating_sub(col * ppb).min(ppb)
        } else {
            0
        };
        let pixel_end = if col + 1 == col_end {
            src_x_end.saturating_sub(col * ppb).min(ppb)
        } else {
            ppb
        };

        for p in pixel_start..pixel_end {
            let rgb = ula.colour_rgb(pixel_buf[p]);
            let src_x = col * ppb + p;
            let pixel_x0 = src_x * SCREEN_WIDTH / pixel_width.max(1);
            let pixel_x1 = ((src_x + 1) * SCREEN_WIDTH / pixel_width.max(1)).max(pixel_x0 + 1);
            let draw_x0 = x_start.max(pixel_x0);
            let draw_x1 = draw_x_end.min(pixel_x1);
            for x in draw_x0..draw_x1 {
                let idx = x * 4;
                if idx + 3 < row_pixels.len() {
                    row_pixels[idx] = rgb[0];
                    row_pixels[idx + 1] = rgb[1];
                    row_pixels[idx + 2] = rgb[2];
                    row_pixels[idx + 3] = 0xFF;
                }
            }
        }
    }
}

fn bitmap_cursor_row_range(
    crtc: &Crtc,
    ula: &VideoUla,
    blink_on: bool,
    y: usize,
) -> Option<(usize, usize)> {
    if !cursor_visible(crtc.cursor_mode(), blink_on) {
        return None;
    }

    let h_chars = crtc.h_displayed() as usize;
    let v_chars = crtc.v_displayed() as usize;
    let scanlines = (crtc.scanlines_per_row() as usize).max(1);
    let ppb = ula.pixels_per_byte() as usize;
    if h_chars == 0 || v_chars == 0 {
        return None;
    }

    let char_offset = crtc.cursor_pos().wrapping_sub(crtc.screen_start()) as usize & 0x3FFF;
    let cur_row = char_offset / h_chars;
    let cur_col = char_offset % h_chars;
    if cur_row >= v_chars {
        return None;
    }

    let pixel_width = h_chars * ppb;
    let active_lines = v_chars * scanlines;
    let start_scan = crtc.cursor_start_line() as usize;
    let end_scan = crtc.cursor_end_line() as usize;

    for scan in start_scan..=end_scan {
        if scan >= scanlines {
            break;
        }
        let y_src = cur_row * scanlines + scan;
        let y0 = y_src * SCREEN_HEIGHT / active_lines.max(1);
        let y1 = ((y_src + 1) * SCREEN_HEIGHT / active_lines.max(1)).max(y0 + 1);
        if (y0..y1.min(SCREEN_HEIGHT)).contains(&y) {
            let start_src_x = cur_col * ppb;
            let end_src_x = start_src_x + ppb;
            let x0 = start_src_x * SCREEN_WIDTH / pixel_width.max(1);
            let x1 = (end_src_x * SCREEN_WIDTH).div_ceil(pixel_width.max(1));
            return Some((x0, x1.max(x0 + 1)));
        }
    }

    None
}

fn teletext_cursor_row_range(crtc: &Crtc, blink_on: bool, y: usize) -> Option<(usize, usize)> {
    use teletext::{CELL_H, CELL_W, COLS, ROWS};
    if !cursor_visible(crtc.cursor_mode(), blink_on) {
        return None;
    }

    let offset = crtc.cursor_pos().wrapping_sub(crtc.screen_start()) as usize & 0x3FF;
    let cur_col = offset % COLS;
    let cur_row = offset / COLS;
    if cur_row >= ROWS {
        return None;
    }

    let stored_rows = (CELL_H / 2).max(1);
    let start_scan = (crtc.cursor_start_line() as usize).min(stored_rows - 1);
    let end_scan = (crtc.cursor_end_line() as usize)
        .min(stored_rows - 1)
        .max(start_scan);
    let logical_width = COLS * CELL_W;
    let logical_x0 = cur_col * CELL_W;
    let logical_x1 = logical_x0 + CELL_W;
    let x0 = logical_x0 * SCREEN_WIDTH / logical_width.max(1);
    let x1 = (logical_x1 * SCREEN_WIDTH / logical_width.max(1))
        .max(x0 + 1)
        .min(SCREEN_WIDTH);
    let y0 = cur_row * CELL_H + start_scan * 2;
    let y1 = (cur_row * CELL_H + ((end_scan + 1) * 2)).min(SCREEN_HEIGHT);
    if (y0..y1).contains(&y) {
        Some((x0, x1))
    } else {
        None
    }
}

#[allow(dead_code)]
fn render_bitmap_source_line_span(
    crtc: &Crtc,
    ula: &VideoUla,
    ram: &[u8],
    pixels: &mut [u8],
    source_line: usize,
    src_x_start: usize,
    src_x_end: usize,
    y0: usize,
    y1: usize,
    bitmap_screen_len: usize,
) {
    let ppb = ula.pixels_per_byte() as usize;
    let h_chars = crtc.h_displayed() as usize;
    let v_chars = crtc.v_displayed() as usize;
    let scanlines = (crtc.scanlines_per_row() as usize).max(1);
    if h_chars == 0 || v_chars == 0 || src_x_start >= src_x_end {
        return;
    }

    let active_lines = v_chars * scanlines;
    if source_line >= active_lines {
        return;
    }

    let row = source_line / scanlines;
    let scan = source_line % scanlines;
    let base = crtc.screen_start() as usize;
    let pixel_width = h_chars * ppb;
    let mut pixel_buf = [0u8; 8];
    let col_start = (src_x_start / ppb).min(h_chars);
    let col_end = src_x_end.div_ceil(ppb).min(h_chars);

    for col in col_start..col_end {
        let char_addr = (base + row * h_chars + col) & 0x3FFF;
        let addr = bitmap_byte_addr(crtc, bitmap_screen_len, char_addr, scan);
        let byte = ram[addr];
        ula.decode_byte(byte, &mut pixel_buf[..ppb]);

        let pixel_start = if col == col_start {
            src_x_start.saturating_sub(col * ppb).min(ppb)
        } else {
            0
        };
        let pixel_end = if col + 1 == col_end {
            src_x_end.saturating_sub(col * ppb).min(ppb)
        } else {
            ppb
        };

        for p in pixel_start..pixel_end {
            let rgb = ula.colour_rgb(pixel_buf[p]);
            let src_x = col * ppb + p;
            let x0 = src_x * SCREEN_WIDTH / pixel_width.max(1);
            let x1 = ((src_x + 1) * SCREEN_WIDTH / pixel_width.max(1)).max(x0 + 1);
            for y in y0..y1.min(SCREEN_HEIGHT) {
                for x in x0..x1.min(SCREEN_WIDTH) {
                    let idx = (y * SCREEN_WIDTH + x) * 4;
                    if idx + 3 < pixels.len() {
                        pixels[idx] = rgb[0];
                        pixels[idx + 1] = rgb[1];
                        pixels[idx + 2] = rgb[2];
                        pixels[idx + 3] = 0xFF;
                    }
                }
            }
        }
    }
}

fn render_bitmap(
    crtc: &Crtc,
    ula: &VideoUla,
    ram: &[u8],
    pixels: &mut [u8],
    bitmap_screen_len: usize,
) {
    let ppb = ula.pixels_per_byte() as usize;
    let h_chars = crtc.h_displayed() as usize;
    let v_chars = crtc.v_displayed() as usize;
    let scanlines = (crtc.scanlines_per_row() as usize).max(1);

    if h_chars == 0 || v_chars == 0 {
        return;
    }

    // CRTC screen_start is a character address; each character occupies 8 bytes.
    // RAM address = ((screen_start + row*h_chars + col) << 3) | scanline
    let base = crtc.screen_start() as usize;

    // Active pixel columns and rows
    let pixel_width = h_chars * ppb; // e.g. 80*8=640 (Mode0), 80*4=320 (Mode1)
    let active_lines = v_chars * scanlines; // e.g. 32*8=256

    let mut pixel_buf = [0u8; 8];

    for row in 0..v_chars {
        for scan in 0..scanlines {
            let y_src = row * scanlines + scan;
            let y0 = y_src * SCREEN_HEIGHT / active_lines.max(1);
            let y1 = ((y_src + 1) * SCREEN_HEIGHT / active_lines.max(1)).max(y0 + 1);

            for col in 0..h_chars {
                // Each character cell's 8 scanlines are laid out contiguously in RAM.
                // The CRTC character address is 14-bit and wraps at 0x3FFF — this is
                // what makes hardware scrolling work (screen_start increments, address wraps).
                let char_addr = (base + row * h_chars + col) & 0x3FFF;
                let addr = bitmap_byte_addr(crtc, bitmap_screen_len, char_addr, scan);
                let byte = ram[addr];

                ula.decode_byte(byte, &mut pixel_buf[..ppb]);

                for p in 0..ppb {
                    let rgb = ula.colour_rgb(pixel_buf[p]);
                    let src_x = col * ppb + p;
                    let x0 = src_x * SCREEN_WIDTH / pixel_width.max(1);
                    let x1 = ((src_x + 1) * SCREEN_WIDTH / pixel_width.max(1)).max(x0 + 1);
                    for y in y0..y1.min(SCREEN_HEIGHT) {
                        for x in x0..x1.min(SCREEN_WIDTH) {
                            let idx = (y * SCREEN_WIDTH + x) * 4;
                            if idx + 3 < pixels.len() {
                                pixels[idx] = rgb[0];
                                pixels[idx + 1] = rgb[1];
                                pixels[idx + 2] = rgb[2];
                                pixels[idx + 3] = 0xFF;
                            }
                        }
                    }
                }
            }
        }
    }
}
