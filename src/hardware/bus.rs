/// Anything the CPU can read from / write to
pub trait Bus {
    fn read(&mut self, addr: u16) -> u8;
    fn write(&mut self, addr: u16, val: u8);
}

/// Extension of Bus for CPUs with a separate I/O address space (e.g. Z80)
pub trait Z80Bus: Bus {
    fn io_read(&mut self, port: u16) -> u8;
    fn io_write(&mut self, port: u16, val: u8);
    /// Byte placed on the data bus by the interrupting device during INT acknowledge
    /// (used for IM2 vector table lookup: address = (I << 8) | int_vector_byte()).
    /// The Acorn Z80 second processor board hardwires this to 0xFE.
    fn int_vector_byte(&mut self) -> u8 {
        0xFF
    }
}
