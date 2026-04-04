pub mod system_via;
pub mod user_via;

const IFR_CA2: u8 = 0x01;
const IFR_CA1: u8 = 0x02;
const IFR_SR: u8 = 0x04;
const IFR_CB2: u8 = 0x08;
const IFR_CB1: u8 = 0x10;
const IFR_T2: u8 = 0x20;
const IFR_T1: u8 = 0x40;

/// Generic MOS 6522 VIA.
pub struct Via {
    pub ora: u8,
    pub orb: u8,
    pub ira: u8,
    pub irb: u8,
    pub ddra: u8,
    pub ddrb: u8,
    pub t1ll: u8,
    pub t1lh: u8,
    pub t2ll: u8,
    pub t2lh: u8,
    pub sr: u8,
    pub acr: u8,
    pub pcr: u8,
    pub ifr: u8,
    pub ier: u8,
    pub t1_counter: u16,
    pub t2_counter: u16,
    pub irq: bool,
    pub pb7_out: bool,
    pub t1_active: bool,
    pub t1_irq_enabled: bool,
    pub t2_active: bool,
    pub t2_irq_enabled: bool,
    t1_reload_pending: bool,
    pa_in: u8,
    pb_in: u8,
    #[cfg_attr(not(test), allow(dead_code))]
    ca1_level: bool,
    ca2_level: bool,
    #[cfg_attr(not(test), allow(dead_code))]
    cb1_level: bool,
    cb2_level: bool,
    ca2_handshake: bool,
    cb2_handshake: bool,
    ca2_pulse_ticks: u8,
    cb2_pulse_ticks: u8,
    ca2_out: bool,
    cb1_out: bool,
    cb2_out: bool,
    ca2_output_enable: bool,
    cb1_output_enable: bool,
    cb2_output_enable: bool,
    sr_count: u8,
    sr_active: bool,
}

#[cfg(test)]
mod tests {
    use super::{IFR_CA1, IFR_CA2, IFR_CB1, IFR_CB2, IFR_SR, IFR_T1, IFR_T2, Via};

    #[test]
    fn one_shot_t1_can_drive_pb7_high_on_timeout() {
        let mut via = Via::new();
        via.acr = 0x80;
        via.ddrb = 0x80;
        via.set_port_b_input(0x00);

        via.write(0x4, 0x03);
        via.write(0x5, 0x00);
        assert_eq!(via.read(0x0) & 0x80, 0x00);

        via.tick(5);
        assert_eq!(via.read(0x0) & 0x80, 0x80);
        assert_ne!(via.ifr & 0x40, 0);
    }

    #[test]
    fn t1_pb7_is_visible_on_orb_reads_even_if_pb7_is_input() {
        let mut via = Via::new();
        via.write(0xB, 0x80);
        via.write(0x2, 0x00);
        via.set_port_b_input(0x00);

        via.write(0x4, 0x03);
        via.write(0x5, 0x00);
        assert_eq!(via.read(0x0) & 0x80, 0x00);

        via.tick(5);
        assert_eq!(via.read(0x0) & 0x80, 0x80);
    }

    #[test]
    fn orb_reads_mix_outputs_and_inputs() {
        let mut via = Via::new();
        via.orb = 0x55;
        via.set_port_b_input(0xF0);
        via.ddrb = 0x0F;

        assert_eq!(via.read(0x0), 0xF5);
    }

    #[test]
    fn timers_power_up_with_ffff_latches_and_counters() {
        let via = Via::new();

        assert_eq!(via.t1ll, 0xFF);
        assert_eq!(via.t1lh, 0xFF);
        assert_eq!(via.t2ll, 0xFF);
        assert_eq!(via.t2lh, 0xFF);
        assert_eq!(via.t1_counter, 0xFFFF);
        assert_eq!(via.t2_counter, 0xFFFF);
    }

    #[test]
    fn timed_t2_sets_ifr_on_timeout() {
        let mut via = Via::new();

        via.write(0x8, 0x02);
        via.write(0x9, 0x00);
        assert_eq!(via.ifr & 0x20, 0x00);

        via.tick(4);
        assert_ne!(via.ifr & 0x20, 0x00);
    }

