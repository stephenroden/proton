use super::Via;

/// User VIA — printer port / user port (mostly pass-through for now)
pub struct UserVia {
    pub via: Via,
}

#[cfg(test)]
mod tests {
    use super::UserVia;

    #[test]
    fn reset_inputs_idle_high() {
        let mut via = UserVia::new();

        assert_eq!(via.via.read(0x0), 0xFF);
        assert_eq!(via.via.read(0x1), 0xFF);
    }
}

impl UserVia {
    pub fn new() -> Self {
        let mut via = Via::new();
        via.set_port_a_input(0xFF);
        via.set_port_b_input(0xFF);
        Self { via }
    }

    pub fn reset(&mut self) {
        self.via = Via::new();
        self.via.set_port_a_input(0xFF);
        self.via.set_port_b_input(0xFF);
    }

    pub fn read(&mut self, reg: u8) -> u8 {
        self.via.read(reg)
    }

    pub fn write(&mut self, reg: u8, val: u8) {
        self.via.write(reg, val);
    }
}
