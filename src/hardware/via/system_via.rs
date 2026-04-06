use super::Via;
use crate::keyboard::KeyMatrix;
use std::sync::atomic::{AtomicU32, Ordering};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyboard::KeyMatrix;

    /// Helper: build a SystemVia with IER set the same way OS 1.2 leaves it.
    fn via_with_ier() -> SystemVia {
        let mut sv = SystemVia::new();
        // OS sets IER = 0x73 (enables T1, T2, CB1, CA1, CA2)
        sv.via.ier = 0x73;
        sv.via.pcr = 0x04;
        sv
    }

    // -----------------------------------------------------------------
    // CA2 keyboard interrupt signal
    // -----------------------------------------------------------------

    #[test]
    fn ca2_fires_when_key_in_selected_column() {
        let mut sv = via_with_ier();
        let mut keys = KeyMatrix::new();
        keys.set_key(3, 0, true); // '1' is at row=3, col=0 (addr 0x30)

        // Transition from a column with no key to the matching column so CA2 sees
        // the positive edge the MOS has configured in PCR.
        sv.write(0x0F, 0x51, &keys);
        sv.write(0x0F, 0x30, &keys);

        assert_ne!(
            sv.via.ifr & 0x01,
            0,
            "CA2 (IFR bit 0) should be set for column 0 with '1' pressed"
        );
        assert_ne!(sv.via.ifr & 0x80, 0, "IRQ bit should also be set");
    }

    #[test]
    fn ca2_silent_when_no_key_in_row() {
        let mut sv = via_with_ier();
        let mut keys = KeyMatrix::new();
        keys.set_key(3, 0, true); // '1' at row=3, col=0

        // OS writes a column with NO pressed key
        sv.write(0x0F, 0x51, &keys); // column 1 has no pressed keys

        assert_eq!(
            sv.via.ifr & 0x01,
            0,
            "CA2 should NOT fire when column 1 has no keys pressed"
        );
    }

    // -----------------------------------------------------------------
    // Port B column scan (after the OS finds the row via CA2)
    // -----------------------------------------------------------------

    #[test]
    fn porta_col_scan_detects_key() {
        let mut sv = via_with_ier();
        let mut keys = KeyMatrix::new();
        keys.set_key(3, 0, true); // '1' at row=3, col=0 (addr 0x30)

        // OS writes addr 0x32 (row=3, col=2) to Port A — should NOT see key (wrong col)
        sv.write(0x0F, 0x32, &keys);
        let pa_wrong = sv.read(0x0F, &keys);
        assert_eq!(
            pa_wrong & 0x80,
            0x00,
            "PA bit7 should be 0 (not pressed) at row=3, col=2"
        );

        // OS writes addr 0x30 (row=3, col=0) to Port A — should see '1'
        sv.write(0x0F, 0x30, &keys);
        let pa_right = sv.read(0x0F, &keys);
        assert_eq!(
            pa_right & 0x80,
            0x80,
            "PA bit7 should be 1 (pressed) at row=3, col=0"
        );
    }

    #[test]
    fn porta_no_false_positive_different_row() {
        let mut sv = via_with_ier();
        let mut keys = KeyMatrix::new();
        keys.set_key(3, 0, true); // '1' at row=3, col=0 (addr 0x30)

        // OS is scanning row=5 (no key there)
        sv.write(0x0F, 0x50, &keys); // row=5, col=0 — same col but wrong row

        let pa = sv.read(0x0F, &keys);
        assert_eq!(
            pa & 0x80,
            0x00,
            "PA bit7 should be 0 (not pressed) — key is in row 3 not row 5"
        );
    }

    #[test]
    fn portb_idle_inputs_are_high() {
        let mut sv = via_with_ier();
        let keys = KeyMatrix::new();

        let pb = sv.read(0x00, &keys);

        assert_ne!(
            pb & 0x10,
            0,
            "PB4 should be high when joystick fire is not pressed"
        );
        assert_ne!(
            pb & 0x20,
            0,
            "PB5 should be high when second joystick fire is not pressed"
        );
        assert_ne!(
            pb & 0x40,
            0,
            "PB6 should be high when no speech hardware is fitted"
        );
        assert_ne!(
            pb & 0x80,
            0,
            "PB7 should be high when no key in the selected row/column is pressed"
        );
    }

    #[test]
    fn porta_inputs_default_high_instead_of_echoing_ora() {
        let mut sv = via_with_ier();
        let keys = KeyMatrix::new();
        sv.via.ddra = 0x00;
        sv.via.ora = 0x00;

        let pa = sv.read(0x0F, &keys);

        assert_eq!(
            pa, 0x7F,
            "Port A input bits should read high with no selected key, except PA7 low when the key is not pressed"
        );
    }

    #[test]
    fn pressed_key_does_not_force_pa7_high_when_ddra_drives_it_low() {
        let mut sv = via_with_ier();
        let mut keys = KeyMatrix::new();
        keys.set_key(6, 2, true); // SPACE at row=6, col=2

        sv.via.ddra = 0x80;
        sv.via.ora = 0x00;
        sv.write(0x0F, 0x62, &keys);

        let pa = sv.read(0x0F, &keys);

        assert_eq!(
            pa & 0x80,
            0x00,
            "A pressed key should not override a VIA-driven low output on PA7"
        );
    }

    #[test]
    fn ic32_uses_ddrb_masked_port_b_pins() {
        let mut sv = via_with_ier();
        let keys = KeyMatrix::new();
        sv.via.ddrb = 0x07;

        sv.write(0x00, 0x03, &keys);

        assert_eq!(
            sv.ic32 & 0x08,
            0x08,
            "PB3 should read high when configured as input, so IC32 should see a set operation"
        );
    }

    #[test]
    fn ddrb_write_recomputes_ic32_outputs() {
        let mut sv = via_with_ier();
        let keys = KeyMatrix::new();
        sv.via.ddrb = 0x07;
        sv.write(0x00, 0x03, &keys);
        assert_eq!(sv.ic32 & 0x08, 0x08);

        sv.write(0x02, 0x0F, &keys);

        assert_eq!(
            sv.ic32 & 0x08,
            0x00,
            "Making PB3 an output should immediately re-drive IC32 from the latched ORB value"
        );
    }

    // -----------------------------------------------------------------
    // Simulate the MOS full keyboard scan for '1' key.
    // The scan probes columns 9→0 and then rows within the matching column.
    // -----------------------------------------------------------------

    #[test]
    fn full_scan_finds_key_1() {
        let mut sv = via_with_ier();
        let mut keys = KeyMatrix::new();
        keys.set_key(3, 0, true); // '1' at row=3, col=0 (addr 0x30)

        let mut found_key: Option<(u8, u8)> = None;

        for col in (0u8..10).rev() {
            // F129/F12E: select auto scan, then stop it before probing a column.
            sv.write(0x00, 0x0B, &keys);
            sv.write(0x00, 0x03, &keys);
            // Clear CA2.
            sv.via.ifr &= !0x01;
            sv.via.update_irq();
            // Select the column in specific-key mode.
            sv.write(0x0F, col, &keys);

            if sv.via.ifr & 0x01 == 0 {
                continue;
            }

            for row in 1u8..8 {
                sv.write(0x0F, (row << 4) | col, &keys);
                let pa = sv.read(0x0F, &keys);
                if pa & 0x80 != 0 {
                    found_key = Some((row, col));
                    break;
                }
            }
            if found_key.is_some() {
                break;
            }
        }

        assert_eq!(found_key, Some((3, 0)), "Key '1' should be found at $30");
    }
}

