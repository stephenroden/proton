/// 6850 ACIA — serial port with comprehensive RX/TX behavior.
pub struct Acia {
    control: u8,
    status: u8,
    rx_data: u8,
    rx_data_shift: u8,
    tx_data: u8,
    rx_shift: u8,
    tx_shift: u8,
    rx_bit_index: u8,
    tx_bit_index: u8,
    rx_busy: bool,
    tx_busy: bool,
    rx_parity: u8,
    tx_parity: u8,
    rx_clock_accum: f64,
    tx_clock_accum: f64,
    tx_divider_counter: u8,
    rx_start_counter: u8,
    rx_sample_counter: u8,
    rxd: bool,
    cts: bool,
    dcd: bool,
    txd: bool,
    rx_depth: u8,
}

impl Acia {
    const CPU_CLOCK_HZ: f64 = 2_000_000.0;
    pub fn new() -> Self {
        Self {
            control: 0,
            status: 0x02, // TDRE set — transmit data register empty (ready)
            rx_data: 0,
            rx_data_shift: 0,
            tx_data: 0,
            rx_shift: 0,
            tx_shift: 0,
            rx_bit_index: 0,
            tx_bit_index: 0,
            rx_busy: false,
            tx_busy: false,
            rx_parity: 0,
            tx_parity: 0,
            rx_clock_accum: 0.0,
            tx_clock_accum: 0.0,
            tx_divider_counter: 0,
            rx_start_counter: 0,
            rx_sample_counter: 0,
            rxd: true,
            cts: true,
            dcd: true,
            txd: true,
            rx_depth: 0,
        }
    }

    pub fn read(&mut self, reg: u8) -> u8 {
        match reg & 0x01 {
            0 => self.status_with_lines(),
            _ => {
                let val = self.rx_data;
                self.status &= !0x04; // DCD pulse is cleared by reading RX data.
                self.status &= !0x10; // FE
                self.status &= !0x20; // OVRN
                self.status &= !0x40; // PE
                if self.rx_depth > 0 {
                    self.rx_depth -= 1;
                }
                if self.rx_depth > 0 {
                    self.rx_data = self.rx_data_shift;
                    self.status |= 0x01; // RDRF
                } else {
                    self.status &= !0x01; // RDRF
                }
                self.update_irq();
                val
            }
        }
    }

    pub fn write(&mut self, reg: u8, val: u8) {
        match reg & 0x01 {
            0 => {
                if (val & 0x03) == 0x03 {
                    self.reset();
                } else {
                    self.control = val;
                    self.update_irq();
                }
            }
            _ => {
                self.tx_data = val;
                self.status &= !0x02; // TDRE clear
            }
        }
    }

    pub fn can_receive(&self) -> bool {
        self.rx_depth < 2
    }

    pub fn receive_byte(&mut self, val: u8) {
        self.push_received_byte(val);
    }

    #[allow(dead_code)]
    pub fn set_dcd(&mut self, carrier_present: bool) {
        self.dcd = carrier_present;
        if carrier_present {
            self.status |= 0x04;
        } else {
            self.status &= !0x04;
        }
        self.update_irq();
    }

    pub fn irq(&self) -> bool {
        (self.status & 0x80) != 0
    }

    pub fn framing(&self) -> (u8, u8, ParityMode) {
        let word = (self.control >> 2) & 0x07;
        match word {
            0b000 => (7, 2, ParityMode::Even),
            0b001 => (7, 2, ParityMode::Odd),
            0b010 => (7, 1, ParityMode::Even),
            0b011 => (7, 1, ParityMode::Odd),
            0b100 => (8, 2, ParityMode::None),
            0b101 => (8, 1, ParityMode::None),
            0b110 => (8, 1, ParityMode::Even),
            0b111 => (8, 1, ParityMode::Odd),
            _ => (8, 1, ParityMode::None),
        }
    }

    #[allow(dead_code)]
    pub fn txd(&self) -> bool {
        self.txd
    }

    pub fn tick_cpu_cycle(
        &mut self,
        rxd: bool,
        cts: bool,
        dcd: bool,
        rx_clock_hz: f64,
        tx_clock_hz: f64,
    ) {
        self.rxd = rxd;
        self.cts = cts;
        if self.dcd != dcd {
            self.dcd = dcd;
            if dcd {
                self.status |= 0x04;
            } else {
                self.status &= !0x04;
            }
            self.update_irq();
        }

        if (self.control & 0x03) == 0x03 {
            return;
        }

        let divisor = self.clock_divisor();
        if rx_clock_hz > 0.0 {
            self.rx_clock_accum += rx_clock_hz / Self::CPU_CLOCK_HZ;
            while self.rx_clock_accum >= 1.0 {
                self.rx_clock_accum -= 1.0;
                self.rx_clock_tick(divisor);
            }
        }
        if tx_clock_hz > 0.0 {
            self.tx_clock_accum += tx_clock_hz / Self::CPU_CLOCK_HZ;
            while self.tx_clock_accum >= 1.0 {
                self.tx_clock_accum -= 1.0;
                self.tx_clock_tick(divisor);
            }
        }
    }

