/// 32 KB main RAM
pub struct Ram {
    data: Box<[u8; 0x8000]>,
}

impl Ram {
    pub fn new() -> Self {
        let data = std::array::from_fn(|idx| if idx < 0x100 { 0x00 } else { 0xFF });
        Self {
            data: Box::new(data),
        }
    }

    #[inline(always)]
    pub fn read(&self, addr: u16) -> u8 {
        self.data[(addr & 0x7FFF) as usize]
    }

    #[inline(always)]
    pub fn write(&mut self, addr: u16, val: u8) {
        self.data[(addr & 0x7FFF) as usize] = val;
    }

    pub fn as_slice(&self) -> &[u8] {
        self.data.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::Ram;

    #[test]
    fn power_on_pattern_zeros_page_zero_and_ffs_the_rest() {
        let ram = Ram::new();
        assert_eq!(ram.read(0x0000), 0x00);
        assert_eq!(ram.read(0x00FF), 0x00);
        assert_eq!(ram.read(0x0100), 0xFF);
        assert_eq!(ram.read(0x7FFF), 0xFF);
    }
}

/// ROM slot (read-only once loaded)
pub struct Rom {
    data: Vec<u8>,
}

impl Rom {
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self { data: bytes }
    }

    pub fn read(&self, offset: u16) -> u8 {
        let idx = offset as usize;
        if idx < self.data.len() {
            self.data[idx]
        } else {
            0xFF
        }
    }
}

/// Paged ROM bank — holds up to 16 ROM slots (BBC supports 16 paged ROMs)
pub struct PagedRom {
    slots: [Option<Rom>; 16],
    pub selected: u8,
}

impl PagedRom {
    pub fn new() -> Self {
        Self {
            slots: std::array::from_fn(|_| None),
            selected: 0,
        }
    }

    pub fn insert(&mut self, slot: u8, rom: Rom) {
        self.slots[slot as usize] = Some(rom);
    }

    pub fn read(&self, offset: u16) -> u8 {
        match &self.slots[self.selected as usize] {
            Some(rom) => rom.read(offset),
            None => 0xFF,
        }
    }
}
