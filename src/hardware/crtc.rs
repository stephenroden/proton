#[derive(Clone)]
/// Motorola MC6845 CRTC
/// Controls screen geometry and the display start address used by the Video ULA
pub struct Crtc {
    pub address: u8, // Selected register (write to 0xFE00)
    pub registers: [u8; 18],
    frame_cycle: u32,
    cpu_phase: u8,
    h_count: u16,
    row_scan: u8,
    v_count: u16,
    v_adjust: u8,
    in_v_adjust: bool,
    ma_row_start: u16,
    ma: u16,
    h_display: bool,
    v_display: bool,
    de1: bool,
    de2: bool,
    display_enable: bool,
    hsync: bool,
    vsync: bool,
    odd_field: bool,
    extra_scanline: bool,
    vsync_counter: u8,
    vs_hit_last: bool,
    vs_even: bool,
    vs_odd: bool,
}

/// Register indices
#[allow(dead_code)]
pub mod reg {
    pub const HTOTAL: usize = 0;
    pub const HDISPLAYED: usize = 1;
    pub const HSYNC_POS: usize = 2;
    pub const HSYNC_WIDTH: usize = 3;
    pub const VTOTAL: usize = 4;
    pub const VTOTAL_ADJ: usize = 5;
    pub const VDISPLAYED: usize = 6;
    pub const VSYNC_POS: usize = 7;
    pub const INTERLACE: usize = 8;
    pub const MAX_SCANLINE: usize = 9;
    pub const CURSOR_START: usize = 10;
    pub const CURSOR_END: usize = 11;
    pub const START_HIGH: usize = 12;
    pub const START_LOW: usize = 13;
    pub const CURSOR_HIGH: usize = 14;
    pub const CURSOR_LOW: usize = 15;
    pub const LIGHTPEN_HIGH: usize = 16;
    pub const LIGHTPEN_LOW: usize = 17;
}

impl Crtc {
    pub fn new() -> Self {
        Self {
            address: 0,
            registers: [0u8; 18],
            frame_cycle: 0,
            cpu_phase: 0,
            h_count: 0,
            row_scan: 0,
            v_count: 0,
            v_adjust: 0,
            in_v_adjust: false,
            ma_row_start: 0,
            ma: 0,
            h_display: false,
            v_display: false,
            de1: false,
            de2: false,
            display_enable: false,
            hsync: false,
            vsync: false,
            odd_field: false,
            extra_scanline: false,
            vsync_counter: 0,
            vs_hit_last: false,
            vs_even: false,
            vs_odd: false,
        }
    }

    pub fn write_address(&mut self, val: u8) {
        self.address = val & 0x1F;
    }

    pub fn write_data(&mut self, val: u8) {
        if (self.address as usize) < 18 {
            self.registers[self.address as usize] = val;
            self.update_live_signals();
        }
    }

    pub fn read_data(&self) -> u8 {
        match self.address as usize {
            14..=17 => self.registers[self.address as usize],
            _ => 0, // Most CRTC registers are write-only
        }
    }

    /// Screen start address in the BBC's video RAM (14-bit)
    pub fn screen_start(&self) -> u16 {
        ((self.registers[reg::START_HIGH] as u16 & 0x3F) << 8)
            | self.registers[reg::START_LOW] as u16
    }

    /// Cursor character address (14-bit), same coordinate space as screen_start
    pub fn cursor_pos(&self) -> u16 {
        ((self.registers[reg::CURSOR_HIGH] as u16 & 0x3F) << 8)
            | self.registers[reg::CURSOR_LOW] as u16
    }

    /// First scan line of cursor block (R10 bits 4:0)
    pub fn cursor_start_line(&self) -> u8 {
        self.registers[reg::CURSOR_START] & 0x1F
    }

    /// Last scan line of cursor block (R11 bits 4:0)
    pub fn cursor_end_line(&self) -> u8 {
        self.registers[reg::CURSOR_END] & 0x1F
    }