    #[test]
    fn timed_t2_continues_counting_after_timeout() {
        let mut via = Via::new();

        via.write(0x8, 0x01);
        via.write(0x9, 0x00);

        via.tick_phi2();
        assert_eq!(via.t2_counter, 0x0001);
        assert_eq!(via.ifr & IFR_T2, 0);

        via.tick_phi2();
        assert_eq!(via.t2_counter, 0x0000);
        assert_eq!(via.ifr & IFR_T2, 0);

        via.tick_phi2();
        assert_eq!(via.t2_counter, 0xFFFF);
        assert_ne!(via.ifr & IFR_T2, 0);

        via.tick_phi2();
        assert_eq!(via.t2_counter, 0xFFFE);
    }

    #[test]
    fn t2_counter_ticks_even_before_explicit_load() {
        let mut via = Via::new();
        let before = via.read(0x9);

        via.tick(255);
        via.tick(255);
        via.tick(2);

        let after = via.read(0x9);
        assert_ne!(before, after);
    }

    #[test]
    fn t1_timeout_occurs_after_loaded_count_reaches_zero() {
        let mut via = Via::new();

        via.write(0x4, 0x02);
        via.write(0x5, 0x00);
        assert_eq!(via.t1_counter, 0x0002);
        assert_eq!(via.ifr & IFR_T1, 0);

        via.tick_phi2();
        assert_eq!(via.t1_counter, 0x0001);
        assert_eq!(via.ifr & IFR_T1, 0);

        via.tick_phi2();
        assert_eq!(via.t1_counter, 0x0000);
        assert_eq!(via.ifr & IFR_T1, 0);

        via.tick_phi2();
        assert_ne!(via.ifr & IFR_T1, 0);
    }

    #[test]
    fn one_shot_t1_wraps_to_ffff_on_timeout_tick() {
        let mut via = Via::new();

        via.write(0x4, 0x00);
        via.write(0x5, 0x00);
        assert_eq!(via.t1_counter, 0x0000);
        assert_eq!(via.ifr & IFR_T1, 0);

        via.tick_phi2();
        assert_eq!(via.t1_counter, 0xFFFF);
        assert_ne!(via.ifr & IFR_T1, 0);

        via.tick_phi2();
        assert_eq!(via.t1_counter, 0xFFFE);
    }

    #[test]
    fn continuous_t1_reloads_latch_without_extra_decrement() {
        let mut via = Via::new();
        via.acr = 0x40;

        via.write(0x4, 0x02);
        via.write(0x5, 0x00);
        assert_eq!(via.t1_counter, 0x0002);

        via.tick_phi2();
        assert_eq!(via.t1_counter, 0x0001);
        via.tick_phi2();
        assert_eq!(via.t1_counter, 0x0000);

        via.tick_phi2();
        assert_eq!(via.t1_counter, 0x0000);
        assert_ne!(via.ifr & IFR_T1, 0);

        via.tick_phi2();
        assert_eq!(via.t1_counter, 0x0002);

        via.tick_phi2();
        assert_eq!(via.t1_counter, 0x0001);
    }

    #[test]
    fn continuous_t1_uses_next_latched_value_on_following_reload() {
        let mut via = Via::new();
        via.acr = 0x40;

        via.write(0x4, 0x02);
        via.write(0x5, 0x00);

        via.tick_phi2();
        via.tick_phi2();
        assert_eq!(via.t1_counter, 0x0000);

        via.write(0x6, 0x04);
        via.write(0x7, 0x00);

        via.tick_phi2();
        assert_eq!(via.t1_counter, 0x0000);
        assert_ne!(via.ifr & IFR_T1, 0);

        via.tick_phi2();
        assert_eq!(via.t1_counter, 0x0004);
    }

    #[test]
    fn t1_counter_ticks_even_before_explicit_load() {
        let mut via = Via::new();
        let before = via.read(0x4);

        via.tick(4);

        let after = via.read(0x4);
        assert_ne!(before, after);
    }

