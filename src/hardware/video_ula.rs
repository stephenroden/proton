/// BBC Video ULA — controls screen mode, palette, and clock select
pub struct VideoUla {
    pub control: u8,
    pub palette: [u8; 16],
    pub actual_palette: [u8; 16],
    /// Precomputed decode table for the current control register.
    /// `decode_cache[byte]` holds the logical palette indices for all 8 pixel
    /// slots; only the first `pixels_per_byte()` entries are valid.
    decode_cache: Box<[[u8; 8]; 256]>,
}

impl Clone for VideoUla {
    fn clone(&self) -> Self {
        let mut cloned = Self::new();
        cloned.control = self.control;
        cloned.palette = self.palette;
        cloned.actual_palette = self.actual_palette;
        cloned.rebuild_decode_cache();
        cloned
    }
}

/// Logical colours → physical colours (ULA palette register mapping)
/// Physical colour bits: GBGR (inverted) in hardware
pub const PHYSICAL_COLOURS: [[u8; 3]; 8] = [
    [0x00, 0x00, 0x00], // 0 Black
    [0xFF, 0x00, 0x00], // 1 Red
    [0x00, 0xFF, 0x00], // 2 Green
    [0xFF, 0xFF, 0x00], // 3 Yellow
    [0x00, 0x00, 0xFF], // 4 Blue
    [0xFF, 0x00, 0xFF], // 5 Magenta
    [0x00, 0xFF, 0xFF], // 6 Cyan
    [0xFF, 0xFF, 0xFF], // 7 White
];

impl VideoUla {
    pub fn new() -> Self {
        let mut ula = Self {
            control: 0,
            palette: [0u8; 16],
            actual_palette: [0u8; 16],
            decode_cache: Box::new([[0u8; 8]; 256]),
        };
        ula.rebuild_decode_cache();
        ula
    }

    pub fn reset(&mut self) {
        self.control = 0;
        self.palette = [0u8; 16];
        self.actual_palette = [0u8; 16];
        self.rebuild_decode_cache();
    }

    pub fn write_control(&mut self, val: u8) {
        let old_flash = self.control & 0x01 != 0;
        self.control = val;
        let new_flash = self.control & 0x01 != 0;
        if old_flash != new_flash {
            self.recompute_palette();
        }
        self.rebuild_decode_cache();
    }

    pub fn write_palette(&mut self, val: u8) {
        // Bits 7-4 = logical colour. Bits 3-0 are the raw palette value:
        // bit 3 selects flash behaviour and bits 2-0 select the colour.
        let logical = (val >> 4) as usize;
        let raw = val & 0x0F;
        self.actual_palette[logical] = raw;
        self.palette[logical] = self.rendered_palette_entry(raw);
    }

    /// Pixels per byte derived from the Video ULA control register.
    ///
    /// The BBC MOS programs the full register with:
    ///   Mode 0/3: 0x9C
    ///   Mode 1:   0xD8
    ///   Mode 2:   0xF4
    ///   Mode 4/6: 0x88
    ///   Mode 5:   0xC4
    ///   Mode 7:   0x4B
    ///
    /// Some software toggles bit 0 while leaving the bitmap width unchanged
    /// (for example Defender flips between 0xF4 and 0xF5), so width decoding
    /// must ignore that bit.
    pub fn pixels_per_byte(&self) -> u8 {
        match self.control & 0x1E {
            0x1C | 0x08 => 8,
            0x18 | 0x04 => 4,
            0x14 => 2,
            _ => 8,
        }
    }

    /// True if teletext mode (Mode 7)
    pub fn is_teletext(&self) -> bool {
        self.control & 0x02 != 0
    }

    pub fn pixel_rate_select(&self) -> u8 {
        (self.control >> 2) & 0x03
    }

    pub fn crtc_2mhz(&self) -> bool {
        self.control & 0x10 != 0
    }

    pub fn shiftreg_palette_index(&self, shiftreg: u8) -> u8 {
        ((shiftreg >> 7) & 1) << 3
            | ((shiftreg >> 5) & 1) << 2
            | ((shiftreg >> 3) & 1) << 1
            | ((shiftreg >> 1) & 1)
    }

    #[allow(dead_code)]
    pub fn shiftreg_rgb(&self, shiftreg: u8) -> [u8; 3] {
        self.colour_rgb(self.shiftreg_palette_index(shiftreg))
    }

    pub fn shiftreg_next(&self, shiftreg: u8) -> u8 {
        (shiftreg << 1) | 0x01
    }

    fn table4bpp_entry(table: u8, byte: u8, c: usize) -> u8 {
        let mut shifted = byte;
        for _ in 0..c {
            shifted = (shifted << 1) | 0x01;
        }

        let left = (((shifted >> 1) & 1) << 0)
            | (((shifted >> 3) & 1) << 1)
            | (((shifted >> 5) & 1) << 2)
            | (((shifted >> 7) & 1) << 3);

        match table & 0x03 {
            3 => left,
            2 => Self::table4bpp_entry(3, byte, c >> 1),
            1 => Self::table4bpp_entry(3, byte, c >> 2),
            _ => Self::table4bpp_entry(3, byte, c >> 3),
        }
    }

    fn ula_mode(&self) -> u8 {
        (self.control >> 2) & 0x03
    }

    fn rendered_palette_entry(&self, raw: u8) -> u8 {
        if (raw & 0x08) != 0 && (self.control & 0x01) != 0 {
            raw & 0x0F
        } else {
            (raw ^ 0x07) & 0x07
        }
    }

    fn recompute_palette(&mut self) {
        for logical in 0..16 {
            self.palette[logical] = self.rendered_palette_entry(self.actual_palette[logical]);
        }
    }