    /// Cursor display mode (R10 bits 6:5): 0=steady, 1=off, 2=fast-blink, 3=slow-blink
    pub fn cursor_mode(&self) -> u8 {
        (self.registers[reg::CURSOR_START] >> 5) & 0x03
    }

    /// Scanlines per character row (R9 + 1)
    pub fn scanlines_per_row(&self) -> u8 {
        self.registers[reg::MAX_SCANLINE] + 1
    }

    /// Total character clocks per scanline (R0 + 1)
    pub fn h_total_chars(&self) -> u16 {
        self.registers[reg::HTOTAL] as u16 + 1
    }

    /// Displayed character columns
    pub fn h_displayed(&self) -> u8 {
        self.registers[reg::HDISPLAYED]
    }

    /// Displayed character rows
    pub fn v_displayed(&self) -> u8 {
        self.registers[reg::VDISPLAYED]
    }

    /// R8 bits 1:0 control interlace/video addressing mode.
    pub fn interlace_mode(&self) -> u8 {
        self.registers[reg::INTERLACE] & 0x03
    }

    /// Total scanlines in the frame, including vertical adjust.
    pub fn total_scanlines(&self) -> u16 {
        let char_rows = self.registers[reg::VTOTAL] as u16 + 1;
        let scanlines = self.scanlines_per_row() as u16;
        let adjust = self.registers[reg::VTOTAL_ADJ] as u16;
        char_rows * scanlines + adjust
    }

    fn current_field_total_scanlines(&self) -> u16 {
        let base = self.total_scanlines();
        if self.interlace_sync_enabled() && !self.odd_field {
            base + 1
        } else {
            base
        }
    }

    /// Total visible scanlines.
    #[cfg(test)]
    pub fn displayed_scanlines(&self) -> u16 {
        self.v_displayed() as u16 * self.scanlines_per_row() as u16
    }

    /// CPU cycles per scanline on the BBC Micro timing model used here.
    ///
    /// The CRTC character clock runs at 1 MHz while the 6502 runs at 2 MHz, so
    /// one CRTC character time spans two CPU cycles. This yields the BBC's
    /// ~39,936-cycle 50 Hz frame timing for the standard 80-column geometry.
    pub fn cpu_cycles_per_scanline_with_clock(&self, crtc_2mhz: bool) -> u32 {
        let cycles_per_char = if crtc_2mhz { 1 } else { 2 };
        self.h_total_chars() as u32 * cycles_per_char
    }

    /// CPU cycles per video frame.
    pub fn cpu_cycles_per_frame_with_clock(&self, crtc_2mhz: bool) -> u32 {
        self.cpu_cycles_per_scanline_with_clock(crtc_2mhz)
            * self.current_field_total_scanlines() as u32
    }

    /// CPU cycle within the frame when VSYNC begins.
    pub fn vsync_cycle_with_clock(&self, crtc_2mhz: bool) -> u32 {
        let base = self.registers[reg::VSYNC_POS] as u32
            * self.scanlines_per_row() as u32
            * self.cpu_cycles_per_scanline_with_clock(crtc_2mhz);
        if self.interlace_sync_enabled() && !self.odd_field {
            base + (self.cpu_cycles_per_scanline_with_clock(crtc_2mhz) / 2)
        } else {
            base
        }
    }

    #[allow(dead_code)]
    pub fn cpu_cycles_per_scanline(&self) -> u32 {
        self.cpu_cycles_per_scanline_with_clock(false)
    }

    #[allow(dead_code)]
    pub fn cpu_cycles_per_frame(&self) -> u32 {
        self.cpu_cycles_per_frame_with_clock(false)
    }

    #[allow(dead_code)]
    pub fn vsync_cycle(&self) -> u32 {
        self.vsync_cycle_with_clock(false)
    }

    pub fn current_frame_cycle(&self) -> u32 {
        self.frame_cycle
    }

    pub fn display_enabled(&self) -> bool {
        self.display_enable
    }

    #[allow(dead_code)]
    pub fn hsync_active(&self) -> bool {
        self.hsync
    }

