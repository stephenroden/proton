use std::collections::VecDeque;

const REG1_PARASITE_TO_HOST_CAPACITY: usize = 24;
const REG3_FIFO_CAPACITY: usize = 2;

const FLAG_Q: u8 = 1 << 0;
const FLAG_I: u8 = 1 << 1;
const FLAG_J: u8 = 1 << 2;
const FLAG_M: u8 = 1 << 3;
const FLAG_V: u8 = 1 << 4;
const FLAG_P: u8 = 1 << 5;
const FLAG_T: u8 = 1 << 6;
const FLAG_S: u8 = 1 << 7;
const CONTROL_MASK: u8 = FLAG_Q | FLAG_I | FLAG_J | FLAG_M | FLAG_V | FLAG_P;

#[derive(Debug, Default)]
pub struct TubeUla {
    enabled: bool,
    control: u8,
    parasite_reset_release_edge: bool,
    reg1_parasite_to_host: VecDeque<u8>,
    reg1_host_to_parasite: Option<u8>,
    reg2_parasite_to_host: Option<u8>,
    reg2_host_to_parasite: Option<u8>,
    reg3_parasite_to_host: VecDeque<u8>,
    reg3_host_to_parasite: VecDeque<u8>,
    reg3_parasite_to_host_ready: bool,
    reg3_host_to_parasite_ready: bool,
    reg4_parasite_to_host: Option<u8>,
    reg4_host_to_parasite: Option<u8>,
    reg1_host_read_count: u64,
    reg3_host_write_count: u64,
    reg3_parasite_read_count: u64,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug)]
pub struct TubeDebugState {
    pub control: u8,
    pub reg1_parasite_to_host_len: usize,
    pub reg1_host_to_parasite_present: bool,
    pub reg2_parasite_to_host_present: bool,
    pub reg2_host_to_parasite_present: bool,
    pub reg3_parasite_to_host_len: usize,
    pub reg3_host_to_parasite_len: usize,
    pub reg4_parasite_to_host_present: bool,
    pub reg4_host_to_parasite_present: bool,
}