    /// Bits per pixel derived from pixels_per_byte
    #[allow(dead_code)]
    pub fn bpp(&self) -> u8 {
        match self.pixels_per_byte() {
            8 => 1,
            4 => 2,
            _ => 4,
        }
    }

    /// Rebuild the decode lookup table for the current control register.
    ///
    /// Called whenever the control register changes. Iterates all 256 byte
    /// values once and caches the logical palette indices for each pixel slot.
    fn rebuild_decode_cache(&mut self) {
        let ppb = self.pixels_per_byte() as usize;
        let dot_count = if self.crtc_2mhz() { 8 } else { 16 };
        let step = (dot_count / ppb.max(1)).max(1);
        let table = self.ula_mode();

        for byte in 0u16..256 {
            let entry = &mut self.decode_cache[byte as usize];
            for (i, slot) in entry[..ppb].iter_mut().enumerate() {
                *slot = Self::table4bpp_entry(table, byte as u8, i * step);
            }
        }
    }

    /// Decode a byte from video RAM into logical palette indices.
    ///
    /// This expands the byte into output dots and samples one representative
    /// value per logical pixel. The BBC expands each byte into 8 or 16 output
    /// dots depending on the low/high-frequency clock.
    #[inline]
    pub fn decode_byte(&self, byte: u8, out: &mut [u8]) {
        let count = (self.pixels_per_byte() as usize).min(out.len());
        out[..count].copy_from_slice(&self.decode_cache[byte as usize][..count]);
    }

    /// Resolve a logical colour index to an RGB tuple
    pub fn colour_rgb(&self, logical: u8) -> [u8; 3] {
        let physical = (self.palette[logical as usize & 0x0F] & 0x07) as usize;
        PHYSICAL_COLOURS[physical]
    }
}

#[cfg(test)]
mod tests {
    use super::VideoUla;

    #[test]
    fn decodes_os_mode_control_values() {
        let mut ula = VideoUla::new();

        ula.write_control(0x9C);
        assert_eq!(ula.pixels_per_byte(), 8);
        assert!(!ula.is_teletext());

        ula.write_control(0xD8);
        assert_eq!(ula.pixels_per_byte(), 4);
        assert!(!ula.is_teletext());

        ula.write_control(0xF4);
        assert_eq!(ula.pixels_per_byte(), 2);
        assert!(!ula.is_teletext());

        ula.write_control(0xF5);
        assert_eq!(ula.pixels_per_byte(), 2);
        assert!(!ula.is_teletext());

        ula.write_control(0x4B);
        assert!(ula.is_teletext());
    }

    #[test]
    fn decodes_elite_split_screen_control_values() {
        let mut ula = VideoUla::new();

        ula.write_control(0x08);
        assert_eq!(
            ula.pixels_per_byte(),
            8,
            "Elite top panel should decode as Mode 4-style 1bpp"
        );

        ula.write_control(0x04);
        assert_eq!(
            ula.pixels_per_byte(),
            4,
            "Elite dashboard should decode as Mode 5-style 2bpp"
        );
    }

    #[test]
    fn decodes_bitmap_pixels_to_logical_palette_indices() {
        let mut ula = VideoUla::new();

        ula.write_control(0x9C);
        let mut out = [0u8; 8];
        ula.decode_byte(0b1010_0000, &mut out);
        assert_eq!(out, [0x0C, 0x00, 0x09, 0x01, 0x03, 0x03, 0x07, 0x07]);

        ula.write_control(0xD8);
        let mut out = [0u8; 4];
        ula.decode_byte(0xFF, &mut out);
        assert_eq!(out, [0xF, 0xF, 0xF, 0xF]);

        ula.write_control(0xF4);
        let mut out = [0u8; 2];
        ula.decode_byte(0xAB, &mut out);
        assert_eq!(out, [0x0F, 0x01]);
    }

    #[test]
    fn decode_byte_matches_b_em_zero_byte_cases() {
        let mut ula = VideoUla::new();

        ula.write_control(0xC4);
        let mut out = [0u8; 4];
        ula.decode_byte(0x00, &mut out);
        assert_eq!(out, [0x0, 0x0, 0x1, 0x1]);

        ula.write_control(0x88);
        let mut out = [0u8; 8];
        ula.decode_byte(0x00, &mut out);
        assert_eq!(out, [0x0, 0x0, 0x1, 0x1, 0x3, 0x3, 0x7, 0x7]);
    }

    #[test]
    fn shiftreg_palette_index_matches_expected_bit_pickoff() {
        let ula = VideoUla::new();
        assert_eq!(ula.shiftreg_palette_index(0b1010_1010), 0xF);
        assert_eq!(ula.shiftreg_palette_index(0b0101_0101), 0x0);
        assert_eq!(ula.shiftreg_next(0b1000_0000), 0b0000_0001);
    }

    #[test]
    fn palette_write_preserves_raw_flash_bit() {
        let mut ula = VideoUla::new();

        ula.write_palette(0x3F);

        assert_eq!(ula.actual_palette[3], 0x0F);
        assert_eq!(ula.palette[3], 0x00);
    }

    #[test]
    fn flash_palette_recomputes_when_control_bit_zero_toggles() {
        let mut ula = VideoUla::new();
        ula.write_palette(0x2F);
        assert_eq!(ula.palette[2], 0x00);

        ula.write_control(0x01);
        assert_eq!(ula.palette[2], 0x0F);

        ula.write_control(0x00);
        assert_eq!(ula.palette[2], 0x00);
    }

    #[test]
    fn steady_palette_entries_ignore_flash_toggle() {
        let mut ula = VideoUla::new();
        ula.write_palette(0x25);
        let before = ula.palette[2];

        ula.write_control(0x01);

        assert_eq!(ula.actual_palette[2], 0x05);
        assert_eq!(ula.palette[2], before);
    }
}