    pub fn vsync_active(&self) -> bool {
        self.vsync
    }

    pub fn current_ma(&self) -> u16 {
        self.ma & 0x3FFF
    }

    pub fn current_ra(&self) -> u8 {
        self.row_scan
    }

    pub fn current_cpu_phase(&self) -> u8 {
        self.cpu_phase
    }

    pub fn current_vc(&self) -> u16 {
        self.v_count
    }

    pub fn current_h_count(&self) -> u16 {
        self.h_count
    }

    #[allow(dead_code)]
    pub fn odd_field(&self) -> bool {
        self.odd_field
    }

    fn interlace_sync_enabled(&self) -> bool {
        self.interlace_mode() & 0x01 != 0
    }

    pub fn reset_timing(&mut self) {
        self.frame_cycle = 0;
        self.cpu_phase = 0;
        self.h_count = 0;
        self.row_scan = 0;
        self.v_count = 0;
        self.v_adjust = 0;
        self.in_v_adjust = false;
        self.ma_row_start = self.screen_start() & 0x3FFF;
        self.ma = self.ma_row_start;
        self.h_display = false;
        self.v_display = false;
        self.de1 = false;
        self.de2 = false;
        self.odd_field = false;
        self.extra_scanline = false;
        self.vsync_counter = 0;
        self.vs_hit_last = false;
        self.vs_even = false;
        self.vs_odd = false;
        self.refresh_line_start_display_latches();
        self.update_live_signals();
    }

    #[inline]
    pub fn advance_cpu_cycles_with_clock(&mut self, cycles: u32, crtc_2mhz: bool) -> bool {
        let mut crossed_vsync = false;
        let phase_mask: u8 = if crtc_2mhz { 0 } else { 1 };
        let mut remaining = cycles;

        while remaining > 0 {
            // In 1MHz mode, cpu_phase=0 means we're on the "setup" half-cycle —
            // the next CPU cycle produces a char clock (phase goes 0→1, no clock;
            // then 1→0, clock fires). Consume the setup cycle cheaply.
            if !crtc_2mhz && self.cpu_phase == 0 {
                self.frame_cycle = self.frame_cycle.wrapping_add(1);
                self.cpu_phase = 1;
                remaining -= 1;
                continue;
            }

            // Either 2MHz (every cycle clocks) or 1MHz with cpu_phase=1 (clock fires now).
            // Determine how many consecutive char clocks fit in the remaining budget.
            //   2MHz:  max_chars = remaining (1 CPU cycle per char)
            //   1MHz:  each char after the first needs 2 CPU cycles (clock + setup);
            //          from cpu_phase=1: char 1 = 1 cycle, chars 2..N = 2 cycles each
            //          → total = 2N-1 cycles  → N = (remaining+1)/2
            let max_chars = if crtc_2mhz {
                remaining
            } else {
                remaining.div_ceil(2)
            };

            // How many char clocks can be batched without calling step_character_clock?
            let safe = self.mid_line_safe_chars();
            let batch = safe.min(max_chars);

            if batch >= 2 {
                // Fast path: advance h_count/ma/de pipeline arithmetically.
                let cpu_used = if crtc_2mhz { batch } else { 2 * batch - 1 };
                self.frame_cycle = self.frame_cycle.wrapping_add(cpu_used);
                if !crtc_2mhz {
                    // 2N-1 cycles from cpu_phase=1 ends at cpu_phase=0
                    self.cpu_phase = 0;
                }
                self.apply_mid_line_chars(batch);
                remaining -= cpu_used;
                continue;
            }

            // Slow path: one char clock (already aligned: 2MHz or 1MHz cpu_phase=1).
            let was_vsync = self.vsync;
            self.frame_cycle = self.frame_cycle.wrapping_add(1);
            self.cpu_phase = (self.cpu_phase + 1) & phase_mask;
            self.step_character_clock();
            if !was_vsync && self.vsync {
                crossed_vsync = true;
            }
            remaining -= 1;
        }

        crossed_vsync
    }