    pub fn can_advance_idle_cpu_cycles(
        &self,
        rxd: bool,
        _cts: bool,
        _dcd: bool,
        rx_clock_hz: f64,
        tx_clock_hz: f64,
    ) -> bool {
        if self.rx_busy || self.tx_busy {
            return false;
        }
        if self.rxd != rxd {
            return false;
        }
        if !rxd || (self.status & 0x02) == 0 {
            return false;
        }
        if (self.control & 0x03) == 0x03 {
            return true;
        }
        rx_clock_hz >= 0.0 && tx_clock_hz >= 0.0
    }

    pub fn advance_idle_cpu_cycles(
        &mut self,
        cpu_cycles: u32,
        rxd: bool,
        cts: bool,
        dcd: bool,
        rx_clock_hz: f64,
        tx_clock_hz: f64,
    ) {
        self.rxd = rxd;
        self.cts = cts;
        if self.dcd != dcd {
            self.dcd = dcd;
            if dcd {
                self.status |= 0x04;
            } else {
                self.status &= !0x04;
            }
            self.update_irq();
        }

        if (self.control & 0x03) == 0x03 {
            return;
        }

        let divisor = self.clock_divisor();
        if rx_clock_hz > 0.0 {
            let total = self.rx_clock_accum + cpu_cycles as f64 * rx_clock_hz / Self::CPU_CLOCK_HZ;
            let ticks = total.floor();
            self.rx_clock_accum = total - ticks;
        }
        if tx_clock_hz > 0.0 {
            let total = self.tx_clock_accum + cpu_cycles as f64 * tx_clock_hz / Self::CPU_CLOCK_HZ;
            let ticks = total.floor() as u64;
            self.tx_clock_accum = total - ticks as f64;
            if divisor > 1 {
                self.tx_divider_counter =
                    ((u64::from(self.tx_divider_counter) + ticks) % u64::from(divisor)) as u8;
            }
        }
    }

    fn clock_divisor(&self) -> u8 {
        match self.control & 0x03 {
            0x00 => 1,
            0x01 => 16,
            0x02 => 64,
            _ => 1,
        }
    }

    fn status_with_lines(&self) -> u8 {
        let mut status = self.status;
        if self.status & 0x04 != 0 {
            status |= 0x04;
        } else {
            status &= !0x04;
        }
        if self.cts {
            status |= 0x08;
        } else {
            status &= !0x08;
        }
        status
    }

    fn rx_clock_tick(&mut self, divisor: u8) {
        if divisor == 1 {
            if !self.rx_busy {
                if !self.rxd {
                    self.rx_busy = true;
                    self.rx_bit_index = 0;
                    self.rx_shift = 0;
                    self.rx_parity = 0;
                }
            } else {
                self.rx_tick();
            }
            return;
        }

        let half_bit = divisor / 2;
        if !self.rx_busy {
            if !self.rxd {
                self.rx_start_counter = self.rx_start_counter.saturating_add(1);
                if self.rx_start_counter >= half_bit {
                    self.rx_busy = true;
                    self.rx_bit_index = 0;
                    self.rx_shift = 0;
                    self.rx_parity = 0;
                    self.rx_sample_counter = divisor;
                    self.rx_start_counter = 0;
                }
            } else {
                self.rx_start_counter = 0;
            }
            return;
        }

        if self.rx_sample_counter > 0 {
            self.rx_sample_counter -= 1;
        }
        if self.rx_sample_counter == 0 {
            self.rx_tick();
            self.rx_sample_counter = divisor;
        }
    }

    fn rx_tick(&mut self) {
        let (data_bits, stop_bits, parity) = self.framing();
        if self.rx_bit_index < data_bits {
            if self.rxd {
                self.rx_shift |= 1 << self.rx_bit_index;
            }
            self.rx_parity ^= self.rxd as u8;
            self.rx_bit_index += 1;
            return;
        }

        if parity != ParityMode::None && self.rx_bit_index == data_bits {
            let expected = match parity {
                ParityMode::Even => self.rx_parity != 0,
                ParityMode::Odd => self.rx_parity == 0,
                ParityMode::None => true,
            };
            if self.rxd != expected {
                self.status |= 0x40; // PE
            }
            self.rx_bit_index = data_bits + 1;
            return;
        }

        // Stop bits
        if !self.rxd {
            self.status |= 0x10; // FE
        }
        self.rx_bit_index += 1;
        if self.rx_bit_index
            >= data_bits + stop_bits + if parity != ParityMode::None { 1 } else { 0 }
        {
            self.push_received_byte(self.rx_shift);
            self.rx_busy = false;
            self.update_irq();
        }
    }

    fn tx_clock_tick(&mut self, divisor: u8) {
        self.tx_divider_counter = self.tx_divider_counter.saturating_add(1);
        if self.tx_divider_counter < divisor {
            return;
        }
        self.tx_divider_counter = 0;
        self.tx_tick();
    }

