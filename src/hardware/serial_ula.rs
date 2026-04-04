/// Serial ULA (FE10) — controls serial/tape baud rates and cassette motor.
pub struct SerialUla {
    control: u8,
}

impl SerialUla {
    pub fn new() -> Self {
        Self { control: 0x00 }
    }

    pub fn reset(&mut self) {
        self.control = 0x00;
    }

    pub fn read(&self) -> u8 {
        self.control
    }

    pub fn write(&mut self, val: u8) {
        self.control = val;
    }

    pub fn motor_on(&self) -> bool {
        (self.control & 0x80) != 0
    }

    pub fn rx_baud(&self) -> u32 {
        baud_from_sel((self.control >> 3) & 0x07)
    }

    pub fn tx_baud(&self) -> u32 {
        baud_from_sel(self.control & 0x07)
    }
}

fn baud_from_sel(sel: u8) -> u32 {
    match sel & 0x07 {
        0 => 19_200,
        1 => 1_200,
        2 => 4_800,
        3 => 150,
        4 => 9_600,
        5 => 300,
        6 => 2_400,
        7 => 75,
        _ => 19_200,
    }
}