    /// How many consecutive char clocks can be advanced in the fast path, starting
    /// from the current h_count, without triggering any boundary event that
    /// requires the full `step_character_clock` logic.
    ///
    /// Returns 0 when the next char clock must be stepped individually.
    fn mid_line_safe_chars(&self) -> u32 {
        let h_total = self.h_total_chars().max(1) as u32;
        let h_displayed = self.h_displayed() as u32;
        let h_count = self.h_count as u32;

        // Line-start logic in step_display_enable_latches is only a no-op if
        // h_display is already true; step slowly to avoid any ambiguity.
        if h_count == 0 {
            return 0;
        }

        // Must not reach the end-of-line character (h_total - 1).
        if h_count >= h_total.saturating_sub(1) {
            return 0;
        }

        // vs_hit transition triggers vsync counter logic — must step individually.
        let vsync_pos = self.registers[reg::VSYNC_POS] as u32;
        let vs_hit = !self.in_v_adjust && self.v_count as u32 == vsync_pos;
        if vs_hit != self.vs_hit_last {
            return 0;
        }

        // Distance to end-of-line (must not land on h_total-1).
        let safe_eol = h_total - 1 - h_count;

        // Distance to the vs_odd midpoint update (h_count+1 == h_total/2).
        let half = h_total / 2;
        let safe_half = if h_count < half.saturating_sub(1) {
            half - 1 - h_count
        } else if h_count == half.saturating_sub(1) {
            return 0;
        } else {
            safe_eol
        };

        // Distance to the h_display boundary.
        // At OLD h_count == h_displayed, step_display_enable_latches sets h_display=false
        // and (if end_of_row) updates ma_row_start — must step this char individually.
        let safe_hdisplay = if h_count < h_displayed {
            h_displayed - h_count // can advance up to (but not including) h_count==h_displayed
        } else if h_count == h_displayed {
            return 0;
        } else {
            // Past h_displayed: h_display already false, stable until EOL.
            safe_eol
        };

        // Distance to a hsync edge (must stay in same hsync region).
        let hsync_pos = self.registers[reg::HSYNC_POS] as u32;
        let hsync_width = (self.registers[reg::HSYNC_WIDTH] & 0x0F).max(1) as u32;
        let hsync_end = hsync_pos.saturating_add(hsync_width);
        let safe_hsync = if self.hsync {
            hsync_end.saturating_sub(h_count)
        } else if h_count < hsync_pos {
            hsync_pos - h_count
        } else {
            safe_eol
        };

        safe_eol.min(safe_half).min(safe_hdisplay).min(safe_hsync)
    }

    /// Apply `n` mid-line char clocks in the fast path (n >= 2, no boundary events).
    ///
    /// Precondition: `mid_line_safe_chars() >= n`.
    fn apply_mid_line_chars(&mut self, n: u32) {
        // Advance horizontal address counter and memory address.
        self.h_count += n as u16;
        self.ma = self.ma.wrapping_add(n as u16) & 0x3FFF;

        // Advance the display-enable pipeline (de0 is constant throughout the batch).
        let de0 = self.h_display
            && self.v_display
            && !self.in_v_adjust
            && ((self.registers[reg::INTERLACE] >> 4) & 0x03) != 0x03;
        if n == 1 {
            self.de2 = self.de1;
            self.de1 = de0;
        } else {
            // After 2+ steps with constant de0, both pipeline stages saturate to de0.
            self.de1 = de0;
            self.de2 = de0;
        }

        // vs_hit_last is unchanged (vs_hit is stable mid-line and equals vs_hit_last).

        // Recompute hsync, vsync, display_enable from the updated h_count / de pipeline.
        self.update_live_signals();
    }

    #[allow(dead_code)]
    pub fn advance_cpu_cycles(&mut self, cycles: u32) -> bool {
        self.advance_cpu_cycles_with_clock(cycles, false)
    }