    fn tx_tick(&mut self) {
        let (data_bits, stop_bits, parity) = self.framing();
        let tx_control = (self.control >> 5) & 0x03;
        let tx_int_enable = tx_control == 0x01;
        if tx_control == 0x03 {
            self.txd = false;
            self.update_irq();
            return;
        }
        if tx_control == 0x02 {
            self.txd = true;
            self.update_irq();
            return;
        }

        if !self.tx_busy {
            if (self.status & 0x02) == 0 && !self.cts {
                self.tx_shift = self.tx_data;
                self.tx_bit_index = 0;
                self.tx_parity = 0;
                self.tx_busy = true;
                self.txd = false; // start bit
                self.status |= 0x02; // TDRE set once shift register loads
                if tx_int_enable {
                    self.update_irq();
                }
            } else {
                if tx_int_enable {
                    self.update_irq();
                }
            }
            return;
        }

        if self.tx_bit_index < data_bits {
            let bit = (self.tx_shift >> self.tx_bit_index) & 0x01;
            self.txd = bit != 0;
            self.tx_parity ^= bit;
            self.tx_bit_index += 1;
            return;
        }

        if parity != ParityMode::None && self.tx_bit_index == data_bits {
            let parity_bit = match parity {
                ParityMode::Even => self.tx_parity == 1,
                ParityMode::Odd => self.tx_parity == 0,
                ParityMode::None => false,
            };
            self.txd = parity_bit;
            self.tx_bit_index += 1;
            return;
        }

        self.txd = true;
        self.tx_bit_index += 1;
        let total_bits = data_bits + stop_bits + if parity != ParityMode::None { 1 } else { 0 };
        if self.tx_bit_index > total_bits {
            self.tx_busy = false;
            self.status |= 0x02; // TDRE
            if tx_int_enable {
                self.update_irq();
            }
        }
    }

    fn update_irq(&mut self) {
        let rx_int_enable = (self.control & 0x80) != 0;
        let tx_control = (self.control >> 5) & 0x03;
        let tx_int_enable = tx_control == 0x01;
        let rdrf = (self.status & 0x01) != 0;
        let tdre = (self.status & 0x02) != 0;
        let dcd = (self.status & 0x04) != 0;
        let ovrn = (self.status & 0x20) != 0;
        let irq = (rx_int_enable && (rdrf || ovrn || dcd)) || (tx_int_enable && tdre);
        if irq {
            self.status |= 0x80;
        } else {
            self.status &= !0x80;
        }
    }

    pub fn reset(&mut self) {
        self.control = 0;
        self.status = 0x02;
        self.rx_data = 0;
        self.rx_data_shift = 0;
        self.tx_data = 0;
        self.rx_shift = 0;
        self.tx_shift = 0;
        self.rx_bit_index = 0;
        self.tx_bit_index = 0;
        self.rx_busy = false;
        self.tx_busy = false;
        self.rx_parity = 0;
        self.tx_parity = 0;
        self.rx_clock_accum = 0.0;
        self.tx_clock_accum = 0.0;
        self.tx_divider_counter = 0;
        self.rx_start_counter = 0;
        self.rx_sample_counter = 0;
        self.rxd = true;
        self.cts = true;
        self.dcd = false;
        self.txd = true;
        self.rx_depth = 0;
    }

    fn push_received_byte(&mut self, val: u8) {
        self.status &= !0x20; // clear stale OVRN before updating queue state
        match self.rx_depth {
            0 => {
                self.rx_data = val;
                self.rx_depth = 1;
            }
            1 => {
                self.rx_data_shift = val;
                self.rx_depth = 2;
            }
            _ => {
                // Third byte arrival: preserve the newest two bytes and flag overrun.
                self.rx_data = self.rx_data_shift;
                self.rx_data_shift = val;
                self.rx_depth = 2;
                self.status |= 0x20; // OVRN
            }
        }
        self.status |= 0x01; // RDRF
        self.update_irq();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ParityMode {
    None,
    Even,
    Odd,
}

#[cfg(test)]
mod idle_tests {
    use super::Acia;

    #[test]
    fn idle_bulk_advance_matches_per_cycle_clocking() {
        let mut bulk = Acia::new();
        let mut stepped = Acia::new();
        bulk.write(0, 0x00);
        stepped.write(0, 0x00);

        let cycles = 12_345;
        let rx_clock_hz = 19_200.0;
        let tx_clock_hz = 19_200.0;
        assert!(bulk.can_advance_idle_cpu_cycles(true, false, true, rx_clock_hz, tx_clock_hz));

        bulk.advance_idle_cpu_cycles(cycles, true, false, true, rx_clock_hz, tx_clock_hz);
        for _ in 0..cycles {
            stepped.tick_cpu_cycle(true, false, true, rx_clock_hz, tx_clock_hz);
        }

        assert_eq!(bulk.status, stepped.status);
        assert_eq!(bulk.txd, stepped.txd);
        assert_eq!(bulk.tx_divider_counter, stepped.tx_divider_counter);
        assert!((bulk.rx_clock_accum - stepped.rx_clock_accum).abs() < 1e-12);
        assert!((bulk.tx_clock_accum - stepped.tx_clock_accum).abs() < 1e-12);
    }
}