    #[test]
    fn ca1_interrupt_clears_on_porta_access() {
        let mut via = Via::new();
        via.pcr = 0x00;
        via.set_ca1(true);
        via.set_ca1(false);
        assert_ne!(via.ifr & IFR_CA1, 0);

        let _ = via.read(0x1);

        assert_eq!(via.ifr & IFR_CA1, 0);
    }

    #[test]
    fn ca2_independent_interrupt_survives_porta_access() {
        let mut via = Via::new();
        via.pcr = 0x06;
        via.set_ca2(false);
        via.set_ca2(true);
        assert_ne!(via.ifr & IFR_CA2, 0);

        let _ = via.read(0x1);

        assert_ne!(via.ifr & IFR_CA2, 0);
    }

    #[test]
    fn cb1_and_cb2_clear_on_portb_access() {
        let mut via = Via::new();
        via.pcr = 0x00;
        via.set_cb1(true);
        via.set_cb1(false);
        via.set_cb2(true);
        via.set_cb2(false);
        assert_ne!(via.ifr & (IFR_CB1 | IFR_CB2), 0);

        let _ = via.read(0x0);

        assert_eq!(via.ifr & (IFR_CB1 | IFR_CB2), 0);
    }

    #[test]
    fn port_a_latching_captures_value_on_ca1_edge() {
        let mut via = Via::new();
        via.acr = 0x01;
        via.set_port_a_input(0x12);
        via.set_ca1(true);
        via.set_ca1(false);
        via.set_port_a_input(0x34);

        assert_eq!(via.read(0xF), 0x12);
    }

    #[test]
    fn t2_pulse_count_mode_counts_pb6_falling_edges() {
        let mut via = Via::new();
        via.acr = 0x20;
        via.write(0x8, 0x02);
        via.write(0x9, 0x00);

        via.set_port_b_input(0x40);
        via.set_port_b_input(0x00);
        assert_eq!(via.ifr & 0x20, 0x00);
        via.set_port_b_input(0x40);
        via.set_port_b_input(0x00);

        assert_ne!(via.ifr & 0x20, 0x00);
    }

    #[test]
    fn shift_register_sets_irq_after_eight_phi2_shifts() {
        let mut via = Via::new();
        via.acr = 0x08;
        via.write(0xA, 0x00);
        let _ = via.read(0xA);
        via.write(0xA, 0x00);

        via.tick(8);

        assert_ne!(via.ifr & IFR_SR, 0);
    }
}

impl Via {
    pub fn new() -> Self {
        let mut via = Self {
            ora: 0,
            orb: 0,
            ira: 0,
            irb: 0,
            ddra: 0,
            ddrb: 0,
            t1ll: 0xFF,
            t1lh: 0xFF,
            t2ll: 0xFF,
            t2lh: 0xFF,
            sr: 0,
            acr: 0,
            pcr: 0,
            ifr: 0,
            ier: 0,
            t1_counter: 0xFFFF,
            t2_counter: 0xFFFF,
            irq: false,
            pb7_out: true,
            t1_active: false,
            t1_irq_enabled: false,
            t2_active: true,
            t2_irq_enabled: false,
            t1_reload_pending: false,
            pa_in: 0,
            pb_in: 0,
            ca1_level: false,
            ca2_level: true,
            cb1_level: false,
            cb2_level: true,
            ca2_handshake: false,
            cb2_handshake: false,
            ca2_pulse_ticks: 0,
            cb2_pulse_ticks: 0,
            ca2_out: true,
            cb1_out: false,
            cb2_out: true,
            ca2_output_enable: false,
            cb1_output_enable: false,
            cb2_output_enable: false,
            sr_count: 0,
            sr_active: false,
        };
        via.update_outputs();
        via
    }

    pub fn set_port_a_input(&mut self, val: u8) {
        self.pa_in = val;
        if self.acr & 0x01 == 0 {
            self.ira = val;
        }
    }