    #[inline]
    fn step_character_clock(&mut self) {
        let h_total = self.h_total_chars().max(1);
        let h_displayed = self.h_displayed() as u16;
        let end_of_line = self.h_count + 1 >= h_total;
        let end_of_row = self.row_scan >= self.registers[reg::MAX_SCANLINE];
        let current_ma = self.ma;
        let current_ma_row_start = self.ma_row_start;
        let vsync_pos = self.registers[reg::VSYNC_POS] as u16;
        let vsync_width_nibble = (self.registers[reg::HSYNC_WIDTH] >> 4) & 0x0F;
        let vsync_width = if vsync_width_nibble == 0 {
            16
        } else {
            vsync_width_nibble
        };
        let vs_hit = !self.in_v_adjust && self.v_count == vsync_pos;

        // Match the MC6845 memory-address generator:
        // - MA increments for every character clock through the line
        // - at line start MA is reloaded from the row start address
        // - at the end of a character row, the next row start address is latched
        //   from the current MA when h_count == h_displayed
        if self.h_count == h_displayed && end_of_row {
            self.ma_row_start = current_ma & 0x3FFF;
        }

        if end_of_line {
            self.ma = current_ma_row_start;
        } else {
            self.ma = current_ma.wrapping_add(1) & 0x3FFF;
        }

        if !self.vs_hit_last && vs_hit {
            self.vsync_counter = 0;
            self.vs_even = true;
        } else if end_of_line {
            self.vsync_counter = self.vsync_counter.wrapping_add(1);
        }
        self.vs_hit_last = vs_hit;

        if end_of_line && self.vsync_counter == vsync_width {
            self.vs_even = false;
        }

        if self.h_count + 1 == (h_total / 2) {
            self.vs_odd = self.vs_even;
        }

        self.step_display_enable_latches(h_total);

        self.h_count += 1;
        if self.h_count >= h_total {
            self.h_count = 0;
            self.advance_scanline();
            self.refresh_line_start_display_latches();
        }

        self.update_live_signals();
    }

    fn advance_scanline(&mut self) {
        let max_scanline = self.registers[reg::MAX_SCANLINE];
        let v_total = self.registers[reg::VTOTAL] as u16;
        let v_adjust_total = self.registers[reg::VTOTAL_ADJ];

        if self.in_v_adjust {
            self.v_adjust = self.v_adjust.wrapping_add(1);
            if self.v_adjust >= v_adjust_total.max(1) {
                self.start_new_field();
            }
            return;
        }

        if self.row_scan < max_scanline {
            self.row_scan = self.row_scan.wrapping_add(1);
            return;
        }

        self.row_scan = 0;
        if self.v_count >= v_total {
            if v_adjust_total != 0 {
                self.in_v_adjust = true;
                self.v_adjust = 0;
            } else if self.interlace_sync_enabled() && !self.odd_field && !self.extra_scanline {
                // In interlace-sync mode the odd field gets one extra scanline,
                // yielding the 312.5-line cadence the BBC relies on.
                self.row_scan = max_scanline.wrapping_add(1);
                self.extra_scanline = true;
            } else {
                self.start_new_field();
                return;
            }
        } else {
            self.v_count = self.v_count.wrapping_add(1);
        }
    }

    fn start_new_field(&mut self) {
        self.frame_cycle = 0;
        self.cpu_phase = 0;
        self.h_count = 0;
        self.row_scan = 0;
        self.v_count = 0;
        self.v_adjust = 0;
        self.in_v_adjust = false;
        self.extra_scanline = false;
        if self.interlace_sync_enabled() {
            self.odd_field = !self.odd_field;
        } else {
            self.odd_field = false;
        }
        self.ma_row_start = self.screen_start() & 0x3FFF;
        self.ma = self.ma_row_start;
        self.h_display = false;
        self.v_display = false;
        self.de1 = false;
        self.de2 = false;
        self.refresh_line_start_display_latches();
        self.update_live_signals();
    }

    fn refresh_line_start_display_latches(&mut self) {
        if self.h_count == 0 {
            self.h_display = true;
        }
        if self.v_count == 0 && self.row_scan == 0 && !self.in_v_adjust {
            self.v_display = true;
        }
    }