impl TubeUla {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if enabled {
            self.hard_reset();
        } else {
            self.control = 0;
            self.clear_registers();
            self.seed_reset_r3_dummy_byte();
            self.parasite_reset_release_edge = false;
        }
    }

    pub fn hard_reset(&mut self) {
        self.control = 0;
        self.clear_registers();
        self.seed_reset_r3_dummy_byte();
        self.parasite_reset_release_edge = false;
    }

    pub fn host_irq_active(&self) -> bool {
        self.enabled && self.control_flag(FLAG_Q) && self.reg4_parasite_to_host.is_some()
    }

    pub fn parasite_irq_active(&self) -> bool {
        self.enabled
            && ((self.control_flag(FLAG_I) && self.reg1_host_to_parasite.is_some())
                || (self.control_flag(FLAG_J) && self.reg4_host_to_parasite.is_some()))
    }

    pub fn parasite_nmi_active(&self) -> bool {
        self.enabled
            && self.control_flag(FLAG_M)
            && (self.reg3_host_to_parasite_data_available()
                || self.reg3_parasite_to_host.is_empty())
    }

    pub fn parasite_reset_active(&self) -> bool {
        self.enabled && self.control_flag(FLAG_P)
    }

    pub fn take_parasite_reset_edge(&mut self) -> bool {
        let edge = self.parasite_reset_release_edge;
        self.parasite_reset_release_edge = false;
        edge
    }

    pub fn read_host(&mut self, offset: u8) -> u8 {
        if !self.enabled {
            return 0x00;
        }

        match offset & 0x07 {
            0x00 => self.host_status_byte(self.reg1_host_status()),
            0x01 => {
                let had_data = !self.reg1_parasite_to_host.is_empty();
                let value = self.reg1_parasite_to_host.pop_front().unwrap_or(0x00);
                if had_data {
                    self.reg1_host_read_count = self.reg1_host_read_count.saturating_add(1);
                }
                value
            }
            0x02 => self.simple_status_byte(
                self.reg2_parasite_to_host.is_some(),
                self.reg2_host_to_parasite.is_none(),
            ),
            0x03 => self.reg2_parasite_to_host.take().unwrap_or(0x00),
            0x04 => self.simple_status_byte(
                self.reg3_parasite_to_host_data_available(),
                self.reg3_host_to_parasite_not_full(),
            ),
            0x05 => {
                let had_data = self.reg3_parasite_to_host_data_available();
                let value = if had_data {
                    self.reg3_parasite_to_host.pop_front().unwrap_or(0x00)
                } else {
                    0x00
                };
                if had_data && self.reg3_parasite_to_host.is_empty() {
                    self.reg3_parasite_to_host_ready = false;
                }
                value
            }
            0x06 => self.simple_status_byte(
                self.reg4_parasite_to_host.is_some(),
                self.reg4_host_to_parasite.is_none(),
            ),
            0x07 => self.reg4_parasite_to_host.take().unwrap_or(0x00),
            _ => 0x00,
        }
    }

    pub fn write_host(&mut self, offset: u8, value: u8) {
        if !self.enabled {
            return;
        }

        match offset & 0x07 {
            0x00 => self.write_control(value),
            0x01 => {
                if self.reg1_host_to_parasite.is_none() {
                    self.reg1_host_to_parasite = Some(value);
                }
            }
            0x03 => {
                if self.reg2_host_to_parasite.is_none() {
                    self.reg2_host_to_parasite = Some(value);
                }
            }
            0x05 => {
                if self.reg3_host_to_parasite_not_full()
                    && self.reg3_host_to_parasite.len() < REG3_FIFO_CAPACITY
                {
                    self.reg3_host_to_parasite.push_back(value);
                    if self.reg3_host_to_parasite.len() >= self.reg3_required_bytes() {
                        self.reg3_host_to_parasite_ready = true;
                    }
                    self.reg3_host_write_count = self.reg3_host_write_count.saturating_add(1);
                }
            }
            0x07 => {
                if self.reg4_host_to_parasite.is_none() {
                    self.reg4_host_to_parasite = Some(value);
                }
            }
            _ => {}
        }
    }

    pub fn read_parasite(&mut self, offset: u8) -> u8 {
        if !self.enabled {
            return 0x00;
        }

        match offset & 0x07 {
            0x00 => self.parasite_status_byte(self.reg1_parasite_status()),
            0x01 => self.reg1_host_to_parasite.take().unwrap_or(0x00),
            0x02 => self.simple_status_byte(
                self.reg2_host_to_parasite.is_some(),
                self.reg2_parasite_to_host.is_none(),
            ),
            0x03 => self.reg2_host_to_parasite.take().unwrap_or(0x00),
            0x04 => self.simple_status_byte(
                self.reg3_host_to_parasite_data_available()
                    || self.reg3_parasite_to_host.is_empty(),
                self.reg3_parasite_to_host_not_full(),
            ),
            0x05 => {
                let had_data = self.reg3_host_to_parasite_data_available();
                let value = self.reg3_host_to_parasite.pop_front().unwrap_or(0x00);
                if had_data {
                    self.reg3_parasite_read_count = self.reg3_parasite_read_count.saturating_add(1);
                }
                if self.reg3_host_to_parasite.is_empty() {
                    self.reg3_host_to_parasite_ready = false;
                }
                value
            }
            0x06 => self.simple_status_byte(
                self.reg4_host_to_parasite.is_some(),
                self.reg4_parasite_to_host.is_none(),
            ),
            0x07 => self.reg4_host_to_parasite.take().unwrap_or(0x00),
            _ => 0x00,
        }
    }

    pub fn write_parasite(&mut self, offset: u8, value: u8) {
        if !self.enabled {
            return;
        }

        match offset & 0x07 {
            0x01 => {
                if self.reg1_parasite_to_host.len() < REG1_PARASITE_TO_HOST_CAPACITY {
                    self.reg1_parasite_to_host.push_back(value);
                }
            }
            0x03 => {
                if self.reg2_parasite_to_host.is_none() {
                    self.reg2_parasite_to_host = Some(value);
                }
            }
            0x05 => {
                if self.reg3_parasite_to_host_not_full()
                    && self.reg3_parasite_to_host.len() < REG3_FIFO_CAPACITY
                {
                    self.reg3_parasite_to_host.push_back(value);
                    if self.reg3_parasite_to_host.len() >= self.reg3_required_bytes() {
                        self.reg3_parasite_to_host_ready = true;
                    }
                }
            }
            0x07 => {
                if self.reg4_parasite_to_host.is_none() {
                    self.reg4_parasite_to_host = Some(value);
                }
            }
            _ => {}
        }
    }

    pub fn write_parasite_control(&mut self, value: u8) {
        if !self.enabled {
            return;
        }
        self.write_control(value);
    }

    fn control_flag(&self, flag: u8) -> bool {
        self.control & flag != 0
    }

    fn reg3_required_bytes(&self) -> usize {
        if self.control_flag(FLAG_V) {
            REG3_FIFO_CAPACITY
        } else {
            1
        }
    }

    fn reg3_capacity(&self) -> usize {
        self.reg3_required_bytes()
    }

    fn seed_reset_r3_dummy_byte(&mut self) {
        self.reg3_parasite_to_host.push_back(0x00);
        self.reg3_parasite_to_host_ready = true;
    }

    fn clear_registers(&mut self) {
        self.reg1_parasite_to_host.clear();
        self.reg1_host_to_parasite = None;
        self.reg2_parasite_to_host = None;
        self.reg2_host_to_parasite = None;
        self.reg3_parasite_to_host.clear();
        self.reg3_host_to_parasite.clear();
        self.reg3_parasite_to_host_ready = false;
        self.reg3_host_to_parasite_ready = false;
        self.reg4_parasite_to_host = None;
        self.reg4_host_to_parasite = None;
    }

    fn write_control(&mut self, value: u8) {
        if value & FLAG_T != 0 {
            self.clear_registers();
            self.seed_reset_r3_dummy_byte();
        }

        let update_mask = value & CONTROL_MASK;
        if update_mask == 0 {
            return;
        }

        let before = self.control & CONTROL_MASK;
        if value & FLAG_S != 0 {
            self.control |= update_mask;
        } else {
            self.control &= !update_mask;
        }
        self.control &= CONTROL_MASK;

        let after = self.control & CONTROL_MASK;
        if before & FLAG_P != 0 && after & FLAG_P == 0 {
            self.parasite_reset_release_edge = true;
        }
    }

    fn host_status_byte(&self, reg_status: u8) -> u8 {
        reg_status | (self.control & CONTROL_MASK)
    }

    fn parasite_status_byte(&self, reg_status: u8) -> u8 {
        reg_status | (self.control & CONTROL_MASK)
    }

    fn reg1_host_status(&self) -> u8 {
        self.simple_status_byte(
            !self.reg1_parasite_to_host.is_empty(),
            self.reg1_host_to_parasite.is_none(),
        )
    }

    fn reg1_parasite_status(&self) -> u8 {
        self.simple_status_byte(
            self.reg1_host_to_parasite.is_some(),
            self.reg1_parasite_to_host.len() < REG1_PARASITE_TO_HOST_CAPACITY,
        )
    }

    fn reg3_host_to_parasite_data_available(&self) -> bool {
        !self.reg3_host_to_parasite.is_empty() && self.reg3_host_to_parasite_ready
    }

    fn reg3_host_to_parasite_not_full(&self) -> bool {
        self.reg3_host_to_parasite.len() < self.reg3_capacity()
    }

    fn reg3_parasite_to_host_data_available(&self) -> bool {
        !self.reg3_parasite_to_host.is_empty() && self.reg3_parasite_to_host_ready
    }

    fn reg3_parasite_to_host_not_full(&self) -> bool {
        self.reg3_parasite_to_host.len() < self.reg3_capacity()
    }

    fn simple_status_byte(&self, data_available: bool, not_full: bool) -> u8 {
        (u8::from(data_available) << 7) | (u8::from(not_full) << 6)
    }

    #[cfg(test)]
    pub fn reg1_host_read_count(&self) -> u64 {
        self.reg1_host_read_count
    }

    #[cfg(test)]
    pub fn reg3_host_write_count(&self) -> u64 {
        self.reg3_host_write_count
    }

    #[cfg(test)]
    pub fn reg3_parasite_read_count(&self) -> u64 {
        self.reg3_parasite_read_count
    }

    #[cfg(test)]
    pub fn debug_state(&self) -> TubeDebugState {
        TubeDebugState {
            control: self.control,
            reg1_parasite_to_host_len: self.reg1_parasite_to_host.len(),
            reg1_host_to_parasite_present: self.reg1_host_to_parasite.is_some(),
            reg2_parasite_to_host_present: self.reg2_parasite_to_host.is_some(),
            reg2_host_to_parasite_present: self.reg2_host_to_parasite.is_some(),
            reg3_parasite_to_host_len: self.reg3_parasite_to_host.len(),
            reg3_host_to_parasite_len: self.reg3_host_to_parasite.len(),
            reg4_parasite_to_host_present: self.reg4_parasite_to_host.is_some(),
            reg4_host_to_parasite_present: self.reg4_host_to_parasite.is_some(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FLAG_I, FLAG_M, FLAG_P, FLAG_S, FLAG_T, FLAG_V, TubeUla};

    #[test]
    fn disabled_tube_reads_as_absent() {
        let mut tube = TubeUla::new();
        assert_eq!(tube.read_host(0), 0x00);
    }

    #[test]
    fn host_can_toggle_control_bits_when_tube_present() {
        let mut tube = TubeUla::new();
        tube.set_enabled(true);

        tube.write_host(0, FLAG_S | FLAG_I);
        assert_eq!(tube.control & FLAG_I, FLAG_I);
        assert_eq!(tube.read_host(0) & FLAG_I, FLAG_I);

        tube.write_host(0, FLAG_I);
        assert_eq!(tube.control & FLAG_I, 0);
    }

    #[test]
    fn register_one_moves_data_between_parasite_and_host() {
        let mut tube = TubeUla::new();
        tube.set_enabled(true);

        tube.write_parasite(1, 0x34);
        assert_eq!(tube.read_host(0) & 0x80, 0x80);
        assert_eq!(tube.read_host(1), 0x34);
        assert_eq!(tube.read_host(0) & 0x80, 0x00);

        tube.write_host(1, 0x56);
        assert_eq!(tube.read_parasite(0) & 0x80, 0x80);
        assert_eq!(tube.read_parasite(1), 0x56);
    }

    #[test]
    fn register_three_requires_two_bytes_in_two_byte_mode() {
        let mut tube = TubeUla::new();
        tube.set_enabled(true);
        tube.write_host(0, FLAG_S | FLAG_V);

        tube.write_host(5, 0x12);
        assert_eq!(tube.read_parasite(4) & 0x80, 0x00);

        tube.write_host(5, 0x34);
        assert_eq!(tube.read_parasite(4) & 0x80, 0x80);
        assert_eq!(tube.read_parasite(5), 0x12);
        assert_eq!(tube.read_parasite(4) & 0x80, 0x80);
        assert_eq!(tube.read_host(4) & 0x40, 0x40);
        assert_eq!(tube.read_parasite(5), 0x34);
        assert_eq!(tube.read_parasite(4) & 0x40, 0x40);
        assert_eq!(tube.read_host(4) & 0x40, 0x40);
    }

    #[test]
    fn register_three_is_one_byte_deep_in_default_mode() {
        let mut tube = TubeUla::new();
        tube.set_enabled(true);

        assert_eq!(tube.read_host(4) & 0x40, 0x40);
        tube.write_host(5, 0x12);
        assert_eq!(tube.read_host(4) & 0x40, 0x00);

        assert_eq!(tube.read_parasite(5), 0x12);
        assert_eq!(tube.read_host(4) & 0x40, 0x40);
    }

    #[test]
    fn soft_clear_purges_data_but_keeps_control_bits() {
        let mut tube = TubeUla::new();
        tube.set_enabled(true);
        tube.write_host(0, FLAG_S | FLAG_I);
        tube.write_host(1, 0xA5);

        tube.write_host(0, FLAG_T);
        assert_eq!(tube.control & FLAG_I, FLAG_I);
        assert_eq!(tube.read_parasite(1), 0x00);
    }

    #[test]
    fn hard_reset_seeds_r3_with_dummy_byte() {
        let mut tube = TubeUla::new();
        tube.set_enabled(true);

        assert_eq!(tube.read_host(4) & 0x80, 0x80);
        assert_eq!(tube.read_host(5), 0x00);
        assert_eq!(tube.read_host(4) & 0x80, 0x00);
    }

    #[test]
    fn parasite_reset_is_held_while_p_is_set_and_released_on_clear() {
        let mut tube = TubeUla::new();
        tube.set_enabled(true);

        tube.write_host(0, FLAG_S | FLAG_P);
        assert!(tube.parasite_reset_active());
        assert!(!tube.take_parasite_reset_edge());

        tube.write_host(0, FLAG_P);
        assert!(!tube.parasite_reset_active());
        assert!(tube.take_parasite_reset_edge());
        assert!(!tube.take_parasite_reset_edge());
    }

    #[test]
    fn parasite_nmi_asserts_when_r3_data_ready_for_current_mode() {
        let mut tube = TubeUla::new();
        tube.set_enabled(true);
        tube.write_host(0, FLAG_S | FLAG_M | FLAG_V);

        tube.write_host(5, 0x12);
        assert!(!tube.parasite_nmi_active());

        tube.write_host(5, 0x34);
        assert!(tube.parasite_nmi_active());
        assert_eq!(tube.read_parasite(5), 0x12);
        assert!(tube.parasite_nmi_active());
        assert_eq!(tube.read_parasite(5), 0x34);
        assert!(!tube.parasite_nmi_active());
    }

    #[test]
    fn parasite_nmi_asserts_when_register_three_output_has_space() {
        let mut tube = TubeUla::new();
        tube.set_enabled(true);
        tube.write_host(0, FLAG_S | FLAG_M);

        assert!(!tube.parasite_nmi_active());
        assert_eq!(tube.read_host(5), 0x00);
        assert!(tube.parasite_nmi_active());

        tube.write_parasite(5, 0x56);
        assert!(!tube.parasite_nmi_active());
    }

    #[test]
    fn z80_path_can_write_control_register() {
        let mut tube = TubeUla::new();
        tube.set_enabled(true);

        tube.write_parasite_control(FLAG_S | FLAG_I);

        assert_eq!(tube.control & FLAG_I, FLAG_I);
        assert_eq!(tube.read_host(0) & FLAG_I, FLAG_I);
    }
}