    pub fn set_port_b_input(&mut self, val: u8) {
        let old_pb6 = (self.pb_in & 0x40) != 0;
        let new_pb6 = (val & 0x40) != 0;
        self.pb_in = val;
        if self.acr & 0x02 == 0 {
            self.irb = val;
        }
        if self.acr & 0x20 != 0 && self.t2_active && old_pb6 && !new_pb6 {
            self.tick_t2_pulse();
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_ca1(&mut self, level: bool) {
        let old = self.ca1_level;
        self.ca1_level = level;
        if self.edge_matches(old, level, self.pcr & 0x01 != 0) {
            if self.acr & 0x01 != 0 {
                self.ira = self.pa_in;
            }
            self.ca2_handshake = false;
            self.set_ifr_bit(IFR_CA1, true);
        }
    }

    pub fn set_ca2(&mut self, level: bool) {
        let old = self.ca2_level;
        self.ca2_level = level;
        if self.ca2_is_input() && self.edge_matches(old, level, self.pcr & 0x04 != 0) {
            self.set_ifr_bit(IFR_CA2, true);
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_cb1(&mut self, level: bool) {
        let old = self.cb1_level;
        self.cb1_level = level;
        if self.edge_matches(old, level, self.pcr & 0x10 != 0) {
            if self.acr & 0x02 != 0 {
                self.irb = self.pb_in;
            }
            self.cb2_handshake = false;
            self.set_ifr_bit(IFR_CB1, true);
            self.shift_on_cb1_edge(old, level);
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_cb2(&mut self, level: bool) {
        let old = self.cb2_level;
        self.cb2_level = level;
        if self.cb2_is_input() && self.edge_matches(old, level, self.pcr & 0x40 != 0) {
            self.set_ifr_bit(IFR_CB2, true);
        }
    }

    #[allow(dead_code)]
    pub fn port_a_output(&self) -> u8 {
        self.ora
    }

    #[allow(dead_code)]
    pub fn port_b_output(&self) -> u8 {
        let mut val = self.orb;
        if self.acr & 0x80 != 0 {
            if self.pb7_out {
                val |= 0x80;
            } else {
                val &= !0x80;
            }
        }
        val
    }

    #[allow(dead_code)]
    pub fn ca2_output(&self) -> Option<bool> {
        self.ca2_output_enable.then_some(self.ca2_out)
    }

    #[allow(dead_code)]
    pub fn cb1_output(&self) -> Option<bool> {
        self.cb1_output_enable.then_some(self.cb1_out)
    }

    #[allow(dead_code)]
    pub fn cb2_output(&self) -> Option<bool> {
        self.cb2_output_enable.then_some(self.cb2_out)
    }

    pub fn read(&mut self, reg: u8) -> u8 {
        match reg & 0x0F {
            0x0 => {
                let val = self.read_port_b();
                self.clear_port_b_interrupts_on_access();
                val
            }
            0x1 => {
                let val = self.read_port_a();
                self.clear_port_a_interrupts_on_access();
                val
            }
            0x2 => self.ddrb,
            0x3 => self.ddra,
            0x4 => {
                let val = (self.t1_counter & 0xFF) as u8;
                self.set_ifr_bit(IFR_T1, false);
                val
            }
            0x5 => (self.t1_counter >> 8) as u8,
            0x6 => self.t1ll,
            0x7 => self.t1lh,
            0x8 => {
                let visible = self.t2_counter.wrapping_add(1);
                let val = (visible & 0xFF) as u8;
                self.set_ifr_bit(IFR_T2, false);
                val
            }
            0x9 => (self.t2_counter.wrapping_add(1) >> 8) as u8,
            0xA => {
                self.set_ifr_bit(IFR_SR, false);
                self.sr
            }
            0xB => self.acr,
            0xC => self.pcr,
            0xD => self.ifr,
            0xE => self.ier | 0x80,
            0xF => self.read_port_a(),
            _ => 0xFF,
        }
    }

    pub fn write(&mut self, reg: u8, val: u8) {
        match reg & 0x0F {
            0x0 => {
                self.orb = val;
                self.clear_port_b_interrupts_on_access();
                self.drive_cb2_access();
            }
            0x1 => {
                self.ora = val;
                self.clear_port_a_interrupts_on_access();
                self.drive_ca2_access();
            }
            0x2 => self.ddrb = val,
            0x3 => self.ddra = val,
            0x4 => self.t1ll = val,
            0x5 => {
                self.t1lh = val;
                self.t1_counter = ((self.t1lh as u16) << 8) | self.t1ll as u16;
                self.t1_active = true;
                self.t1_irq_enabled = true;
                self.t1_reload_pending = false;
                if self.acr & 0x80 != 0 {
                    self.pb7_out = false;
                }
                self.set_ifr_bit(IFR_T1, false);
            }
            0x6 => self.t1ll = val,
            0x7 => {
                self.t1lh = val;
                self.set_ifr_bit(IFR_T1, false);
            }
            0x8 => self.t2ll = val,
            0x9 => {
                self.t2lh = val;
                let latch = ((self.t2lh as u16) << 8) | self.t2ll as u16;
                self.t2_counter = if self.acr & 0x20 != 0 {
                    latch
                } else {
                    latch.wrapping_add(1)
                };
                self.t2_active = true;
                self.t2_irq_enabled = true;
                self.set_ifr_bit(IFR_T2, false);
            }
            0xA => {
                self.sr = val;
                self.sr_count = self.shift_mode_irq_enabled().then_some(8).unwrap_or(0);
                self.sr_active = self.shift_mode() != 0;
                self.set_ifr_bit(IFR_SR, false);
            }
            0xB => {
                let old = self.acr;
                self.acr = val;
                if old & 0x80 == 0 && self.acr & 0x80 != 0 {
                    self.pb7_out = true;
                } else if self.acr & 0x80 == 0 {
                    self.pb7_out = true;
                }
            }
            0xC => self.pcr = val,
            0xD => self.ifr &= !(val & 0x7F),
            0xE => {
                if val & 0x80 != 0 {
                    self.ier |= val & 0x7F;
                } else {
                    self.ier &= !(val & 0x7F);
                }
            }
            0xF => {
                self.ora = val;
                self.drive_ca2_access();
            }
            _ => {}
        }
        self.update_outputs();
        self.update_irq();
    }

    #[allow(dead_code)]
    pub fn tick(&mut self, cycles: u8) -> bool {
        for _ in 0..cycles {
            self.tick_phi2();
        }
        self.update_irq();
        self.irq
    }

    /// Advance the VIA by `phi2_ticks` phi2 clock ticks.
    ///
    /// Fast path: if no timer will expire and no shift-register or pulse-tick
    /// state is active, just subtracts from the counters and returns the
    /// current IRQ state without looping.  Falls back to per-tick stepping
    /// only when a timer is about to fire.
    #[inline]
    pub fn tick_phi2_bulk(&mut self, phi2_ticks: u32) -> bool {
        if phi2_ticks == 0 {
            return self.irq;
        }

        // T1 always decrements unconditionally on every phi2 tick (the real 6522
        // does this even after one-shot fires and t1_active goes false).  The only
        // time we can't fast-path is when the counter would reach 0 (triggering
        // special handling) or a reload is already pending.
        let t1_safe = !self.t1_reload_pending && self.t1_counter as u32 > phi2_ticks;
        // T2 only decrements when active and not in pulse-count mode.
        let t2_safe =
            !self.t2_active || self.acr & 0x20 != 0 || self.t2_counter as u32 > phi2_ticks;
        let no_sr = !self.sr_active;
        let no_pulses = self.ca2_pulse_ticks == 0 && self.cb2_pulse_ticks == 0;

        if t1_safe && t2_safe && no_sr && no_pulses {
            // Fast path: subtract without looping — IRQ state cannot change.
            // T1 always decrements (even when t1_active is false).
            self.t1_counter -= phi2_ticks as u16;
            if self.t2_active && self.acr & 0x20 == 0 {
                self.t2_counter -= phi2_ticks as u16;
            }
            return self.irq;
        }

        // Slow path: step one tick at a time.
        for _ in 0..phi2_ticks {
            self.tick_once();
        }
        self.update_irq();
        self.irq
    }

    #[inline]
    pub fn tick_phi2(&mut self) -> bool {
        self.tick_once();
        self.update_irq();
        self.irq
    }

    #[allow(dead_code)]
    pub fn assert_ca1(&mut self) {
        if self.acr & 0x01 != 0 {
            self.ira = self.pa_in;
        }
        self.ca2_handshake = false;
        self.set_ifr_bit(IFR_CA1, true);
    }

    #[cfg(test)]
    pub fn assert_ca2(&mut self) {
        self.set_ifr_bit(IFR_CA2, true);
    }

    #[inline]
    pub fn update_irq(&mut self) {
        self.irq = (self.ifr & self.ier & 0x7F) != 0;
        if self.irq {
            self.ifr |= 0x80;
        } else {
            self.ifr &= 0x7F;
        }
    }

    #[inline]
    fn tick_once(&mut self) {
        self.tick_t1_once();
        self.tick_t2_once();
        self.tick_shift_register_phi2();
        if self.ca2_pulse_ticks != 0 {
            self.ca2_pulse_ticks -= 1;
        }
        if self.cb2_pulse_ticks != 0 {
            self.cb2_pulse_ticks -= 1;
        }
        self.update_outputs();
    }

    fn tick_t1_once(&mut self) {
        if self.t1_reload_pending {
            self.t1_counter = ((self.t1lh as u16) << 8) | self.t1ll as u16;
            self.t1_reload_pending = false;
            return;
        }

        if self.t1_counter == 0 {
            let continuous = self.acr & 0x40 != 0;
            if self.t1_active && self.t1_irq_enabled {
                if self.acr & 0x80 != 0 {
                    self.pb7_out = !self.pb7_out;
                }
                self.set_ifr_bit(IFR_T1, true);
                if !continuous {
                    self.t1_irq_enabled = false;
                }
            }

            if self.t1_active && continuous {
                self.t1_reload_pending = true;
            } else {
                self.t1_active = false;
                self.t1_counter = 0xFFFF;
            }
            return;
        }

        self.t1_counter = self.t1_counter.wrapping_sub(1);
    }

    fn tick_t2_once(&mut self) {
        if !self.t2_active || self.acr & 0x20 != 0 {
            return;
        }

        if self.t2_counter == 0 {
            if self.t2_irq_enabled {
                self.set_ifr_bit(IFR_T2, true);
                self.t2_irq_enabled = false;
            }
            self.t2_counter = 0xFFFF;
            if matches!(self.shift_mode(), 1 | 4 | 5) {
                self.shift_once();
            }
            return;
        }

        self.t2_counter = self.t2_counter.wrapping_sub(1);
    }

    fn tick_t2_pulse(&mut self) {
        if self.t2_counter == 0 {
            if self.t2_irq_enabled {
                self.set_ifr_bit(IFR_T2, true);
                self.t2_irq_enabled = false;
            }
            self.t2_active = false;
            return;
        }
        self.t2_counter = self.t2_counter.wrapping_sub(1);
        if self.t2_counter == 0 && self.t2_irq_enabled {
            self.set_ifr_bit(IFR_T2, true);
            self.t2_irq_enabled = false;
            self.t2_active = false;
        }
    }

    fn tick_shift_register_phi2(&mut self) {
        match self.shift_mode() {
            2 | 6 => self.shift_once(),
            _ => {}
        }
    }

    #[allow(dead_code)]
    fn shift_on_cb1_edge(&mut self, old: bool, new: bool) {
        if !self.edge_matches(old, new, true) {
            return;
        }
        match self.shift_mode() {
            0 | 3 | 7 => self.shift_once(),
            _ => {}
        }
    }

    fn shift_once(&mut self) {
        if self.shift_mode() == 0 || !self.sr_active {
            return;
        }

        let out_mode = self.shift_mode() >= 4;
        if out_mode {
            self.cb2_out = (self.sr & 0x80) != 0;
            self.sr = self.sr.rotate_left(1);
        } else {
            let in_bit = u8::from(self.cb2_level);
            self.sr = (self.sr << 1) | in_bit;
        }
        self.cb1_out = !self.cb1_out;

        if self.sr_count > 0 {
            self.sr_count -= 1;
            if self.sr_count == 0 {
                if self.shift_mode_irq_enabled() {
                    self.set_ifr_bit(IFR_SR, true);
                }
                if self.shift_mode() == 4 {
                    self.sr_count = 8;
                } else {
                    self.sr_active = false;
                }
            }
        }
        self.update_outputs();
    }

    fn read_port_a(&self) -> u8 {
        let input = if self.acr & 0x01 != 0 {
            self.ira
        } else {
            self.pa_in
        };
        (input & !self.ddra) | (self.ora & self.ddra)
    }

    fn read_port_b(&self) -> u8 {
        let input = if self.acr & 0x02 != 0 {
            self.irb
        } else {
            self.pb_in
        };
        let mut val = (input & !self.ddrb) | (self.orb & self.ddrb);
        if self.acr & 0x80 != 0 {
            if self.pb7_out {
                val |= 0x80;
            } else {
                val &= !0x80;
            }
        }
        val
    }

    fn clear_port_a_interrupts_on_access(&mut self) {
        self.set_ifr_bit(IFR_CA1, false);
        if self.ca2_auto_clear_on_porta_access() {
            self.set_ifr_bit(IFR_CA2, false);
        }
    }

    fn clear_port_b_interrupts_on_access(&mut self) {
        self.set_ifr_bit(IFR_CB1, false);
        if self.cb2_auto_clear_on_portb_access() {
            self.set_ifr_bit(IFR_CB2, false);
        }
    }

    fn drive_ca2_access(&mut self) {
        match self.ca2_mode() {
            0b100 => self.ca2_handshake = true,
            0b101 => self.ca2_pulse_ticks = 1,
            _ => {}
        }
        self.update_outputs();
    }

    fn drive_cb2_access(&mut self) {
        match self.cb2_mode() {
            0b100 => self.cb2_handshake = true,
            0b101 => self.cb2_pulse_ticks = 1,
            _ => {}
        }
        self.update_outputs();
    }

    fn update_outputs(&mut self) {
        self.ca2_output_enable = !self.ca2_is_input();
        self.cb2_output_enable = !self.cb2_is_input() || self.shift_mode() >= 4;
        self.cb1_output_enable = matches!(self.shift_mode(), 1 | 2 | 4 | 5 | 6);

        self.ca2_out = match self.ca2_mode() {
            0b100 => !self.ca2_handshake,
            0b101 => self.ca2_pulse_ticks == 0,
            0b110 => false,
            0b111 => true,
            _ => self.ca2_level,
        };

        self.cb2_out = if self.shift_mode() >= 4 {
            self.cb2_out
        } else {
            match self.cb2_mode() {
                0b100 => !self.cb2_handshake,
                0b101 => self.cb2_pulse_ticks == 0,
                0b110 => false,
                0b111 => true,
                _ => self.cb2_level,
            }
        };
    }

    fn set_ifr_bit(&mut self, mask: u8, enabled: bool) {
        if enabled {
            self.ifr |= mask;
        } else {
            self.ifr &= !mask;
        }
        self.update_irq();
    }

    fn edge_matches(&self, old: bool, new: bool, positive: bool) -> bool {
        if positive { !old && new } else { old && !new }
    }

    fn ca2_mode(&self) -> u8 {
        (self.pcr >> 1) & 0x07
    }

    fn cb2_mode(&self) -> u8 {
        (self.pcr >> 5) & 0x07
    }

    fn ca2_is_input(&self) -> bool {
        self.ca2_mode() < 0b100
    }

    fn cb2_is_input(&self) -> bool {
        self.cb2_mode() < 0b100
    }

    fn ca2_auto_clear_on_porta_access(&self) -> bool {
        self.ca2_is_input() && (self.ca2_mode() & 0b010) == 0
    }

    fn cb2_auto_clear_on_portb_access(&self) -> bool {
        self.cb2_is_input() && (self.cb2_mode() & 0b010) == 0
    }

    fn shift_mode(&self) -> u8 {
        (self.acr >> 2) & 0x07
    }

    fn shift_mode_irq_enabled(&self) -> bool {
        !matches!(self.shift_mode(), 0 | 4)
    }
}