    fn step_display_enable_latches(&mut self, h_total: u16) {
        // Model the horizontal and vertical display-enable flip-flops
        // directly rather than deriving DE combinatorially from the
        // counters. This matters for where visible fetch begins.
        if self.h_count == 0 {
            self.h_display = true;
        } else if self.h_count == self.h_displayed() as u16 || self.h_count + 1 >= h_total {
            self.h_display = false;
        }

        if self.v_count == 0 && self.row_scan == 0 && !self.in_v_adjust {
            self.v_display = true;
        } else if self.v_count == self.v_displayed() as u16 && self.v_display {
            self.v_display = false;
        }

        let de0 = self.h_display
            && self.v_display
            && !self.in_v_adjust
            && ((self.registers[reg::INTERLACE] >> 4) & 0x03) != 0x03;
        let prev_de1 = self.de1;
        self.de1 = de0;
        self.de2 = prev_de1;
    }

    fn update_live_signals(&mut self) {
        let hsync_pos = self.registers[reg::HSYNC_POS] as u16;
        let hsync_width = (self.registers[reg::HSYNC_WIDTH] & 0x0F).max(1) as u16;
        let de_skew = (self.registers[reg::INTERLACE] >> 4) & 0x03;

        self.display_enable = match de_skew {
            0x01 => self.de1,
            0x02 => self.de2,
            0x03 => false,
            _ => self.h_display && self.v_display && !self.in_v_adjust,
        };
        self.hsync =
            self.h_count >= hsync_pos && self.h_count < hsync_pos.saturating_add(hsync_width);
        self.vsync = if self.interlace_sync_enabled() && !self.odd_field {
            self.vs_odd
        } else {
            self.vs_even
        };
    }
}

#[cfg(test)]
mod tests {
    use super::{Crtc, reg};

    #[test]
    fn mode0_geometry_uses_bbc_frame_timing() {
        let mut crtc = Crtc::new();
        crtc.registers[reg::HTOTAL] = 63;
        crtc.registers[reg::VTOTAL] = 38;
        crtc.registers[reg::MAX_SCANLINE] = 7;

        assert_eq!(crtc.cpu_cycles_per_scanline(), 128);
        assert_eq!(crtc.cpu_cycles_per_frame(), 39_936);
    }

    #[test]
    fn interlace_sync_mode_alternates_field_length_by_one_scanline() {
        let mut crtc = Crtc::new();
        crtc.registers[reg::HTOTAL] = 63;
        crtc.registers[reg::VTOTAL] = 38;
        crtc.registers[reg::VTOTAL_ADJ] = 0;
        crtc.registers[reg::INTERLACE] = 0x01;
        crtc.registers[reg::MAX_SCANLINE] = 7;

        assert_eq!(crtc.cpu_cycles_per_frame(), 40_064);

        crtc.advance_cpu_cycles_with_clock(40_064, false);
        assert!(crtc.odd_field());
        assert_eq!(crtc.cpu_cycles_per_frame(), 39_936);

        crtc.advance_cpu_cycles_with_clock(39_936, false);
        assert!(!crtc.odd_field());
        assert_eq!(crtc.cpu_cycles_per_frame(), 40_064);
    }

    #[test]
    fn interlace_sync_mode_delays_vsync_by_half_a_scanline_on_even_field() {
        let mut crtc = Crtc::new();
        crtc.registers[reg::HTOTAL] = 63;
        crtc.registers[reg::HSYNC_WIDTH] = 0x24;
        crtc.registers[reg::VTOTAL] = 38;
        crtc.registers[reg::VSYNC_POS] = 32;
        crtc.registers[reg::INTERLACE] = 0x01;
        crtc.registers[reg::MAX_SCANLINE] = 7;
        crtc.reset_timing();

        let expected = 32 * 8 * 128 + 64;
        for _ in 0..expected {
            assert!(!crtc.vsync_active());
            crtc.advance_cpu_cycles_with_clock(1, false);
        }
        assert!(crtc.vsync_active());
    }
}
