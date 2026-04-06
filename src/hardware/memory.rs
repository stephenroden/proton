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

/// A sideways slot — either a read-only ROM or a read-write SRAM chip.
pub enum SidewaysSlot {
    Rom(Vec<u8>),
    Ram(Vec<u8>),
}

impl SidewaysSlot {
    fn read(&self, offset: u16) -> u8 {
        let data = match self {
            SidewaysSlot::Rom(d) | SidewaysSlot::Ram(d) => d,
        };
        data.get(offset as usize).copied().unwrap_or(0xFF)
    }

    fn write(&mut self, offset: u16, val: u8) {
        if let SidewaysSlot::Ram(data) = self {
            if let Some(b) = data.get_mut(offset as usize) {
                *b = val;
            }
        }
    }
}

/// Paged ROM bank — holds up to 16 sideways slots (BBC supports 16 paged ROMs)
pub struct PagedRom {
    slots: [Option<SidewaysSlot>; 16],
    pub selected: u8,
}

impl PagedRom {
    pub fn new() -> Self {
        Self {
            slots: std::array::from_fn(|_| None),
            selected: 0,
        }
    }

    /// Insert a read-only ROM into the given slot.
    pub fn insert(&mut self, slot: u8, rom: Rom) {
        self.slots[slot as usize] = Some(SidewaysSlot::Rom(rom.data));
    }

    /// Insert a read-write SRAM chip into the given slot, pre-loaded with data.
    pub fn insert_ram(&mut self, slot: u8, data: Vec<u8>) {
        self.slots[slot as usize] = Some(SidewaysSlot::Ram(data));
    }

    pub fn read(&self, offset: u16) -> u8 {
        match &self.slots[self.selected as usize] {
            Some(slot) => slot.read(offset),
            None => 0xFF,
        }
    }

    pub fn write(&mut self, offset: u16, val: u8) {
        if let Some(slot) = &mut self.slots[self.selected as usize] {
            slot.write(offset, val);
        }
    }
}

#[cfg(test)]
mod sideways_slot_tests {
    use super::PagedRom;
    use super::Rom;

    #[test]
    fn sram_slot_write_roundtrips() {
        let mut paged = PagedRom::new();
        paged.insert_ram(0, vec![0xFF; 0x4000]);
        paged.selected = 0;
        paged.write(0x0010, 0xA5);
        assert_eq!(paged.read(0x0010), 0xA5);
    }

    #[test]
    fn rom_slot_ignores_writes() {
        let mut paged = PagedRom::new();
        let data = vec![0x00; 0x4000];
        paged.insert(0, Rom::from_bytes(data));
        paged.selected = 0;
        paged.write(0x0010, 0xA5);
        assert_eq!(paged.read(0x0010), 0x00); // original data unchanged
    }
}