/// Set to N to trace the next N Port-B reads (keyboard scans).
pub static SCAN_TRACE: AtomicU32 = AtomicU32::new(0);

/// System VIA (IC32 slow data bus latch, keyboard, sound, video ULA)
pub struct SystemVia {
    pub via: Via,
    /// Current keyboard row being scanned.
    pub key_row: u8,
    /// Effective slow data bus value after keyboard contention on bit 7.
    pub slow_data_bus: u8,
    /// IC32 addressable latch outputs. Bit set = latch output high.
    pub ic32: u8,
}

impl SystemVia {
    pub fn new() -> Self {
        Self {
            via: Via::new(),
            key_row: 0,
            slow_data_bus: 0,
            ic32: 0,
        }
    }

    fn port_b_pins(&self) -> u8 {
        (self.via.orb & self.via.ddrb) | !self.via.ddrb
    }

    fn apply_ic32_from_port_b_pins(&mut self, port_b_pins: u8) {
        let mask = 1u8 << (port_b_pins & 0x07);
        if (port_b_pins & 0x08) != 0 {
            self.ic32 |= mask;
        } else {
            self.ic32 &= !mask;
        }
    }

    /// Read from VIA register, with BBC-specific Port A/B behaviour
    pub fn read(&mut self, reg: u8, keys: &KeyMatrix) -> u8 {
        let n = SCAN_TRACE.load(Ordering::Relaxed);
        let val = match reg & 0x0F {
            0x0 => {
                // Port B carries IC32 control outputs on the low nibble and idle-high
                // input lines on the upper nibble (joystick fire, speech ready).
                self.via.set_port_b_input(0xF0);
                self.via.read(0x0)
            }
            0x1 => {
                // Port A with handshake: clears CA1 (bit 1) and CA2 (bit 0) flags.
                self.update_port_a_input(keys);
                self.via.ifr &= !0x03;
                self.via.update_irq();
                self.port_a_read(keys)
            }
            0xF => {
                // Port A without handshake: does NOT clear CA1/CA2.
                self.update_port_a_input(keys);
                self.port_a_read(keys)
            }
            _ => self.via.read(reg),
        };
        if n > 0 {
            SCAN_TRACE.store(n - 1, Ordering::Relaxed);
            eprintln!(
                "  VIA_READ reg={:02X} key_row={} orb={:08b} val={:08b}({:02X})",
                reg & 0x0F,
                self.key_row,
                self.via.orb,
                val,
                val
            );
        }
        val
    }

