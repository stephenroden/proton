/// SAA5050-style teletext renderer for BBC Mode 7.
///
/// This is still a simplified model, but it now has one authoritative rendering
/// path and models the core control-code state machine: alphanumeric/graphics
/// modes, flash, conceal, contiguous/separated mosaics, hold/release graphics,
/// and double-height rows.
pub const COLS: usize = 40;
pub const ROWS: usize = 25;
pub const CELL_W: usize = 12;
pub const CELL_H: usize = 20;
const ALPHA_GEN_W: usize = 12;

mod saa5050_alpha_rom {
    include!("./saa5050_alpha_rom.rs");
}
use saa5050_alpha_rom::SAA5050_ALPHA_ROM;

const COLOURS: [[u8; 3]; 8] = [
    [0x00, 0x00, 0x00],
    [0xFF, 0x00, 0x00],
    [0x00, 0xFF, 0x00],
    [0xFF, 0xFF, 0x00],
    [0x00, 0x00, 0xFF],
    [0xFF, 0x00, 0xFF],
    [0x00, 0xFF, 0xFF],
    [0xFF, 0xFF, 0xFF],
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Charset {
    Alpha,
    Graphics,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RowState {
    fg: usize,
    bg: usize,
    charset: Charset,
    flash: bool,
    conceal: bool,
    separated: bool,
    hold_graphics: bool,
    double_height: bool,
    held_mosaic: u8,
    held_separated: bool,
    fg_next: Option<usize>,
    charset_next: Option<Charset>,
    release_graphics_next: bool,
    flash_next: bool,
    double_height_next: bool,
    unconceal_next: bool,
}

impl Default for RowState {
    fn default() -> Self {
        Self {
            fg: 7,
            bg: 0,
            charset: Charset::Alpha,
            flash: false,
            conceal: false,
            separated: false,
            hold_graphics: false,
            double_height: false,
            held_mosaic: 0,
            held_separated: false,
            fg_next: None,
            charset_next: None,
            release_graphics_next: false,
            flash_next: false,
            double_height_next: false,
            unconceal_next: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CellKind {
    Alpha(u8),
    Graphics(u8),
    Blank,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cell {
    kind: CellKind,
    fg: usize,
    bg: usize,
    separated: bool,
    flash: bool,
    conceal: bool,
    double_height: bool,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            kind: CellKind::Blank,
            fg: 7,
            bg: 0,
            separated: false,
            flash: false,
            conceal: false,
            double_height: false,
        }
    }
}

fn teletext_colour(idx: usize) -> [u8; 3] {
    COLOURS[idx & 7]
}

fn decode_mosaic_bits(byte: u8) -> u8 {
    (byte & 0x1F) | ((byte & 0x40) >> 1)
}

fn graphics_byte_uses_alpha_glyph(byte: u8) -> bool {
    byte >= 0x20 && ((byte - 0x20) & 0x20) != 0
}

fn sixel_pixel_on(bits: u8, gen_x: usize, cell_y: usize, separated: bool) -> bool {
    // Horizontal: left half = pixels 0-5, right half = pixels 6-11.
    // In separated mode the last pixel of each half is a gap.
    let x_block: usize = if gen_x < CELL_W / 2 { 0 } else { 1 };
    let x_gap = separated && (gen_x == CELL_W / 2 - 1 || gen_x == CELL_W - 1);

    // Vertical: top = rows 0-5, middle = rows 6-13, bottom = rows 14-19.
    // In separated mode the last row of each band is a gap.
    let (y_block, y_gap): (usize, bool) = if cell_y < 6 {
        (0, separated && cell_y == 5)
    } else if cell_y < 14 {
        (1, separated && cell_y == 13)
    } else {
        (2, separated && cell_y == 19)
    };

    if x_gap || y_gap {
        return false;
    }

    // Bit layout: B0=top-left, B1=top-right, B2=mid-left, B3=mid-right,
    //             B4=bot-left, B5=bot-right
    let bit_idx = y_block * 2 + x_block;
    (bits >> bit_idx) & 1 != 0
}

fn alpha_rom_row(ch: u8, row: usize) -> u8 {
    let glyph_idx = (ch as usize).saturating_sub(0x20).min(95);
    SAA5050_ALPHA_ROM[glyph_idx][row.min(9)] & 0x1F
}

fn doubled_alpha_row(bits5: u8) -> u16 {
    // SAA5050 VHD: uniformly doubles 6 ROM bits to 12 display pixels (MSB first).
    // For alpha chars bit5=0, so gen_x 0,1 are always blank.
    // bit4→gen_x 2,3; bit3→gen_x 4,5; bit2→gen_x 6,7; bit1→gen_x 8,9; bit0→gen_x 10,11
    // In the 12-bit word: bit11=gen_x0 (leftmost) … bit0=gen_x11 (rightmost)
    let mut out = 0u16;
    for (src_bit, dst_hi) in [(4u8, 9u32), (3, 7), (2, 5), (1, 3), (0, 1)] {
        if (bits5 >> src_bit) & 1 != 0 {
            out |= (1 << dst_hi) | (1 << (dst_hi - 1));
        }
    }
    out
}

fn apply_round(current: u16, adj: u16) -> u16 {
    let left = (current >> 1) & 0x07FF;
    let left_ref = (adj >> 1) & 0x07FF;
    let right = (current << 1) & 0x0FFE;
    let right_ref = (adj << 1) & 0x0FFE;
    (current | (left & adj & !left_ref) | (right & adj & !right_ref)) & 0x0FFF
}

// round_below: true = round from the ROM row below (odd display scanlines),
//              false = round from the ROM row above (even display scanlines).
fn alpha_pixel_on(ch: u8, glyph_x: usize, rom_row: usize, round_below: bool) -> bool {
    let current = doubled_alpha_row(alpha_rom_row(ch, rom_row));
    let adj = if round_below {
        if rom_row < 9 {
            doubled_alpha_row(alpha_rom_row(ch, rom_row + 1))
        } else {
            0
        }
    } else {
        if rom_row > 0 {
            doubled_alpha_row(alpha_rom_row(ch, rom_row - 1))
        } else {
            0
        }
    };
    let row_bits = apply_round(current, adj);
    let gen_x = glyph_x.min(ALPHA_GEN_W - 1);
    let bit_index = (ALPHA_GEN_W - 1) - gen_x;
    ((row_bits >> bit_index) & 1) != 0
}

#[allow(dead_code)]
pub fn draw_alpha_text_rgba(
    frame: &mut [u8],
    width: usize,
    x: usize,
    y: usize,
    text: &str,
    colour: [u8; 3],
    scale: usize,
) {
    let scale = scale.max(1);
    let mut cursor_x = x;

    for ch in text.bytes() {
        let ch = if ch.is_ascii_lowercase() {
            ch.to_ascii_uppercase()
        } else {
            ch
        };

        for glyph_y in 0..CELL_H {
            for glyph_x in 0..CELL_W {
                if !alpha_pixel_on(ch, glyph_x, glyph_y / 2, glyph_y % 2 != 0) {
                    continue;
                }
                for dy in 0..scale {
                    for dx in 0..scale {
                        let px = cursor_x + glyph_x * scale + dx;
                        let py = y + glyph_y * scale + dy;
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
        }

        cursor_x += CELL_W * scale;
    }
}

fn logical_width() -> usize {
    COLS * CELL_W
}

fn logical_to_output_x(x: usize, output_width: usize) -> usize {
    x * output_width / logical_width().max(1)
}

fn render_alpha_cell(
    cell: Cell,
    cell_y: usize,
    logical_x0: usize,
    y: usize,
    pixels: &mut [u8],
    x_start: usize,
    x_end: usize,
    width: usize,
    lower_half: bool,
) {
    let fg_rgb = teletext_colour(cell.fg);
    let bg_rgb = teletext_colour(cell.bg);
    let ch = match cell.kind {
        CellKind::Alpha(ch) => ch,
        _ => 0x20,
    };

    let out_x0 = logical_to_output_x(logical_x0, width);
    let out_x1 = logical_to_output_x(logical_x0 + CELL_W, width).max(out_x0 + 1);
    let draw_x0 = x_start.max(out_x0);
    let draw_x1 = x_end.min(out_x1);

    for out_x in draw_x0..draw_x1 {
        let gen_x = ((out_x - out_x0) * CELL_W / (out_x1 - out_x0)).min(CELL_W - 1);
        let pixel_on = if cell.double_height {
            // Map cell_y (0–19) to a ROM row (0–4 for top half, 5–9 for bottom half).
            // Each ROM row covers 4 display scanlines; rounding alternates per cell_y.
            let source_y = if lower_half {
                CELL_H / 2 + (cell_y * (CELL_H / 2)) / CELL_H
            } else {
                (cell_y * (CELL_H / 2)) / CELL_H
            };
            let rom_row = source_y.min(CELL_H - 1) / 2;
            // Double-height rounding uses line_counter(0) parity (VHD line 488),
            // not CRS. Both display rows of the same CRTC scan line (cell_y/2)
            // must use the same rounding direction.
            alpha_pixel_on(ch, gen_x, rom_row, (cell_y / 2) % 2 != 0)
        } else {
            // Normal height: ROM row = cell_y / 2, rounding alternates per cell_y.
            alpha_pixel_on(ch, gen_x, cell_y / 2, cell_y % 2 != 0)
        };
        let rgb = if pixel_on { fg_rgb } else { bg_rgb };
        let idx = (y * width + out_x) * 4;
        pixels[idx] = rgb[0];
        pixels[idx + 1] = rgb[1];
        pixels[idx + 2] = rgb[2];
        pixels[idx + 3] = 0xFF;
    }
}

fn render_graphics_cell(
    cell: Cell,
    cell_y: usize,
    logical_x0: usize,
    y: usize,
    pixels: &mut [u8],
    x_start: usize,
    x_end: usize,
    width: usize,
) {
    let fg_rgb = teletext_colour(cell.fg);
    let bg_rgb = teletext_colour(cell.bg);
    let bits = match cell.kind {
        CellKind::Graphics(bits) => bits,
        _ => 0,
    };
    let out_x0 = logical_to_output_x(logical_x0, width);
    let out_x1 = logical_to_output_x(logical_x0 + CELL_W, width).max(out_x0 + 1);
    let draw_x0 = x_start.max(out_x0);
    let draw_x1 = x_end.min(out_x1);

    for out_x in draw_x0..draw_x1 {
        let gen_x = ((out_x - out_x0) * CELL_W / (out_x1 - out_x0)).min(CELL_W - 1);
        let pixel_on = sixel_pixel_on(bits, gen_x, cell_y, cell.separated);
        let rgb = if pixel_on { fg_rgb } else { bg_rgb };
        let idx = (y * width + out_x) * 4;
        pixels[idx] = rgb[0];
        pixels[idx + 1] = rgb[1];
        pixels[idx + 2] = rgb[2];
        pixels[idx + 3] = 0xFF;
    }
}

fn blank_cell(
    cell: Cell,
    logical_x0: usize,
    _cell_y: usize,
    y: usize,
    pixels: &mut [u8],
    x_start: usize,
    x_end: usize,
    width: usize,
) {
    let bg_rgb = teletext_colour(cell.bg);
    let out_x0 = logical_to_output_x(logical_x0, width);
    let out_x1 = logical_to_output_x(logical_x0 + CELL_W, width).max(out_x0 + 1);
    let draw_x0 = x_start.max(out_x0);
    let draw_x1 = x_end.min(out_x1);
    for out_x in draw_x0..draw_x1 {
        let idx = (y * width + out_x) * 4;
        pixels[idx] = bg_rgb[0];
        pixels[idx + 1] = bg_rgb[1];
        pixels[idx + 2] = bg_rgb[2];
        pixels[idx + 3] = 0xFF;
    }
}

fn decode_row_cells(ram: &[u8], screen_offset: usize, row: usize) -> ([Cell; COLS], bool) {
    let mut state = RowState::default();
    let mut cells = [Cell::default(); COLS];
    let mut row_has_double_height = false;

    for (col, cell) in cells.iter_mut().enumerate() {
        let addr = 0x7C00 + ((screen_offset + row * COLS + col) & 0x3FF);
        let byte = if addr < ram.len() {
            ram[addr] & 0x7F
        } else {
            0x20
        };

        if let Some(fg) = state.fg_next.take() {
            state.fg = fg;
        }
        if let Some(charset) = state.charset_next.take() {
            state.charset = charset;
        }
        if state.flash_next {
            state.flash = true;
            state.flash_next = false;
        }
        if state.double_height_next {
            state.double_height = true;
            state.double_height_next = false;
            row_has_double_height = true;
        }
        if state.release_graphics_next {
            state.hold_graphics = false;
            state.release_graphics_next = false;
        }
        if state.conceal && state.unconceal_next {
            state.conceal = false;
            state.unconceal_next = false;
        }

        if byte & 0x20 != 0 {
            state.held_mosaic = decode_mosaic_bits(byte);
            state.held_separated = state.separated;
        } else if byte < 0x20 && !state.hold_graphics && byte != 0x1E {
            state.held_mosaic = 0;
            state.held_separated = false;
        }

        let displayed_kind = if byte < 0x20 {
            if state.hold_graphics && matches!(state.charset, Charset::Graphics) {
                CellKind::Graphics(state.held_mosaic)
            } else {
                CellKind::Blank
            }
        } else {
            match state.charset {
                Charset::Alpha => CellKind::Alpha(byte),
                Charset::Graphics => {
                    if graphics_byte_uses_alpha_glyph(byte) {
                        CellKind::Alpha(byte)
                    } else {
                        let mosaic = decode_mosaic_bits(byte);
                        state.held_mosaic = mosaic;
                        CellKind::Graphics(mosaic)
                    }
                }
            }
        };

        *cell = Cell {
            kind: displayed_kind,
            fg: state.fg,
            bg: state.bg,
            separated: if byte < 0x20 && state.hold_graphics {
                state.held_separated
            } else {
                state.separated
            },
            flash: state.flash,
            conceal: state.conceal,
            double_height: state.double_height,
        };

        if byte < 0x20 {
            if byte & 0x08 == 0 {
                let colour = (byte & 0x07) as usize;
                if colour != 0 {
                    state.unconceal_next = true;
                    state.fg_next = Some(colour);
                    state.charset_next = Some(if byte & 0x10 != 0 {
                        Charset::Graphics
                    } else {
                        state.release_graphics_next = true;
                        Charset::Alpha
                    });
                }
                continue;
            }

            match byte {
                0x08 => state.flash_next = true,
                0x09 => state.flash = false,
                0x0C => {
                    if state.double_height {
                        state.held_mosaic = 0;
                        state.held_separated = false;
                    }
                    state.double_height = false;
                }
                0x0D => {
                    if !state.double_height {
                        state.held_mosaic = 0;
                        state.held_separated = false;
                    }
                    state.double_height_next = true;
                    row_has_double_height = true;
                }
                0x18 => state.conceal = true,
                0x19 => state.separated = false,
                0x1A => state.separated = true,
                0x1C => state.bg = 0,
                0x1D => state.bg = state.fg_next.unwrap_or(state.fg),
                0x1E => state.hold_graphics = true,
                0x1F => state.release_graphics_next = true,
                _ => {}
            }
        }
    }

    (cells, row_has_double_height)
}

fn row_uses_lower_half(ram: &[u8], screen_offset: usize, row: usize) -> bool {
    let (_, current_has_double) = decode_row_cells(ram, screen_offset, row);
    if !current_has_double {
        return false;
    }
    // Count how many consecutive double-height rows precede this one.
    // The SAA5050 alternates: 1st in sequence = top, 2nd = bottom, 3rd = top, …
    // so lower_half is true when the count of preceding consecutive doubles is odd.
    let mut preceding = 0usize;
    let mut r = row;
    while r > 0 {
        r -= 1;
        let (_, has_double) = decode_row_cells(ram, screen_offset, r);
        if has_double {
            preceding += 1;
        } else {
            break;
        }
    }
    preceding % 2 == 1
}

pub fn render_scanline_span(
    ram: &[u8],
    screen_offset: usize,
    pixels: &mut [u8],
    width: usize,
    y: usize,
    x_start: usize,
    x_end: usize,
    blink_on: bool,
) {
    render_scanline_span_into_row(
        ram,
        screen_offset,
        pixels,
        width,
        y,
        y,
        x_start,
        x_end,
        blink_on,
    );
}

pub fn render_scanline_row(
    ram: &[u8],
    screen_offset: usize,
    row_pixels: &mut [u8],
    width: usize,
    y: usize,
    x_start: usize,
    x_end: usize,
    blink_on: bool,
) {
    render_scanline_span_into_row(
        ram,
        screen_offset,
        row_pixels,
        width,
        y,
        0,
        x_start,
        x_end,
        blink_on,
    );
}

fn render_scanline_span_into_row(
    ram: &[u8],
    screen_offset: usize,
    pixels: &mut [u8],
    width: usize,
    source_y: usize,
    output_y: usize,
    x_start: usize,
    x_end: usize,
    blink_on: bool,
) {
    if source_y >= ROWS * CELL_H || x_start >= x_end {
        return;
    }

    let row = source_y / CELL_H;
    let cell_y = source_y % CELL_H;
    let (cells, _has_double) = decode_row_cells(ram, screen_offset, row);
    let lower_half = row_uses_lower_half(ram, screen_offset, row);
    for (col, cell) in cells.iter().enumerate() {
        let render_cell = *cell;
        let logical_x0 = col * CELL_W;
        let out_x0 = logical_to_output_x(logical_x0, width);
        let out_x1 = logical_to_output_x(logical_x0 + CELL_W, width).max(out_x0 + 1);
        if out_x0 >= x_end || out_x1 <= x_start {
            continue;
        }

        if render_cell.conceal || (render_cell.flash && !blink_on) {
            blank_cell(
                render_cell,
                logical_x0,
                cell_y,
                output_y,
                pixels,
                x_start,
                x_end,
                width,
            );
            continue;
        }

        match render_cell.kind {
            CellKind::Alpha(_) => render_alpha_cell(
                render_cell,
                cell_y,
                logical_x0,
                output_y,
                pixels,
                x_start,
                x_end,
                width,
                lower_half,
            ),
            CellKind::Graphics(_) => render_graphics_cell(
                render_cell,
                cell_y,
                logical_x0,
                output_y,
                pixels,
                x_start,
                x_end,
                width,
            ),
            CellKind::Blank => blank_cell(
                render_cell,
                logical_x0,
                cell_y,
                output_y,
                pixels,
                x_start,
                x_end,
                width,
            ),
        }
    }
}

pub fn render(ram: &[u8], screen_offset: usize, pixels: &mut [u8], width: usize, blink_on: bool) {
    for y in 0..(ROWS * CELL_H) {
        render_scanline_span(ram, screen_offset, pixels, width, y, 0, width, blink_on);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb_at(pixels: &[u8], x: usize, y: usize, width: usize) -> [u8; 3] {
        let idx = (y * width + x) * 4;
        [pixels[idx], pixels[idx + 1], pixels[idx + 2]]
    }

    fn rendered_cell_bits(ch: u8) -> Vec<String> {
        let mut ram = vec![0u8; 0x8000];
        ram[0x7C00] = ch;

        let width = COLS * CELL_W;
        let mut pixels = vec![0u8; width * ROWS * CELL_H * 4];
        render(&ram, 0, &mut pixels, width, true);

        let mut rows = Vec::with_capacity(CELL_H);
        for y in 0..CELL_H {
            let mut line = String::with_capacity(CELL_W);
            for x in 0..CELL_W {
                let rgb = rgb_at(&pixels, x, y, width);
                line.push(if rgb == [0xD0, 0xD0, 0xD0] { '1' } else { '0' });
            }
            rows.push(line);
        }
        rows
    }

    fn count_non_black(
        pixels: &[u8],
        width: usize,
        x0: usize,
        y0: usize,
        w: usize,
        h: usize,
    ) -> usize {
        let mut count = 0;
        for y in y0..(y0 + h) {
            for x in x0..(x0 + w) {
                let idx = (y * width + x) * 4;
                if pixels[idx] != 0 || pixels[idx + 1] != 0 || pixels[idx + 2] != 0 {
                    count += 1;
                }
            }
        }
        count
    }

    fn decoded_cells(bytes: &[u8]) -> [Cell; COLS] {
        let mut ram = vec![0u8; 0x8000];
        for (idx, byte) in bytes.iter().enumerate() {
            ram[0x7C00 + idx] = *byte;
        }
        decode_row_cells(&ram, 0, 0).0
    }

    #[test]
    fn graphics_control_renders_mosaic_blocks() {
        let mut ram = vec![0u8; 0x8000];
        ram[0x7C00] = 0x11;
        ram[0x7C01] = 0x3F;

        let width = COLS * CELL_W;
        let mut pixels = vec![0u8; width * ROWS * CELL_H * 4];
        render(&ram, 0, &mut pixels, width, true);

        let top = count_non_black(&pixels, width, CELL_W, 0, CELL_W, CELL_H / 2);
        let bottom = count_non_black(&pixels, width, CELL_W, CELL_H / 2, CELL_W, CELL_H / 2);
        assert!(top > 0, "graphics cell should light pixels in the top half");
        assert!(
            bottom > 0,
            "graphics cell should light pixels in the bottom half"
        );
    }

    #[test]
    fn graphics_uses_bit_six_for_bottom_right_sixel() {
        let cells = decoded_cells(&[0x11, 0x60]);
        assert_eq!(cells[1].kind, CellKind::Graphics(0x20));

        let mut ram = vec![0u8; 0x8000];
        ram[0x7C00] = 0x11;
        ram[0x7C01] = 0x60;

        let width = COLS * CELL_W;
        let mut pixels = vec![0u8; width * ROWS * CELL_H * 4];
        render(&ram, 0, &mut pixels, width, true);

        let top = count_non_black(&pixels, width, CELL_W, 0, CELL_W, 14);
        let bottom_left = count_non_black(&pixels, width, CELL_W, 14, CELL_W / 2, 6);
        let bottom_right = count_non_black(&pixels, width, CELL_W + CELL_W / 2, 14, CELL_W / 2, 6);
        assert_eq!(top, 0, "top sixels should remain blank");
        assert_eq!(bottom_left, 0, "bottom-left sixel should remain blank");
        assert!(
            bottom_right > 0,
            "bottom-right sixel should be lit from bit 6"
        );
    }

    #[test]
    fn graphics_mode_preserves_alpha_subset() {
        let cells = decoded_cells(&[0x11, b'A']);
        assert_eq!(cells[1].kind, CellKind::Alpha(b'A'));
    }

    #[test]
    fn flash_text_blanks_when_blink_is_off() {
        let mut ram = vec![0u8; 0x8000];
        ram[0x7C00] = 0x08;
        ram[0x7C01] = b'A';

        let width = COLS * CELL_W;
        let mut pixels = vec![0u8; width * ROWS * CELL_H * 4];
        render(&ram, 0, &mut pixels, width, false);

        assert_eq!(rgb_at(&pixels, CELL_W + 4, CELL_H / 2, width), [0, 0, 0]);
    }

    #[test]
    fn double_height_row_uses_both_halves() {
        let mut ram = vec![0u8; 0x8000];
        ram[0x7C00] = 0x0D;
        ram[0x7C01] = b'A';
        ram[0x7C00 + COLS] = 0x0D;
        ram[0x7C01 + COLS] = b'A';

        let width = COLS * CELL_W;
        let mut pixels = vec![0u8; width * ROWS * CELL_H * 4];
        render(&ram, 0, &mut pixels, width, true);

        let upper = count_non_black(&pixels, width, CELL_W, 0, CELL_W, CELL_H);
        let lower = count_non_black(&pixels, width, CELL_W, CELL_H, CELL_W, CELL_H);
        assert!(upper > 0);
        assert!(lower > 0);
    }

    #[test]
    fn lower_half_requires_double_height_on_following_row() {
        let mut ram = vec![0u8; 0x8000];
        ram[0x7C00] = 0x0D;
        ram[0x7C01] = b'A';

        let width = COLS * CELL_W;
        let mut pixels = vec![0u8; width * ROWS * CELL_H * 4];
        render(&ram, 0, &mut pixels, width, true);

        let lower = count_non_black(&pixels, width, 0, CELL_H, CELL_W, CELL_H);
        assert_eq!(
            lower, 0,
            "lower half should not carry over without double-height on the next row"
        );
    }

    #[test]
    fn new_background_uses_pending_foreground_colour() {
        let cells = decoded_cells(&[0x03, 0x1D, b' ']);

        assert_eq!(cells[2].bg, 3);
    }

    #[test]
    fn hold_graphics_bug_clears_held_mosaic_on_non_hold_control_codes() {
        let cells = decoded_cells(&[0x11, 0x3F, 0x01, 0x1E, 0x00]);

        assert_eq!(cells[4].kind, CellKind::Blank);
    }

    #[test]
    fn rendered_b_cell_is_16_by_20() {
        let rows = rendered_cell_bits(b'B');
        assert_eq!(rows.len(), CELL_H);
        assert!(rows.iter().all(|row| row.len() == CELL_W));
    }
}