    fn keyboard_selected(&self) -> (u8, u8, bool) {
        let row = (self.via.ora >> 4) & 0x07;
        let col = self.via.ora & 0x0F;
        let autoscan_enabled = (self.ic32 & 0x08) != 0;
        (row, col, autoscan_enabled)
    }

    /// Return the external input pins visible to the VIA on port A.
    ///
    /// Most lines are pull-up inputs unless another device drives them. The
    /// keyboard only affects PA7; when scanning a specific key it pulls PA7 low
    /// when the key is not pressed and may raise it when pressed, but it does
    /// not override a VIA-driven low output.
    fn effective_port_a_input(&self, keys: &KeyMatrix) -> u8 {
        let mut input = 0xFF;
        let (row, col, autoscan_enabled) = self.keyboard_selected();
        if !autoscan_enabled {
            if keys.is_pressed(row, col) {
                if self.via.ddra & 0x80 == 0 {
                    input |= 0x80;
                } else if self.via.ora & 0x80 == 0 {
                    input &= !0x80;
                }
            } else {
                input &= !0x80;
            }
        }
        input
    }

    fn port_a_read(&mut self, keys: &KeyMatrix) -> u8 {
        let input = self.effective_port_a_input(keys);
        self.via.set_port_a_input(input);
        let sdb = self.via.read(0x0F);
        self.slow_data_bus = sdb;
        sdb
    }

    fn update_port_a_input(&mut self, keys: &KeyMatrix) {
        let input = self.effective_port_a_input(keys);
        let sdb = (input & !self.via.ddra) | (self.via.ora & self.via.ddra);
        self.slow_data_bus = sdb;
        self.via.set_port_a_input(input);
    }

    fn update_ca2_line(&mut self, keys: &KeyMatrix) {
        let (_, col, autoscan_enabled) = self.keyboard_selected();
        let any_pressed = if autoscan_enabled {
            (0u8..10).any(|scan_col| (1u8..8).any(|row| keys.is_pressed(row, scan_col)))
        } else {
            (1u8..8).any(|row| keys.is_pressed(row, col))
        };
        self.via.set_ca2(any_pressed);
    }

    pub fn keyboard_state_changed(&mut self, keys: &KeyMatrix) {
        self.update_port_a_input(keys);
        self.update_ca2_line(keys);
    }

    pub fn write(&mut self, reg: u8, val: u8, keys: &KeyMatrix) {
        let n = SCAN_TRACE.load(Ordering::Relaxed);
        if n > 0 {
            eprintln!(
                "  VIA_WRITE reg={:02X} val={:08b}({:02X})",
                reg & 0x0F,
                val,
                val
            );
        }
        match reg & 0x0F {
            0x0 => {
                // Port B drives IC32, an addressable latch. Bits 0-2 select the
                // latch, bit 3 writes it low/high.
                self.via.orb = val;
                self.apply_ic32_from_port_b_pins(self.port_b_pins());
                self.update_port_a_input(keys);
                self.update_ca2_line(keys);
            }
            0x1 | 0xF => {
                // Port A — slow data bus + keyboard address.
                self.via.ora = val;
                self.key_row = (val >> 4) & 0x07;
                self.update_port_a_input(keys);
                // BBC keyboard scan drives CA2 high when a key in the selected
                // row is held, matching the MOS configuration of CA2 as a
                // positive-edge interrupt input.
                self.update_ca2_line(keys);
                if (reg & 0x0F) == 0x1 {
                    self.via.ifr &= !0x03;
                    self.via.update_irq();
                }
            }
            _ => {
                self.via.write(reg, val);
                if (reg & 0x0F) == 0x02 {
                    self.apply_ic32_from_port_b_pins(self.port_b_pins());
                    self.update_port_a_input(keys);
                    self.update_ca2_line(keys);
                }
            }
        }
    }
}
