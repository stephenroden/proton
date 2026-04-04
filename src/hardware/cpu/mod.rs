/// Disassemble one instruction at `pc`, reading bytes via `read`.
/// Returns `(line, instruction_byte_length)`.
/// Format: `$AAAA: BB BB BB  MNEMONIC operand`
pub fn disasm_one(pc: u16, read: impl Fn(u16) -> u8) -> (String, u8) {
    let op = read(pc);
    let b1 = read(pc.wrapping_add(1));
    let b2 = read(pc.wrapping_add(2));
    let abs16 = (b2 as u16) << 8 | b1 as u16;
    let rel_target = pc.wrapping_add(2).wrapping_add(b1 as i8 as u16);

    // (mnemonic, addressing_string, instruction_length)
    let (mn, operand, len): (&str, std::borrow::Cow<str>, u8) = match op {
        // LDA
        0xA9 => ("LDA", format!("#${b1:02X}").into(), 2),
        0xA5 => ("LDA", format!("${b1:02X}").into(), 2),
        0xB5 => ("LDA", format!("${b1:02X},X").into(), 2),
        0xAD => ("LDA", format!("${abs16:04X}").into(), 3),
        0xBD => ("LDA", format!("${abs16:04X},X").into(), 3),
        0xB9 => ("LDA", format!("${abs16:04X},Y").into(), 3),
        0xA1 => ("LDA", format!("(${b1:02X},X)").into(), 2),
        0xB1 => ("LDA", format!("(${b1:02X}),Y").into(), 2),
        // LDX
        0xA2 => ("LDX", format!("#${b1:02X}").into(), 2),
        0xA6 => ("LDX", format!("${b1:02X}").into(), 2),
        0xB6 => ("LDX", format!("${b1:02X},Y").into(), 2),
        0xAE => ("LDX", format!("${abs16:04X}").into(), 3),
        0xBE => ("LDX", format!("${abs16:04X},Y").into(), 3),
        // LDY
        0xA0 => ("LDY", format!("#${b1:02X}").into(), 2),
        0xA4 => ("LDY", format!("${b1:02X}").into(), 2),
        0xB4 => ("LDY", format!("${b1:02X},X").into(), 2),
        0xAC => ("LDY", format!("${abs16:04X}").into(), 3),
        0xBC => ("LDY", format!("${abs16:04X},X").into(), 3),
        // STA
        0x85 => ("STA", format!("${b1:02X}").into(), 2),
        0x95 => ("STA", format!("${b1:02X},X").into(), 2),
        0x8D => ("STA", format!("${abs16:04X}").into(), 3),
        0x9D => ("STA", format!("${abs16:04X},X").into(), 3),
        0x99 => ("STA", format!("${abs16:04X},Y").into(), 3),
        0x81 => ("STA", format!("(${b1:02X},X)").into(), 2),
        0x91 => ("STA", format!("(${b1:02X}),Y").into(), 2),
        // STX / STY
        0x86 => ("STX", format!("${b1:02X}").into(), 2),
        0x96 => ("STX", format!("${b1:02X},Y").into(), 2),
        0x8E => ("STX", format!("${abs16:04X}").into(), 3),
        0x84 => ("STY", format!("${b1:02X}").into(), 2),
        0x94 => ("STY", format!("${b1:02X},X").into(), 2),
        0x8C => ("STY", format!("${abs16:04X}").into(), 3),
        // Transfers
        0xAA => ("TAX", "".into(), 1),
        0xA8 => ("TAY", "".into(), 1),
        0x8A => ("TXA", "".into(), 1),
        0x98 => ("TYA", "".into(), 1),
        0xBA => ("TSX", "".into(), 1),
        0x9A => ("TXS", "".into(), 1),
        // Stack
        0x48 => ("PHA", "".into(), 1),
        0x08 => ("PHP", "".into(), 1),
        0x68 => ("PLA", "".into(), 1),
        0x28 => ("PLP", "".into(), 1),
        // ADC
        0x69 => ("ADC", format!("#${b1:02X}").into(), 2),
        0x65 => ("ADC", format!("${b1:02X}").into(), 2),
        0x75 => ("ADC", format!("${b1:02X},X").into(), 2),
        0x6D => ("ADC", format!("${abs16:04X}").into(), 3),
        0x7D => ("ADC", format!("${abs16:04X},X").into(), 3),
        0x79 => ("ADC", format!("${abs16:04X},Y").into(), 3),
        0x61 => ("ADC", format!("(${b1:02X},X)").into(), 2),
        0x71 => ("ADC", format!("(${b1:02X}),Y").into(), 2),
        // SBC
        0xE9 | 0xEB => ("SBC", format!("#${b1:02X}").into(), 2),
        0xE5 => ("SBC", format!("${b1:02X}").into(), 2),
        0xF5 => ("SBC", format!("${b1:02X},X").into(), 2),
        0xED => ("SBC", format!("${abs16:04X}").into(), 3),
        0xFD => ("SBC", format!("${abs16:04X},X").into(), 3),
        0xF9 => ("SBC", format!("${abs16:04X},Y").into(), 3),
        0xE1 => ("SBC", format!("(${b1:02X},X)").into(), 2),
        0xF1 => ("SBC", format!("(${b1:02X}),Y").into(), 2),
        // AND
        0x29 => ("AND", format!("#${b1:02X}").into(), 2),
        0x25 => ("AND", format!("${b1:02X}").into(), 2),
        0x35 => ("AND", format!("${b1:02X},X").into(), 2),
        0x2D => ("AND", format!("${abs16:04X}").into(), 3),
        0x3D => ("AND", format!("${abs16:04X},X").into(), 3),
        0x39 => ("AND", format!("${abs16:04X},Y").into(), 3),
        0x21 => ("AND", format!("(${b1:02X},X)").into(), 2),
        0x31 => ("AND", format!("(${b1:02X}),Y").into(), 2),
        // ORA
        0x09 => ("ORA", format!("#${b1:02X}").into(), 2),
        0x05 => ("ORA", format!("${b1:02X}").into(), 2),
        0x15 => ("ORA", format!("${b1:02X},X").into(), 2),
        0x0D => ("ORA", format!("${abs16:04X}").into(), 3),
        0x1D => ("ORA", format!("${abs16:04X},X").into(), 3),
        0x19 => ("ORA", format!("${abs16:04X},Y").into(), 3),
        0x01 => ("ORA", format!("(${b1:02X},X)").into(), 2),
        0x11 => ("ORA", format!("(${b1:02X}),Y").into(), 2),
        // EOR
        0x49 => ("EOR", format!("#${b1:02X}").into(), 2),
        0x45 => ("EOR", format!("${b1:02X}").into(), 2),
        0x55 => ("EOR", format!("${b1:02X},X").into(), 2),
        0x4D => ("EOR", format!("${abs16:04X}").into(), 3),
        0x5D => ("EOR", format!("${abs16:04X},X").into(), 3),
        0x59 => ("EOR", format!("${abs16:04X},Y").into(), 3),
        0x41 => ("EOR", format!("(${b1:02X},X)").into(), 2),
        0x51 => ("EOR", format!("(${b1:02X}),Y").into(), 2),
        // CMP
        0xC9 => ("CMP", format!("#${b1:02X}").into(), 2),
        0xC5 => ("CMP", format!("${b1:02X}").into(), 2),
        0xD5 => ("CMP", format!("${b1:02X},X").into(), 2),
        0xCD => ("CMP", format!("${abs16:04X}").into(), 3),
        0xDD => ("CMP", format!("${abs16:04X},X").into(), 3),
        0xD9 => ("CMP", format!("${abs16:04X},Y").into(), 3),
        0xC1 => ("CMP", format!("(${b1:02X},X)").into(), 2),
        0xD1 => ("CMP", format!("(${b1:02X}),Y").into(), 2),
        // CPX / CPY
        0xE0 => ("CPX", format!("#${b1:02X}").into(), 2),
        0xE4 => ("CPX", format!("${b1:02X}").into(), 2),
        0xEC => ("CPX", format!("${abs16:04X}").into(), 3),
        0xC0 => ("CPY", format!("#${b1:02X}").into(), 2),
        0xC4 => ("CPY", format!("${b1:02X}").into(), 2),
        0xCC => ("CPY", format!("${abs16:04X}").into(), 3),
        // BIT
        0x24 => ("BIT", format!("${b1:02X}").into(), 2),
        0x2C => ("BIT", format!("${abs16:04X}").into(), 3),
        // INC/DEC
        0xE6 => ("INC", format!("${b1:02X}").into(), 2),
        0xF6 => ("INC", format!("${b1:02X},X").into(), 2),
        0xEE => ("INC", format!("${abs16:04X}").into(), 3),
        0xFE => ("INC", format!("${abs16:04X},X").into(), 3),
        0xC6 => ("DEC", format!("${b1:02X}").into(), 2),
        0xD6 => ("DEC", format!("${b1:02X},X").into(), 2),
        0xCE => ("DEC", format!("${abs16:04X}").into(), 3),
        0xDE => ("DEC", format!("${abs16:04X},X").into(), 3),
        // INX/INY/DEX/DEY
        0xE8 => ("INX", "".into(), 1),
        0xC8 => ("INY", "".into(), 1),
        0xCA => ("DEX", "".into(), 1),
        0x88 => ("DEY", "".into(), 1),
        // ASL
        0x0A => ("ASL", "A".into(), 1),
        0x06 => ("ASL", format!("${b1:02X}").into(), 2),
        0x16 => ("ASL", format!("${b1:02X},X").into(), 2),
        0x0E => ("ASL", format!("${abs16:04X}").into(), 3),
        0x1E => ("ASL", format!("${abs16:04X},X").into(), 3),
        // LSR
        0x4A => ("LSR", "A".into(), 1),
        0x46 => ("LSR", format!("${b1:02X}").into(), 2),
        0x56 => ("LSR", format!("${b1:02X},X").into(), 2),
        0x4E => ("LSR", format!("${abs16:04X}").into(), 3),
        0x5E => ("LSR", format!("${abs16:04X},X").into(), 3),
        // ROL
        0x2A => ("ROL", "A".into(), 1),
        0x26 => ("ROL", format!("${b1:02X}").into(), 2),
        0x36 => ("ROL", format!("${b1:02X},X").into(), 2),
        0x2E => ("ROL", format!("${abs16:04X}").into(), 3),
        0x3E => ("ROL", format!("${abs16:04X},X").into(), 3),
        // ROR
        0x6A => ("ROR", "A".into(), 1),
        0x66 => ("ROR", format!("${b1:02X}").into(), 2),
        0x76 => ("ROR", format!("${b1:02X},X").into(), 2),
        0x6E => ("ROR", format!("${abs16:04X}").into(), 3),
        0x7E => ("ROR", format!("${abs16:04X},X").into(), 3),
        // Branches
        0x90 => ("BCC", format!("${rel_target:04X}").into(), 2),
        0xB0 => ("BCS", format!("${rel_target:04X}").into(), 2),
        0xF0 => ("BEQ", format!("${rel_target:04X}").into(), 2),
        0xD0 => ("BNE", format!("${rel_target:04X}").into(), 2),
        0x30 => ("BMI", format!("${rel_target:04X}").into(), 2),
        0x10 => ("BPL", format!("${rel_target:04X}").into(), 2),
        0x70 => ("BVS", format!("${rel_target:04X}").into(), 2),
        0x50 => ("BVC", format!("${rel_target:04X}").into(), 2),
        // Jumps
        0x4C => ("JMP", format!("${abs16:04X}").into(), 3),
        0x6C => ("JMP", format!("(${abs16:04X})").into(), 3),
        0x20 => ("JSR", format!("${abs16:04X}").into(), 3),
        0x60 => ("RTS", "".into(), 1),
        0x40 => ("RTI", "".into(), 1),
        0x00 => ("BRK", "".into(), 1),
        // Flags / NOP
        0x18 => ("CLC", "".into(), 1),
        0x38 => ("SEC", "".into(), 1),
        0x58 => ("CLI", "".into(), 1),
        0x78 => ("SEI", "".into(), 1),
        0xD8 => ("CLD", "".into(), 1),
        0xF8 => ("SED", "".into(), 1),
        0xB8 => ("CLV", "".into(), 1),
        0xEA | 0x1A | 0x3A | 0x5A | 0x7A | 0xDA | 0xFA => ("NOP", "".into(), 1),
        // Unofficial combined ops (show as *XXX)
        0xA7 => ("*LAX", format!("${b1:02X}").into(), 2),
        0xB7 => ("*LAX", format!("${b1:02X},Y").into(), 2),
        0xAF => ("*LAX", format!("${abs16:04X}").into(), 3),
        0xBF => ("*LAX", format!("${abs16:04X},Y").into(), 3),
        0xA3 => ("*LAX", format!("(${b1:02X},X)").into(), 2),
        0xB3 => ("*LAX", format!("(${b1:02X}),Y").into(), 2),
        0x87 => ("*SAX", format!("${b1:02X}").into(), 2),
        0x97 => ("*SAX", format!("${b1:02X},Y").into(), 2),
        0x8F => ("*SAX", format!("${abs16:04X}").into(), 3),
        0x83 => ("*SAX", format!("(${b1:02X},X)").into(), 2),
        0xC7 | 0xD7 | 0xCF | 0xDF | 0xDB | 0xC3 | 0xD3 => {
            ("*DCP", format!("{op:02X}...").into(), 2)
        }
        0xE7 | 0xF7 | 0xEF | 0xFF | 0xFB | 0xE3 | 0xF3 => {
            ("*ISB", format!("{op:02X}...").into(), 2)
        }
        0x07 | 0x17 | 0x0F | 0x1F | 0x1B | 0x03 | 0x13 => {
            ("*SLO", format!("{op:02X}...").into(), 2)
        }
        0x27 | 0x37 | 0x2F | 0x3F | 0x3B | 0x23 | 0x33 => {
            ("*RLA", format!("{op:02X}...").into(), 2)
        }
        0x47 | 0x57 | 0x4F | 0x5F | 0x5B | 0x43 | 0x53 => {
            ("*SRE", format!("{op:02X}...").into(), 2)
        }
        0x67 | 0x77 | 0x6F | 0x7F | 0x7B | 0x63 | 0x73 => {
            ("*RRA", format!("{op:02X}...").into(), 2)
        }
        0x4B => ("*ALR", format!("#${b1:02X}").into(), 2),
        0x0B | 0x2B => ("*ANC", format!("#${b1:02X}").into(), 2),
        0x6B => ("*ARR", format!("#${b1:02X}").into(), 2),
        0xCB => ("*AXS", format!("#${b1:02X}").into(), 2),
        _ => ("???", format!("{op:02X}").into(), 1),
    };

    let bytes: String = match len {
        1 => format!("{op:02X}      "),
        2 => format!("{op:02X} {b1:02X}   "),
        _ => format!("{op:02X} {b1:02X} {b2:02X}"),
    };

    let line = format!("${pc:04X}: {bytes}  {mn:<5} {operand}");
    (line, len)
}

/// MOS 6502 CPU state
pub struct Cpu {
    pub a: u8,   // Accumulator
    pub x: u8,   // X index
    pub y: u8,   // Y index
    pub sp: u8,  // Stack pointer (offset from 0x0100)
    pub pc: u16, // Program counter
    pub p: u8,   // Processor status flags
    pub cycles: u64,
    micro_state: MicroState,
}

/// Processor status flag bits
pub mod flags {
    pub const C: u8 = 1 << 0; // Carry
    pub const Z: u8 = 1 << 1; // Zero
    pub const I: u8 = 1 << 2; // IRQ disable
    pub const D: u8 = 1 << 3; // Decimal mode
    pub const B: u8 = 1 << 4; // Break
    pub const U: u8 = 1 << 5; // Unused (always 1)
    pub const V: u8 = 1 << 6; // Overflow
    pub const N: u8 = 1 << 7; // Negative
}

#[derive(Clone, Copy)]
enum MicroState {
    FetchOpcode,
    TwoCycle(TwoCycleOp),
    ImmediateRead(ReadOp),
    ZeroPageAddr(ReadOp),
    ZeroPageRead(ReadOp, u8),
    ZeroPageStoreA,
    ZeroPageStoreReg(RegTarget),
    ZeroPageIndexedBase(ReadOp, IndexReg),
    ZeroPageIndexedRead(ReadOp, u8),
    ZeroPageIndexedStoreABase(IndexReg),
    ZeroPageIndexedStoreA(u8),
    ZeroPageIndexedStoreRegBase(RegTarget, IndexReg),
    ZeroPageIndexedStoreReg(RegTarget, u8),
    AbsoluteLo(AbsoluteOp),
    AbsoluteHi(AbsoluteOp, u8),
    AbsoluteRead(ReadOp, u16),
    AbsoluteStoreRegLo(RegTarget),
    AbsoluteStoreRegHi(RegTarget, u8),
    AbsoluteStoreReg(RegTarget, u16),
    ZeroPageStoreAx,
    ZeroPageIndexedStoreAxBase(IndexReg),
    ZeroPageIndexedStoreAx(u8),
    AbsoluteStoreAxLo,
    AbsoluteStoreAxHi(u8),
    AbsoluteStoreAx(u16),
    IndirectXStoreAxFetch,
    IndirectXStoreAxDummy(u8),
    IndirectXStoreAxLo(u8),
    IndirectXStoreAxHi(u8, u8),
    IndirectXStoreAx(u16),
    AbsoluteIndexedLo(ReadOp, IndexReg),
    AbsoluteIndexedHi(ReadOp, IndexReg, u8),
    AbsoluteIndexedRead(ReadOp, u16, u16, bool),
    AbsoluteWriteA(u16),
    AbsoluteIndexedStoreALo(IndexReg),
    AbsoluteIndexedStoreAHi(IndexReg, u8),
    AbsoluteIndexedStoreA(u16),
    IndirectXFetch(ReadOp),
    IndirectXDummy(ReadOp, u8),
    IndirectXLo(ReadOp, u8),
    IndirectXHi(ReadOp, u8, u8),
    IndirectXRead(ReadOp, u16),
    IndirectXStoreAFetch,
    IndirectXStoreADummy(u8),
    IndirectXStoreALo(u8),
    IndirectXStoreAHi(u8, u8),
    IndirectXStoreA(u16),
    IndirectXRmwFetch(RmwOp),
    IndirectXRmwDummy(RmwOp, u8),
    IndirectXRmwLo(RmwOp, u8),
    IndirectXRmwHi(RmwOp, u8, u8),
    IndirectXRmwRead(RmwOp, u16),
    IndirectYFetch(ReadOp),
    IndirectYLo(ReadOp, u8),
    IndirectYHi(ReadOp, u8, u8),
    IndirectYRead(ReadOp, u16, u16, bool),
    IndirectYStoreAFetch,
    IndirectYStoreALo(u8),
    IndirectYStoreAHi(u8, u8),
    IndirectYStoreADummy(u16, u16),
    IndirectYStoreA(u16),
    IndirectYRmwFetch(RmwOp),
    IndirectYRmwLo(RmwOp, u8),
    IndirectYRmwHi(RmwOp, u8, u8),
    IndirectYRmwDummy(RmwOp, u16),
    IndirectYRmwRead(RmwOp, u16),
    AccumulatorRmw(RmwOp),
    ZeroPageRmwAddr(RmwOp),
    ZeroPageRmwRead(RmwOp, u8),
    ZeroPageRmwWriteOld(RmwOp, u8, u8),
    ZeroPageRmwWriteNew(u8, u8),
    ZeroPageIndexedRmwBase(RmwOp, IndexReg),
    ZeroPageIndexedRmwRead(RmwOp, u8),
    AbsoluteRmwLo(RmwOp),
    AbsoluteRmwHi(RmwOp, u8),
    AbsoluteRmwRead(RmwOp, u16),
    AbsoluteIndexedRmwLo(RmwOp, IndexReg),
    AbsoluteIndexedRmwHi(RmwOp, IndexReg, u8),
    AbsoluteIndexedRmwWriteOld(RmwOp, u16, u8),
    AbsoluteIndexedRmwWriteNew(u16, u8),
    AbsoluteIndexedRmwRead(RmwOp, u16),
    BranchOffset(BranchCond),
    BranchFinal(u16, bool),
    JsrLow,
    JsrDummyStackRead(u8),
    JsrPushHi(u8),
    JsrPushLo(u8),
    JsrHigh(u8),
    JmpIndirectLo,
    JmpIndirectHi(u8),
    JmpIndirectReadLo(u16),
    JmpIndirectReadHi(u16, u8),
    PhaIdle,
    PhaWrite(u8),
    PlaIdle(PullTarget),
    PlaPullDummy(PullTarget),
    PlaPullRead(PullTarget),
    RtsIdle,
    RtsPullLoDummy,
    RtsPullLoRead,
    RtsPullHiRead(u8),
    RtsFinal(u16),
    RtiIdle,
    RtiPullPDummy,
    RtiPullPRead,
    RtiPullLoRead,
    RtiPullHiRead(u8),
    IrqRead(u16, u8),
    IrqPushHi(u16, u8),
    IrqPushLo(u16, u8),
    IrqPushP(u16, u8),
    IrqVectorLo(u16),
    IrqVectorHi(u16, u8),
    BrkPad,
    BrkPushHi,
    BrkPushLo,
    BrkPushP,
    BrkVectorLo,
    BrkVectorHi(u8),
}

#[derive(Clone, Copy)]
enum TwoCycleOp {
    Nop,
    Jam(u8),
    Unknown(u8),
    Tax,
    Tay,
    Txa,
    Tya,
    Tsx,
    Txs,
    Inx,
    Iny,
    Dex,
    Dey,
    Clc,
    Sec,
    Cli,
    Sei,
    Cld,
    Sed,
    Clv,
}

#[derive(Clone, Copy)]
enum RegTarget {
    A,
    X,
    Y,
}

#[derive(Clone, Copy)]
enum AbsoluteOp {
    Read(ReadOp),
    StoreA,
    Jump,
}

#[derive(Clone, Copy)]
enum BranchCond {
    Bcc,
    Bcs,
    Beq,
    Bne,
    Bmi,
    Bpl,
    Bvs,
    Bvc,
}

#[derive(Clone, Copy)]
enum IndexReg {
    X,
    Y,
}

#[derive(Clone, Copy)]
enum ReadOp {
    Load(RegTarget),
    Nop,
    Lax,
    Adc,
    Sbc,
    Alr,
    Anc,
    Arr,
    Axs,
    And,
    Ora,
    Eor,
    CmpA,
    CmpX,
    CmpY,
    Bit,
}

#[derive(Clone, Copy)]
enum PullTarget {
    A,
    P,
}

#[derive(Clone, Copy)]
enum RmwOp {
    Inc,
    Dec,
    Asl,
    Lsr,
    Rol,
    Ror,
    Dcp,
    Isb,
    Slo,
    Rla,
    Sre,
    Rra,
}

impl Cpu {
    pub fn new() -> Self {
        Self {
            a: 0,
            x: 0,
            y: 0,
            sp: 0xFD,
            pc: 0,
            p: flags::U | flags::I,
            cycles: 0,
            micro_state: MicroState::FetchOpcode,
        }
    }

    #[allow(dead_code)]
    pub fn reset(&mut self, bus: &mut impl crate::bus::Bus) -> u8 {
        let lo = bus.read(0xFFFC) as u16;
        let hi = bus.read(0xFFFD) as u16;
        self.pc = (hi << 8) | lo;
        self.sp = 0xFD;
        self.p = flags::U | flags::I;
        self.micro_state = MicroState::FetchOpcode;
        8
    }

    pub fn begin_interrupt_microcode(&mut self, vector_base: u16, pushed_p: u8) {
        self.micro_state = MicroState::IrqRead(vector_base, pushed_p);
    }

    fn fetch_byte(&mut self, bus: &mut impl crate::bus::Bus) -> u8 {
        let value = bus.read(self.pc);
        self.pc = self.pc.wrapping_add(1);
        value
    }

    pub fn reset_micro_state(&mut self) {
        self.micro_state = MicroState::FetchOpcode;
    }

    pub fn at_instruction_boundary(&self) -> bool {
        matches!(self.micro_state, MicroState::FetchOpcode)
    }

    /// Execute one supported instruction as a sequence of individual bus-visible cycles.
    /// Returns true when the instruction completes on this cycle.
    pub fn step_cycle(&mut self, bus: &mut impl crate::bus::Bus) -> bool {
        match self.micro_state {
            MicroState::FetchOpcode => {
                let opcode = self.fetch_byte(bus);
                self.micro_state = match opcode {
                    0xEA => MicroState::TwoCycle(TwoCycleOp::Nop),
                    0x1A | 0x3A | 0x5A | 0x7A | 0xDA | 0xFA => {
                        MicroState::TwoCycle(TwoCycleOp::Nop)
                    }
                    0x02 | 0x12 | 0x22 | 0x32 | 0x42 | 0x52 | 0x62 | 0x72 | 0x92 | 0xB2 | 0xD2
                    | 0xF2 => MicroState::TwoCycle(TwoCycleOp::Jam(opcode)),
                    0xAA => MicroState::TwoCycle(TwoCycleOp::Tax),
                    0xA8 => MicroState::TwoCycle(TwoCycleOp::Tay),
                    0x8A => MicroState::TwoCycle(TwoCycleOp::Txa),
                    0x98 => MicroState::TwoCycle(TwoCycleOp::Tya),
                    0xBA => MicroState::TwoCycle(TwoCycleOp::Tsx),
                    0x9A => MicroState::TwoCycle(TwoCycleOp::Txs),
                    0xE8 => MicroState::TwoCycle(TwoCycleOp::Inx),
                    0xC8 => MicroState::TwoCycle(TwoCycleOp::Iny),
                    0xCA => MicroState::TwoCycle(TwoCycleOp::Dex),
                    0x88 => MicroState::TwoCycle(TwoCycleOp::Dey),
                    0x18 => MicroState::TwoCycle(TwoCycleOp::Clc),
                    0x38 => MicroState::TwoCycle(TwoCycleOp::Sec),
                    0x58 => MicroState::TwoCycle(TwoCycleOp::Cli),
                    0x78 => MicroState::TwoCycle(TwoCycleOp::Sei),
                    0xD8 => MicroState::TwoCycle(TwoCycleOp::Cld),
                    0xF8 => MicroState::TwoCycle(TwoCycleOp::Sed),
                    0xB8 => MicroState::TwoCycle(TwoCycleOp::Clv),
                    0xA9 => MicroState::ImmediateRead(ReadOp::Load(RegTarget::A)),
                    0x80 | 0x82 | 0x89 | 0xC2 | 0xE2 => MicroState::ImmediateRead(ReadOp::Nop),
                    0x4B => MicroState::ImmediateRead(ReadOp::Alr),
                    0x0B | 0x2B => MicroState::ImmediateRead(ReadOp::Anc),
                    0x6B => MicroState::ImmediateRead(ReadOp::Arr),
                    0xCB => MicroState::ImmediateRead(ReadOp::Axs),
                    0xEB => MicroState::ImmediateRead(ReadOp::Sbc),
                    0xA5 => MicroState::ZeroPageAddr(ReadOp::Load(RegTarget::A)),
                    0x04 | 0x44 | 0x64 => MicroState::ZeroPageAddr(ReadOp::Nop),
                    0xA7 => MicroState::ZeroPageAddr(ReadOp::Lax),
                    0x87 => MicroState::ZeroPageStoreAx,
                    0xC7 => MicroState::ZeroPageRmwAddr(RmwOp::Dcp),
                    0xE7 => MicroState::ZeroPageRmwAddr(RmwOp::Isb),
                    0x07 => MicroState::ZeroPageRmwAddr(RmwOp::Slo),
                    0x27 => MicroState::ZeroPageRmwAddr(RmwOp::Rla),
                    0x47 => MicroState::ZeroPageRmwAddr(RmwOp::Sre),
                    0x67 => MicroState::ZeroPageRmwAddr(RmwOp::Rra),
                    0xB5 => {
                        MicroState::ZeroPageIndexedBase(ReadOp::Load(RegTarget::A), IndexReg::X)
                    }
                    0x85 => MicroState::ZeroPageStoreA,
                    0x95 => MicroState::ZeroPageIndexedStoreABase(IndexReg::X),
                    0x86 => MicroState::ZeroPageStoreReg(RegTarget::X),
                    0x96 => MicroState::ZeroPageIndexedStoreRegBase(RegTarget::X, IndexReg::Y),
                    0xA2 => MicroState::ImmediateRead(ReadOp::Load(RegTarget::X)),
                    0xA6 => MicroState::ZeroPageAddr(ReadOp::Load(RegTarget::X)),
                    0xB6 => {
                        MicroState::ZeroPageIndexedBase(ReadOp::Load(RegTarget::X), IndexReg::Y)
                    }
                    0xA0 => MicroState::ImmediateRead(ReadOp::Load(RegTarget::Y)),
                    0xA4 => MicroState::ZeroPageAddr(ReadOp::Load(RegTarget::Y)),
                    0xB4 => {
                        MicroState::ZeroPageIndexedBase(ReadOp::Load(RegTarget::Y), IndexReg::X)
                    }
                    0x14 | 0x34 | 0x54 | 0x74 | 0xD4 | 0xF4 => {
                        MicroState::ZeroPageIndexedBase(ReadOp::Nop, IndexReg::X)
                    }
                    0xB7 => MicroState::ZeroPageIndexedBase(ReadOp::Lax, IndexReg::Y),
                    0x97 => MicroState::ZeroPageIndexedStoreAxBase(IndexReg::Y),
                    0xD7 => MicroState::ZeroPageIndexedRmwBase(RmwOp::Dcp, IndexReg::X),
                    0xF7 => MicroState::ZeroPageIndexedRmwBase(RmwOp::Isb, IndexReg::X),
                    0x17 => MicroState::ZeroPageIndexedRmwBase(RmwOp::Slo, IndexReg::X),
                    0x37 => MicroState::ZeroPageIndexedRmwBase(RmwOp::Rla, IndexReg::X),
                    0x57 => MicroState::ZeroPageIndexedRmwBase(RmwOp::Sre, IndexReg::X),
                    0x77 => MicroState::ZeroPageIndexedRmwBase(RmwOp::Rra, IndexReg::X),
                    0x84 => MicroState::ZeroPageStoreReg(RegTarget::Y),
                    0x94 => MicroState::ZeroPageIndexedStoreRegBase(RegTarget::Y, IndexReg::X),
                    0x69 => MicroState::ImmediateRead(ReadOp::Adc),
                    0x65 => MicroState::ZeroPageAddr(ReadOp::Adc),
                    0x75 => MicroState::ZeroPageIndexedBase(ReadOp::Adc, IndexReg::X),
                    0xE9 => MicroState::ImmediateRead(ReadOp::Sbc),
                    0xE5 => MicroState::ZeroPageAddr(ReadOp::Sbc),
                    0xF5 => MicroState::ZeroPageIndexedBase(ReadOp::Sbc, IndexReg::X),
                    0x29 => MicroState::ImmediateRead(ReadOp::And),
                    0x25 => MicroState::ZeroPageAddr(ReadOp::And),
                    0x35 => MicroState::ZeroPageIndexedBase(ReadOp::And, IndexReg::X),
                    0x09 => MicroState::ImmediateRead(ReadOp::Ora),
                    0x05 => MicroState::ZeroPageAddr(ReadOp::Ora),
                    0x15 => MicroState::ZeroPageIndexedBase(ReadOp::Ora, IndexReg::X),
                    0x49 => MicroState::ImmediateRead(ReadOp::Eor),
                    0x45 => MicroState::ZeroPageAddr(ReadOp::Eor),
                    0x55 => MicroState::ZeroPageIndexedBase(ReadOp::Eor, IndexReg::X),
                    0xC9 => MicroState::ImmediateRead(ReadOp::CmpA),
                    0xC5 => MicroState::ZeroPageAddr(ReadOp::CmpA),
                    0xD5 => MicroState::ZeroPageIndexedBase(ReadOp::CmpA, IndexReg::X),
                    0xE0 => MicroState::ImmediateRead(ReadOp::CmpX),
                    0xE4 => MicroState::ZeroPageAddr(ReadOp::CmpX),
                    0xC0 => MicroState::ImmediateRead(ReadOp::CmpY),
                    0xC4 => MicroState::ZeroPageAddr(ReadOp::CmpY),
                    0x24 => MicroState::ZeroPageAddr(ReadOp::Bit),
                    0xAD => MicroState::AbsoluteLo(AbsoluteOp::Read(ReadOp::Load(RegTarget::A))),
                    0x0C => MicroState::AbsoluteLo(AbsoluteOp::Read(ReadOp::Nop)),
                    0xAF => MicroState::AbsoluteLo(AbsoluteOp::Read(ReadOp::Lax)),
                    0xBD => MicroState::AbsoluteIndexedLo(ReadOp::Load(RegTarget::A), IndexReg::X),
                    0xB9 => MicroState::AbsoluteIndexedLo(ReadOp::Load(RegTarget::A), IndexReg::Y),
                    0xA1 => MicroState::IndirectXFetch(ReadOp::Load(RegTarget::A)),
                    0xB1 => MicroState::IndirectYFetch(ReadOp::Load(RegTarget::A)),
                    0xA3 => MicroState::IndirectXFetch(ReadOp::Lax),
                    0xB3 => MicroState::IndirectYFetch(ReadOp::Lax),
                    0xAE => MicroState::AbsoluteLo(AbsoluteOp::Read(ReadOp::Load(RegTarget::X))),
                    0xBE => MicroState::AbsoluteIndexedLo(ReadOp::Load(RegTarget::X), IndexReg::Y),
                    0xAC => MicroState::AbsoluteLo(AbsoluteOp::Read(ReadOp::Load(RegTarget::Y))),
                    0xBC => MicroState::AbsoluteIndexedLo(ReadOp::Load(RegTarget::Y), IndexReg::X),
                    0x6D => MicroState::AbsoluteLo(AbsoluteOp::Read(ReadOp::Adc)),
                    0x7D => MicroState::AbsoluteIndexedLo(ReadOp::Adc, IndexReg::X),
                    0x79 => MicroState::AbsoluteIndexedLo(ReadOp::Adc, IndexReg::Y),
                    0x61 => MicroState::IndirectXFetch(ReadOp::Adc),
                    0x71 => MicroState::IndirectYFetch(ReadOp::Adc),
                    0xED => MicroState::AbsoluteLo(AbsoluteOp::Read(ReadOp::Sbc)),
                    0xFD => MicroState::AbsoluteIndexedLo(ReadOp::Sbc, IndexReg::X),
                    0xF9 => MicroState::AbsoluteIndexedLo(ReadOp::Sbc, IndexReg::Y),
                    0xE1 => MicroState::IndirectXFetch(ReadOp::Sbc),
                    0xF1 => MicroState::IndirectYFetch(ReadOp::Sbc),
                    0x2D => MicroState::AbsoluteLo(AbsoluteOp::Read(ReadOp::And)),
                    0x3D => MicroState::AbsoluteIndexedLo(ReadOp::And, IndexReg::X),
                    0x39 => MicroState::AbsoluteIndexedLo(ReadOp::And, IndexReg::Y),
                    0x21 => MicroState::IndirectXFetch(ReadOp::And),
                    0x31 => MicroState::IndirectYFetch(ReadOp::And),
                    0x0D => MicroState::AbsoluteLo(AbsoluteOp::Read(ReadOp::Ora)),
                    0x1D => MicroState::AbsoluteIndexedLo(ReadOp::Ora, IndexReg::X),
                    0x19 => MicroState::AbsoluteIndexedLo(ReadOp::Ora, IndexReg::Y),
                    0x01 => MicroState::IndirectXFetch(ReadOp::Ora),
                    0x11 => MicroState::IndirectYFetch(ReadOp::Ora),
                    0x4D => MicroState::AbsoluteLo(AbsoluteOp::Read(ReadOp::Eor)),
                    0x5D => MicroState::AbsoluteIndexedLo(ReadOp::Eor, IndexReg::X),
                    0x59 => MicroState::AbsoluteIndexedLo(ReadOp::Eor, IndexReg::Y),
                    0x41 => MicroState::IndirectXFetch(ReadOp::Eor),
                    0x51 => MicroState::IndirectYFetch(ReadOp::Eor),
                    0xCD => MicroState::AbsoluteLo(AbsoluteOp::Read(ReadOp::CmpA)),
                    0xDD => MicroState::AbsoluteIndexedLo(ReadOp::CmpA, IndexReg::X),
                    0xD9 => MicroState::AbsoluteIndexedLo(ReadOp::CmpA, IndexReg::Y),
                    0xC1 => MicroState::IndirectXFetch(ReadOp::CmpA),
                    0xD1 => MicroState::IndirectYFetch(ReadOp::CmpA),
                    0xEC => MicroState::AbsoluteLo(AbsoluteOp::Read(ReadOp::CmpX)),
                    0xCC => MicroState::AbsoluteLo(AbsoluteOp::Read(ReadOp::CmpY)),
                    0x2C => MicroState::AbsoluteLo(AbsoluteOp::Read(ReadOp::Bit)),
                    0x8D => MicroState::AbsoluteLo(AbsoluteOp::StoreA),
                    0x8F => MicroState::AbsoluteStoreAxLo,
                    0x8E => MicroState::AbsoluteStoreRegLo(RegTarget::X),
                    0x8C => MicroState::AbsoluteStoreRegLo(RegTarget::Y),
                    0x9D => MicroState::AbsoluteIndexedStoreALo(IndexReg::X),
                    0x99 => MicroState::AbsoluteIndexedStoreALo(IndexReg::Y),
                    0x81 => MicroState::IndirectXStoreAFetch,
                    0x91 => MicroState::IndirectYStoreAFetch,
                    0x83 => MicroState::IndirectXStoreAxFetch,
                    0xC3 => MicroState::IndirectXRmwFetch(RmwOp::Dcp),
                    0xD3 => MicroState::IndirectYRmwFetch(RmwOp::Dcp),
                    0xE3 => MicroState::IndirectXRmwFetch(RmwOp::Isb),
                    0xF3 => MicroState::IndirectYRmwFetch(RmwOp::Isb),
                    0x03 => MicroState::IndirectXRmwFetch(RmwOp::Slo),
                    0x13 => MicroState::IndirectYRmwFetch(RmwOp::Slo),
                    0x23 => MicroState::IndirectXRmwFetch(RmwOp::Rla),
                    0x33 => MicroState::IndirectYRmwFetch(RmwOp::Rla),
                    0x43 => MicroState::IndirectXRmwFetch(RmwOp::Sre),
                    0x53 => MicroState::IndirectYRmwFetch(RmwOp::Sre),
                    0x63 => MicroState::IndirectXRmwFetch(RmwOp::Rra),
                    0x73 => MicroState::IndirectYRmwFetch(RmwOp::Rra),
                    0x4C => MicroState::AbsoluteLo(AbsoluteOp::Jump),
                    0x6C => MicroState::JmpIndirectLo,
                    0x60 => MicroState::RtsIdle,
                    0x40 => MicroState::RtiIdle,
                    0x48 => MicroState::PhaIdle,
                    0x08 => MicroState::PhaWrite(self.p | flags::B | flags::U),
                    0x68 => MicroState::PlaIdle(PullTarget::A),
                    0x28 => MicroState::PlaIdle(PullTarget::P),
                    0x00 => MicroState::BrkPad,
                    0xE6 => MicroState::ZeroPageRmwAddr(RmwOp::Inc),
                    0xF6 => MicroState::ZeroPageIndexedRmwBase(RmwOp::Inc, IndexReg::X),
                    0xEE => MicroState::AbsoluteRmwLo(RmwOp::Inc),
                    0xFE => MicroState::AbsoluteIndexedRmwLo(RmwOp::Inc, IndexReg::X),
                    0xC6 => MicroState::ZeroPageRmwAddr(RmwOp::Dec),
                    0xD6 => MicroState::ZeroPageIndexedRmwBase(RmwOp::Dec, IndexReg::X),
                    0xCE => MicroState::AbsoluteRmwLo(RmwOp::Dec),
                    0xDE => MicroState::AbsoluteIndexedRmwLo(RmwOp::Dec, IndexReg::X),
                    0x0A => MicroState::AccumulatorRmw(RmwOp::Asl),
                    0x06 => MicroState::ZeroPageRmwAddr(RmwOp::Asl),
                    0x16 => MicroState::ZeroPageIndexedRmwBase(RmwOp::Asl, IndexReg::X),
                    0x0E => MicroState::AbsoluteRmwLo(RmwOp::Asl),
                    0x1E => MicroState::AbsoluteIndexedRmwLo(RmwOp::Asl, IndexReg::X),
                    0x4A => MicroState::AccumulatorRmw(RmwOp::Lsr),
                    0x46 => MicroState::ZeroPageRmwAddr(RmwOp::Lsr),
                    0x56 => MicroState::ZeroPageIndexedRmwBase(RmwOp::Lsr, IndexReg::X),
                    0x4E => MicroState::AbsoluteRmwLo(RmwOp::Lsr),
                    0x5E => MicroState::AbsoluteIndexedRmwLo(RmwOp::Lsr, IndexReg::X),
                    0x2A => MicroState::AccumulatorRmw(RmwOp::Rol),
                    0x26 => MicroState::ZeroPageRmwAddr(RmwOp::Rol),
                    0x36 => MicroState::ZeroPageIndexedRmwBase(RmwOp::Rol, IndexReg::X),
                    0x2E => MicroState::AbsoluteRmwLo(RmwOp::Rol),
                    0x3E => MicroState::AbsoluteIndexedRmwLo(RmwOp::Rol, IndexReg::X),
                    0x6A => MicroState::AccumulatorRmw(RmwOp::Ror),
                    0x66 => MicroState::ZeroPageRmwAddr(RmwOp::Ror),
                    0x76 => MicroState::ZeroPageIndexedRmwBase(RmwOp::Ror, IndexReg::X),
                    0x6E => MicroState::AbsoluteRmwLo(RmwOp::Ror),
                    0x7E => MicroState::AbsoluteIndexedRmwLo(RmwOp::Ror, IndexReg::X),
                    0xCF => MicroState::AbsoluteRmwLo(RmwOp::Dcp),
                    0xDF => MicroState::AbsoluteIndexedRmwLo(RmwOp::Dcp, IndexReg::X),
                    0xDB => MicroState::AbsoluteIndexedRmwLo(RmwOp::Dcp, IndexReg::Y),
                    0xEF => MicroState::AbsoluteRmwLo(RmwOp::Isb),
                    0xFF => MicroState::AbsoluteIndexedRmwLo(RmwOp::Isb, IndexReg::X),
                    0xFB => MicroState::AbsoluteIndexedRmwLo(RmwOp::Isb, IndexReg::Y),
                    0x0F => MicroState::AbsoluteRmwLo(RmwOp::Slo),
                    0x1F => MicroState::AbsoluteIndexedRmwLo(RmwOp::Slo, IndexReg::X),
                    0x1B => MicroState::AbsoluteIndexedRmwLo(RmwOp::Slo, IndexReg::Y),
                    0x2F => MicroState::AbsoluteRmwLo(RmwOp::Rla),
                    0x3F => MicroState::AbsoluteIndexedRmwLo(RmwOp::Rla, IndexReg::X),
                    0x3B => MicroState::AbsoluteIndexedRmwLo(RmwOp::Rla, IndexReg::Y),
                    0x4F => MicroState::AbsoluteRmwLo(RmwOp::Sre),
                    0x5F => MicroState::AbsoluteIndexedRmwLo(RmwOp::Sre, IndexReg::X),
                    0x5B => MicroState::AbsoluteIndexedRmwLo(RmwOp::Sre, IndexReg::Y),
                    0x6F => MicroState::AbsoluteRmwLo(RmwOp::Rra),
                    0x7F => MicroState::AbsoluteIndexedRmwLo(RmwOp::Rra, IndexReg::X),
                    0x7B => MicroState::AbsoluteIndexedRmwLo(RmwOp::Rra, IndexReg::Y),
                    0x1C | 0x3C | 0x5C | 0x7C | 0xDC | 0xFC => {
                        MicroState::AbsoluteIndexedLo(ReadOp::Nop, IndexReg::X)
                    }
                    0x90 => MicroState::BranchOffset(BranchCond::Bcc),
                    0xB0 => MicroState::BranchOffset(BranchCond::Bcs),
                    0xF0 => MicroState::BranchOffset(BranchCond::Beq),
                    0xD0 => MicroState::BranchOffset(BranchCond::Bne),
                    0x30 => MicroState::BranchOffset(BranchCond::Bmi),
                    0x10 => MicroState::BranchOffset(BranchCond::Bpl),
                    0x70 => MicroState::BranchOffset(BranchCond::Bvs),
                    0x50 => MicroState::BranchOffset(BranchCond::Bvc),
                    0x20 => MicroState::JsrLow,
                    _ => MicroState::TwoCycle(TwoCycleOp::Unknown(opcode)),
                };
                false
            }
            MicroState::TwoCycle(op) => {
                bus.read(self.pc);
                self.apply_two_cycle_op(op);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::ImmediateRead(op) => {
                let value = self.fetch_byte(bus);
                self.apply_read_op(op, value);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::ZeroPageAddr(op) => {
                let addr = self.fetch_byte(bus);
                self.micro_state = MicroState::ZeroPageRead(op, addr);
                false
            }
            MicroState::ZeroPageRead(op, addr) => {
                let value = bus.read(addr as u16);
                self.apply_read_op(op, value);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::ZeroPageStoreA => {
                let addr = self.fetch_byte(bus);
                bus.write(addr as u16, self.a);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::ZeroPageStoreReg(target) => {
                let addr = self.fetch_byte(bus);
                bus.write(addr as u16, self.reg_value(target));
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::ZeroPageStoreAx => {
                let addr = self.fetch_byte(bus);
                bus.write(addr as u16, self.ax_value());
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::ZeroPageIndexedBase(op, index_reg) => {
                let base = self.fetch_byte(bus);
                bus.read(base as u16);
                let index = self.index_value(index_reg);
                self.micro_state = MicroState::ZeroPageIndexedRead(op, base.wrapping_add(index));
                false
            }
            MicroState::ZeroPageIndexedRead(op, addr) => {
                let value = bus.read(addr as u16);
                self.apply_read_op(op, value);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::ZeroPageIndexedStoreABase(index_reg) => {
                let base = self.fetch_byte(bus);
                bus.read(base as u16);
                let index = self.index_value(index_reg);
                self.micro_state = MicroState::ZeroPageIndexedStoreA(base.wrapping_add(index));
                false
            }
            MicroState::ZeroPageIndexedStoreA(addr) => {
                bus.write(addr as u16, self.a);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::ZeroPageIndexedStoreRegBase(target, index_reg) => {
                let base = self.fetch_byte(bus);
                bus.read(base as u16);
                let index = self.index_value(index_reg);
                self.micro_state =
                    MicroState::ZeroPageIndexedStoreReg(target, base.wrapping_add(index));
                false
            }
            MicroState::ZeroPageIndexedStoreReg(target, addr) => {
                bus.write(addr as u16, self.reg_value(target));
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::ZeroPageIndexedStoreAxBase(index_reg) => {
                let base = self.fetch_byte(bus);
                bus.read(base as u16);
                let index = self.index_value(index_reg);
                self.micro_state = MicroState::ZeroPageIndexedStoreAx(base.wrapping_add(index));
                false
            }
            MicroState::ZeroPageIndexedStoreAx(addr) => {
                bus.write(addr as u16, self.ax_value());
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::AbsoluteLo(op) => {
                let lo = self.fetch_byte(bus);
                self.micro_state = MicroState::AbsoluteHi(op, lo);
                false
            }
            MicroState::AbsoluteHi(op, lo) => {
                let hi = self.fetch_byte(bus);
                let addr = u16::from_le_bytes([lo, hi]);
                match op {
                    AbsoluteOp::Read(read_op) => {
                        self.micro_state = MicroState::AbsoluteRead(read_op, addr);
                        false
                    }
                    AbsoluteOp::StoreA => {
                        self.micro_state = MicroState::AbsoluteWriteA(addr);
                        false
                    }
                    AbsoluteOp::Jump => {
                        self.pc = addr;
                        self.micro_state = MicroState::FetchOpcode;
                        true
                    }
                }
            }
            MicroState::AbsoluteRead(op, addr) => {
                let value = bus.read(addr);
                self.apply_read_op(op, value);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::AbsoluteStoreRegLo(target) => {
                let lo = self.fetch_byte(bus);
                self.micro_state = MicroState::AbsoluteStoreRegHi(target, lo);
                false
            }
            MicroState::AbsoluteStoreRegHi(target, lo) => {
                let hi = self.fetch_byte(bus);
                let addr = u16::from_le_bytes([lo, hi]);
                self.micro_state = MicroState::AbsoluteStoreReg(target, addr);
                false
            }
            MicroState::AbsoluteStoreReg(target, addr) => {
                bus.write(addr, self.reg_value(target));
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::AbsoluteStoreAxLo => {
                let lo = self.fetch_byte(bus);
                self.micro_state = MicroState::AbsoluteStoreAxHi(lo);
                false
            }
            MicroState::AbsoluteStoreAxHi(lo) => {
                let hi = self.fetch_byte(bus);
                let addr = u16::from_le_bytes([lo, hi]);
                self.micro_state = MicroState::AbsoluteStoreAx(addr);
                false
            }
            MicroState::AbsoluteStoreAx(addr) => {
                bus.write(addr, self.ax_value());
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::AbsoluteIndexedLo(op, index_reg) => {
                let lo = self.fetch_byte(bus);
                self.micro_state = MicroState::AbsoluteIndexedHi(op, index_reg, lo);
                false
            }
            MicroState::AbsoluteIndexedHi(op, index_reg, lo) => {
                let hi = self.fetch_byte(bus);
                let base = u16::from_le_bytes([lo, hi]);
                let index = self.index_value(index_reg) as u16;
                let addr = base.wrapping_add(index);
                let page_cross = (base & 0xFF00) != (addr & 0xFF00);
                self.micro_state = MicroState::AbsoluteIndexedRead(op, base, addr, page_cross);
                false
            }
            MicroState::AbsoluteIndexedRead(op, base, addr, page_cross) => {
                if page_cross {
                    let dummy = (base & 0xFF00) | (addr & 0x00FF);
                    bus.read(dummy);
                    self.micro_state = MicroState::AbsoluteIndexedRead(op, base, addr, false);
                    false
                } else {
                    let value = bus.read(addr);
                    self.apply_read_op(op, value);
                    self.micro_state = MicroState::FetchOpcode;
                    true
                }
            }
            MicroState::AbsoluteWriteA(addr) => {
                bus.write(addr, self.a);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::AbsoluteIndexedStoreALo(index_reg) => {
                let lo = self.fetch_byte(bus);
                self.micro_state = MicroState::AbsoluteIndexedStoreAHi(index_reg, lo);
                false
            }
            MicroState::AbsoluteIndexedStoreAHi(index_reg, lo) => {
                let hi = self.fetch_byte(bus);
                let base = u16::from_le_bytes([lo, hi]);
                let addr = base.wrapping_add(self.index_value(index_reg) as u16);
                let dummy = (base & 0xFF00) | (addr & 0x00FF);
                bus.read(dummy);
                self.micro_state = MicroState::AbsoluteIndexedStoreA(addr);
                false
            }
            MicroState::AbsoluteIndexedStoreA(addr) => {
                bus.write(addr, self.a);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::IndirectXFetch(op) => {
                let base = self.fetch_byte(bus);
                self.micro_state = MicroState::IndirectXDummy(op, base);
                false
            }
            MicroState::IndirectXDummy(op, base) => {
                bus.read(base as u16);
                let ptr = base.wrapping_add(self.x);
                self.micro_state = MicroState::IndirectXLo(op, ptr);
                false
            }
            MicroState::IndirectXLo(op, ptr) => {
                let lo = bus.read(ptr as u16);
                self.micro_state = MicroState::IndirectXHi(op, ptr, lo);
                false
            }
            MicroState::IndirectXHi(op, ptr, lo) => {
                let hi = bus.read(ptr.wrapping_add(1) as u16);
                let addr = u16::from_le_bytes([lo, hi]);
                self.micro_state = MicroState::IndirectXRead(op, addr);
                false
            }
            MicroState::IndirectXRead(op, addr) => {
                let value = bus.read(addr);
                self.apply_read_op(op, value);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::IndirectXStoreAFetch => {
                let base = self.fetch_byte(bus);
                self.micro_state = MicroState::IndirectXStoreADummy(base);
                false
            }
            MicroState::IndirectXStoreADummy(base) => {
                bus.read(base as u16);
                let ptr = base.wrapping_add(self.x);
                self.micro_state = MicroState::IndirectXStoreALo(ptr);
                false
            }
            MicroState::IndirectXStoreALo(ptr) => {
                let lo = bus.read(ptr as u16);
                self.micro_state = MicroState::IndirectXStoreAHi(ptr, lo);
                false
            }
            MicroState::IndirectXStoreAHi(ptr, lo) => {
                let hi = bus.read(ptr.wrapping_add(1) as u16);
                let addr = u16::from_le_bytes([lo, hi]);
                self.micro_state = MicroState::IndirectXStoreA(addr);
                false
            }
            MicroState::IndirectXStoreA(addr) => {
                bus.write(addr, self.a);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::IndirectXStoreAxFetch => {
                let base = self.fetch_byte(bus);
                self.micro_state = MicroState::IndirectXStoreAxDummy(base);
                false
            }
            MicroState::IndirectXStoreAxDummy(base) => {
                bus.read(base as u16);
                let ptr = base.wrapping_add(self.x);
                self.micro_state = MicroState::IndirectXStoreAxLo(ptr);
                false
            }
            MicroState::IndirectXStoreAxLo(ptr) => {
                let lo = bus.read(ptr as u16);
                self.micro_state = MicroState::IndirectXStoreAxHi(ptr, lo);
                false
            }
            MicroState::IndirectXStoreAxHi(ptr, lo) => {
                let hi = bus.read(ptr.wrapping_add(1) as u16);
                let addr = u16::from_le_bytes([lo, hi]);
                self.micro_state = MicroState::IndirectXStoreAx(addr);
                false
            }
            MicroState::IndirectXStoreAx(addr) => {
                bus.write(addr, self.ax_value());
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::IndirectXRmwFetch(op) => {
                let base = self.fetch_byte(bus);
                self.micro_state = MicroState::IndirectXRmwDummy(op, base);
                false
            }
            MicroState::IndirectXRmwDummy(op, base) => {
                bus.read(base as u16);
                let ptr = base.wrapping_add(self.x);
                self.micro_state = MicroState::IndirectXRmwLo(op, ptr);
                false
            }
            MicroState::IndirectXRmwLo(op, ptr) => {
                let lo = bus.read(ptr as u16);
                self.micro_state = MicroState::IndirectXRmwHi(op, ptr, lo);
                false
            }
            MicroState::IndirectXRmwHi(op, ptr, lo) => {
                let hi = bus.read(ptr.wrapping_add(1) as u16);
                let addr = u16::from_le_bytes([lo, hi]);
                self.micro_state = MicroState::IndirectXRmwRead(op, addr);
                false
            }
            MicroState::IndirectXRmwRead(op, addr) => {
                let old = bus.read(addr);
                self.micro_state = MicroState::AbsoluteIndexedRmwWriteOld(op, addr, old);
                false
            }
            MicroState::IndirectYFetch(op) => {
                let zp = self.fetch_byte(bus);
                self.micro_state = MicroState::IndirectYLo(op, zp);
                false
            }
            MicroState::IndirectYLo(op, zp) => {
                let lo = bus.read(zp as u16);
                self.micro_state = MicroState::IndirectYHi(op, zp, lo);
                false
            }
            MicroState::IndirectYHi(op, zp, lo) => {
                let hi = bus.read(zp.wrapping_add(1) as u16);
                let base = u16::from_le_bytes([lo, hi]);
                let addr = base.wrapping_add(self.y as u16);
                let page_cross = (base & 0xFF00) != (addr & 0xFF00);
                self.micro_state = MicroState::IndirectYRead(op, base, addr, page_cross);
                false
            }
            MicroState::IndirectYRead(op, base, addr, page_cross) => {
                if page_cross {
                    let dummy = (base & 0xFF00) | (addr & 0x00FF);
                    bus.read(dummy);
                    self.micro_state = MicroState::IndirectYRead(op, base, addr, false);
                    false
                } else {
                    let value = bus.read(addr);
                    self.apply_read_op(op, value);
                    self.micro_state = MicroState::FetchOpcode;
                    true
                }
            }
            MicroState::IndirectYStoreAFetch => {
                let zp = self.fetch_byte(bus);
                self.micro_state = MicroState::IndirectYStoreALo(zp);
                false
            }
            MicroState::IndirectYStoreALo(zp) => {
                let lo = bus.read(zp as u16);
                self.micro_state = MicroState::IndirectYStoreAHi(zp, lo);
                false
            }
            MicroState::IndirectYStoreAHi(zp, lo) => {
                let hi = bus.read(zp.wrapping_add(1) as u16);
                let base = u16::from_le_bytes([lo, hi]);
                let addr = base.wrapping_add(self.y as u16);
                self.micro_state =
                    MicroState::IndirectYStoreADummy((base & 0xFF00) | (addr & 0x00FF), addr);
                false
            }
            MicroState::IndirectYStoreADummy(dummy, addr) => {
                bus.read(dummy);
                self.micro_state = MicroState::IndirectYStoreA(addr);
                false
            }
            MicroState::IndirectYStoreA(addr) => {
                bus.write(addr, self.a);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::IndirectYRmwFetch(op) => {
                let zp = self.fetch_byte(bus);
                self.micro_state = MicroState::IndirectYRmwLo(op, zp);
                false
            }
            MicroState::IndirectYRmwLo(op, zp) => {
                let lo = bus.read(zp as u16);
                self.micro_state = MicroState::IndirectYRmwHi(op, zp, lo);
                false
            }
            MicroState::IndirectYRmwHi(op, zp, lo) => {
                let hi = bus.read(zp.wrapping_add(1) as u16);
                let base = u16::from_le_bytes([lo, hi]);
                let addr = base.wrapping_add(self.y as u16);
                let dummy = (base & 0xFF00) | (addr & 0x00FF);
                bus.read(dummy);
                self.micro_state = MicroState::IndirectYRmwDummy(op, addr);
                false
            }
            MicroState::IndirectYRmwDummy(op, addr) => {
                let old = bus.read(addr);
                self.micro_state = MicroState::IndirectYRmwRead(op, addr);
                self.micro_state = MicroState::AbsoluteIndexedRmwWriteOld(op, addr, old);
                false
            }
            MicroState::IndirectYRmwRead(op, addr) => {
                let old = bus.read(addr);
                self.micro_state = MicroState::AbsoluteIndexedRmwWriteOld(op, addr, old);
                false
            }
            MicroState::AccumulatorRmw(op) => {
                bus.read(self.pc);
                self.a = self.apply_rmw_accumulator(op, self.a);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::ZeroPageRmwAddr(op) => {
                let addr = self.fetch_byte(bus);
                self.micro_state = MicroState::ZeroPageRmwRead(op, addr);
                false
            }
            MicroState::ZeroPageRmwRead(op, addr) => {
                let old = bus.read(addr as u16);
                self.micro_state = MicroState::ZeroPageRmwWriteOld(op, addr, old);
                false
            }
            MicroState::ZeroPageRmwWriteOld(op, addr, old) => {
                bus.write(addr as u16, old);
                let new = self.apply_rmw_memory(op, old);
                self.micro_state = MicroState::ZeroPageRmwWriteNew(addr, new);
                false
            }
            MicroState::ZeroPageRmwWriteNew(addr, new) => {
                bus.write(addr as u16, new);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::ZeroPageIndexedRmwBase(op, index_reg) => {
                let base = self.fetch_byte(bus);
                bus.read(base as u16);
                let addr = base.wrapping_add(self.index_value(index_reg));
                self.micro_state = MicroState::ZeroPageIndexedRmwRead(op, addr);
                false
            }
            MicroState::ZeroPageIndexedRmwRead(op, addr) => {
                let old = bus.read(addr as u16);
                self.micro_state = MicroState::ZeroPageRmwWriteOld(op, addr, old);
                false
            }
            MicroState::AbsoluteRmwLo(op) => {
                let lo = self.fetch_byte(bus);
                self.micro_state = MicroState::AbsoluteRmwHi(op, lo);
                false
            }
            MicroState::AbsoluteRmwHi(op, lo) => {
                let hi = self.fetch_byte(bus);
                let addr = u16::from_le_bytes([lo, hi]);
                self.micro_state = MicroState::AbsoluteRmwRead(op, addr);
                false
            }
            MicroState::AbsoluteRmwRead(op, addr) => {
                let old = bus.read(addr);
                self.micro_state = MicroState::AbsoluteIndexedRmwWriteOld(op, addr, old);
                false
            }
            MicroState::AbsoluteIndexedRmwLo(op, index_reg) => {
                let lo = self.fetch_byte(bus);
                self.micro_state = MicroState::AbsoluteIndexedRmwHi(op, index_reg, lo);
                false
            }
            MicroState::AbsoluteIndexedRmwHi(op, index_reg, lo) => {
                let hi = self.fetch_byte(bus);
                let base = u16::from_le_bytes([lo, hi]);
                let addr = base.wrapping_add(self.index_value(index_reg) as u16);
                let dummy = (base & 0xFF00) | (addr & 0x00FF);
                bus.read(dummy);
                self.micro_state = MicroState::AbsoluteIndexedRmwRead(op, addr);
                false
            }
            MicroState::AbsoluteIndexedRmwRead(op, addr) => {
                let old = bus.read(addr);
                self.micro_state = MicroState::AbsoluteIndexedRmwWriteOld(op, addr, old);
                false
            }
            MicroState::AbsoluteIndexedRmwWriteOld(op, addr, old) => {
                bus.write(addr, old);
                let new = self.apply_rmw_memory(op, old);
                self.micro_state = MicroState::AbsoluteIndexedRmwWriteNew(addr, new);
                false
            }
            MicroState::AbsoluteIndexedRmwWriteNew(addr, new) => {
                bus.write(addr, new);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::BranchOffset(cond) => {
                let offset = self.fetch_byte(bus) as i8 as i16;
                let target = self.pc.wrapping_add(offset as u16);
                if self.branch_taken(cond) {
                    bus.read(self.pc);
                    let page_cross = (self.pc & 0xFF00) != (target & 0xFF00);
                    self.micro_state = MicroState::BranchFinal(target, page_cross);
                    false
                } else {
                    self.micro_state = MicroState::FetchOpcode;
                    true
                }
            }
            MicroState::BranchFinal(target, page_cross) => {
                if page_cross {
                    let intermediate = (self.pc & 0xFF00) | (target & 0x00FF);
                    bus.read(intermediate);
                }
                self.pc = target;
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::JsrLow => {
                let low = self.fetch_byte(bus);
                self.micro_state = MicroState::JsrDummyStackRead(low);
                false
            }
            MicroState::JsrDummyStackRead(low) => {
                bus.read(0x0100 | self.sp as u16);
                self.micro_state = MicroState::JsrPushHi(low);
                false
            }
            MicroState::JsrPushHi(low) => {
                bus.write(0x0100 | self.sp as u16, (self.pc >> 8) as u8);
                self.sp = self.sp.wrapping_sub(1);
                self.micro_state = MicroState::JsrPushLo(low);
                false
            }
            MicroState::JsrPushLo(low) => {
                bus.write(0x0100 | self.sp as u16, self.pc as u8);
                self.sp = self.sp.wrapping_sub(1);
                self.micro_state = MicroState::JsrHigh(low);
                false
            }
            MicroState::JsrHigh(low) => {
                let high = self.fetch_byte(bus);
                self.pc = u16::from_le_bytes([low, high]);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::JmpIndirectLo => {
                let lo = self.fetch_byte(bus);
                self.micro_state = MicroState::JmpIndirectHi(lo);
                false
            }
            MicroState::JmpIndirectHi(lo) => {
                let hi = self.fetch_byte(bus);
                let ptr = u16::from_le_bytes([lo, hi]);
                self.micro_state = MicroState::JmpIndirectReadLo(ptr);
                false
            }
            MicroState::JmpIndirectReadLo(ptr) => {
                let lo = bus.read(ptr);
                self.micro_state = MicroState::JmpIndirectReadHi(ptr, lo);
                false
            }
            MicroState::JmpIndirectReadHi(ptr, lo) => {
                let hi_addr = (ptr & 0xFF00) | (ptr.wrapping_add(1) & 0x00FF);
                let hi = bus.read(hi_addr);
                self.pc = u16::from_le_bytes([lo, hi]);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::PhaIdle => {
                bus.read(self.pc);
                self.micro_state = MicroState::PhaWrite(self.a);
                false
            }
            MicroState::PhaWrite(value) => {
                bus.write(0x0100 | self.sp as u16, value);
                self.sp = self.sp.wrapping_sub(1);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::PlaIdle(target) => {
                bus.read(self.pc);
                self.micro_state = MicroState::PlaPullDummy(target);
                false
            }
            MicroState::PlaPullDummy(target) => {
                bus.read(0x0100 | self.sp as u16);
                self.sp = self.sp.wrapping_add(1);
                self.micro_state = MicroState::PlaPullRead(target);
                false
            }
            MicroState::PlaPullRead(target) => {
                let value = bus.read(0x0100 | self.sp as u16);
                match target {
                    PullTarget::A => {
                        self.a = value;
                        self.set_zn(self.a);
                    }
                    PullTarget::P => self.p = value | flags::U,
                }
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::RtsIdle => {
                bus.read(self.pc);
                self.micro_state = MicroState::RtsPullLoDummy;
                false
            }
            MicroState::RtsPullLoDummy => {
                bus.read(0x0100 | self.sp as u16);
                self.sp = self.sp.wrapping_add(1);
                self.micro_state = MicroState::RtsPullLoRead;
                false
            }
            MicroState::RtsPullLoRead => {
                let lo = bus.read(0x0100 | self.sp as u16);
                self.sp = self.sp.wrapping_add(1);
                self.micro_state = MicroState::RtsPullHiRead(lo);
                false
            }
            MicroState::RtsPullHiRead(lo) => {
                let hi = bus.read(0x0100 | self.sp as u16);
                let addr = u16::from_le_bytes([lo, hi]).wrapping_add(1);
                self.micro_state = MicroState::RtsFinal(addr);
                false
            }
            MicroState::RtsFinal(addr) => {
                self.pc = addr;
                bus.read(self.pc);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::RtiIdle => {
                bus.read(self.pc);
                self.micro_state = MicroState::RtiPullPDummy;
                false
            }
            MicroState::RtiPullPDummy => {
                bus.read(0x0100 | self.sp as u16);
                self.sp = self.sp.wrapping_add(1);
                self.micro_state = MicroState::RtiPullPRead;
                false
            }
            MicroState::RtiPullPRead => {
                let p = bus.read(0x0100 | self.sp as u16);
                self.p = (p | flags::U) & !flags::B;
                self.sp = self.sp.wrapping_add(1);
                self.micro_state = MicroState::RtiPullLoRead;
                false
            }
            MicroState::RtiPullLoRead => {
                let lo = bus.read(0x0100 | self.sp as u16);
                self.sp = self.sp.wrapping_add(1);
                self.micro_state = MicroState::RtiPullHiRead(lo);
                false
            }
            MicroState::RtiPullHiRead(lo) => {
                let hi = bus.read(0x0100 | self.sp as u16);
                self.pc = u16::from_le_bytes([lo, hi]);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::IrqRead(vector_base, pushed_p) => {
                bus.read(self.pc);
                self.micro_state = MicroState::IrqPushHi(vector_base, pushed_p);
                false
            }
            MicroState::IrqPushHi(vector_base, pushed_p) => {
                bus.write(0x0100 | self.sp as u16, (self.pc >> 8) as u8);
                self.sp = self.sp.wrapping_sub(1);
                self.micro_state = MicroState::IrqPushLo(vector_base, pushed_p);
                false
            }
            MicroState::IrqPushLo(vector_base, pushed_p) => {
                bus.write(0x0100 | self.sp as u16, self.pc as u8);
                self.sp = self.sp.wrapping_sub(1);
                self.micro_state = MicroState::IrqPushP(vector_base, pushed_p);
                false
            }
            MicroState::IrqPushP(vector_base, pushed_p) => {
                bus.write(0x0100 | self.sp as u16, pushed_p);
                self.sp = self.sp.wrapping_sub(1);
                self.p |= flags::I;
                self.micro_state = MicroState::IrqVectorLo(vector_base);
                false
            }
            MicroState::IrqVectorLo(vector_base) => {
                let lo = bus.read(vector_base);
                self.micro_state = MicroState::IrqVectorHi(vector_base, lo);
                false
            }
            MicroState::IrqVectorHi(vector_base, lo) => {
                let hi = bus.read(vector_base.wrapping_add(1));
                self.pc = u16::from_le_bytes([lo, hi]);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
            MicroState::BrkPad => {
                bus.read(self.pc);
                self.pc = self.pc.wrapping_add(1);
                self.micro_state = MicroState::BrkPushHi;
                false
            }
            MicroState::BrkPushHi => {
                bus.write(0x0100 | self.sp as u16, (self.pc >> 8) as u8);
                self.sp = self.sp.wrapping_sub(1);
                self.micro_state = MicroState::BrkPushLo;
                false
            }
            MicroState::BrkPushLo => {
                bus.write(0x0100 | self.sp as u16, self.pc as u8);
                self.sp = self.sp.wrapping_sub(1);
                self.micro_state = MicroState::BrkPushP;
                false
            }
            MicroState::BrkPushP => {
                bus.write(0x0100 | self.sp as u16, self.p | flags::B | flags::U);
                self.sp = self.sp.wrapping_sub(1);
                self.p |= flags::I;
                self.micro_state = MicroState::BrkVectorLo;
                false
            }
            MicroState::BrkVectorLo => {
                let lo = bus.read(0xFFFE);
                self.micro_state = MicroState::BrkVectorHi(lo);
                false
            }
            MicroState::BrkVectorHi(lo) => {
                let hi = bus.read(0xFFFF);
                self.pc = u16::from_le_bytes([lo, hi]);
                self.micro_state = MicroState::FetchOpcode;
                true
            }
        }
    }

    // --- Flag helpers ---
    pub fn set_flag(&mut self, flag: u8, val: bool) {
        if val {
            self.p |= flag;
        } else {
            self.p &= !flag;
        }
    }

    pub fn get_flag(&self, flag: u8) -> bool {
        self.p & flag != 0
    }

    pub fn set_zn(&mut self, val: u8) {
        self.set_flag(flags::Z, val == 0);
        self.set_flag(flags::N, val & 0x80 != 0);
    }

    fn set_reg(&mut self, target: RegTarget, value: u8) {
        match target {
            RegTarget::A => self.a = value,
            RegTarget::X => self.x = value,
            RegTarget::Y => self.y = value,
        }
    }

    fn apply_two_cycle_op(&mut self, op: TwoCycleOp) {
        match op {
            TwoCycleOp::Nop => {}
            TwoCycleOp::Jam(opcode) => {
                log::warn!("JAM 0x{opcode:02X} at ${:04X}", self.pc.wrapping_sub(1))
            }
            TwoCycleOp::Unknown(opcode) => {
                log::warn!(
                    "Unknown opcode: 0x{opcode:02X} at PC=0x{:04X}",
                    self.pc.wrapping_sub(1)
                )
            }
            TwoCycleOp::Tax => {
                self.x = self.a;
                self.set_zn(self.x);
            }
            TwoCycleOp::Tay => {
                self.y = self.a;
                self.set_zn(self.y);
            }
            TwoCycleOp::Txa => {
                self.a = self.x;
                self.set_zn(self.a);
            }
            TwoCycleOp::Tya => {
                self.a = self.y;
                self.set_zn(self.a);
            }
            TwoCycleOp::Tsx => {
                self.x = self.sp;
                self.set_zn(self.x);
            }
            TwoCycleOp::Txs => self.sp = self.x,
            TwoCycleOp::Inx => {
                self.x = self.x.wrapping_add(1);
                self.set_zn(self.x);
            }
            TwoCycleOp::Iny => {
                self.y = self.y.wrapping_add(1);
                self.set_zn(self.y);
            }
            TwoCycleOp::Dex => {
                self.x = self.x.wrapping_sub(1);
                self.set_zn(self.x);
            }
            TwoCycleOp::Dey => {
                self.y = self.y.wrapping_sub(1);
                self.set_zn(self.y);
            }
            TwoCycleOp::Clc => self.set_flag(flags::C, false),
            TwoCycleOp::Sec => self.set_flag(flags::C, true),
            TwoCycleOp::Cli => self.set_flag(flags::I, false),
            TwoCycleOp::Sei => self.set_flag(flags::I, true),
            TwoCycleOp::Cld => self.set_flag(flags::D, false),
            TwoCycleOp::Sed => self.set_flag(flags::D, true),
            TwoCycleOp::Clv => self.set_flag(flags::V, false),
        }
    }

    fn branch_taken(&self, cond: BranchCond) -> bool {
        match cond {
            BranchCond::Bcc => !self.get_flag(flags::C),
            BranchCond::Bcs => self.get_flag(flags::C),
            BranchCond::Beq => self.get_flag(flags::Z),
            BranchCond::Bne => !self.get_flag(flags::Z),
            BranchCond::Bmi => self.get_flag(flags::N),
            BranchCond::Bpl => !self.get_flag(flags::N),
            BranchCond::Bvs => self.get_flag(flags::V),
            BranchCond::Bvc => !self.get_flag(flags::V),
        }
    }

    fn index_value(&self, reg: IndexReg) -> u8 {
        match reg {
            IndexReg::X => self.x,
            IndexReg::Y => self.y,
        }
    }

    fn reg_value(&self, target: RegTarget) -> u8 {
        match target {
            RegTarget::A => self.a,
            RegTarget::X => self.x,
            RegTarget::Y => self.y,
        }
    }

    fn ax_value(&self) -> u8 {
        self.a & self.x
    }

    fn apply_read_op(&mut self, op: ReadOp, value: u8) {
        match op {
            ReadOp::Nop => {}
            ReadOp::Load(target) => {
                self.set_reg(target, value);
                self.set_zn(value);
            }
            ReadOp::Lax => {
                self.a = value;
                self.x = value;
                self.set_zn(value);
            }
            ReadOp::Adc => self.adc(value),
            ReadOp::Sbc => self.sbc(value),
            ReadOp::Alr => {
                self.a &= value;
                self.set_flag(flags::C, self.a & 0x01 != 0);
                self.a >>= 1;
                self.set_zn(self.a);
            }
            ReadOp::Anc => {
                self.a &= value;
                self.set_zn(self.a);
                self.set_flag(flags::C, self.a & 0x80 != 0);
            }
            ReadOp::Arr => {
                self.a &= value;
                let carry_in = if self.get_flag(flags::C) { 0x80 } else { 0 };
                let result = (self.a >> 1) | carry_in;
                self.a = result;
                self.set_zn(self.a);
                self.set_flag(flags::C, self.a & 0x40 != 0);
                self.set_flag(flags::V, ((self.a >> 6) ^ (self.a >> 5)) & 1 != 0);
            }
            ReadOp::Axs => {
                let ax = self.ax_value();
                let result = ax.wrapping_sub(value);
                self.x = result;
                self.set_flag(flags::C, ax >= value);
                self.set_zn(self.x);
            }
            ReadOp::And => {
                self.a &= value;
                self.set_zn(self.a);
            }
            ReadOp::Ora => {
                self.a |= value;
                self.set_zn(self.a);
            }
            ReadOp::Eor => {
                self.a ^= value;
                self.set_zn(self.a);
            }
            ReadOp::CmpA => self.cmp(self.a, value),
            ReadOp::CmpX => self.cmp(self.x, value),
            ReadOp::CmpY => self.cmp(self.y, value),
            ReadOp::Bit => {
                self.set_flag(flags::Z, self.a & value == 0);
                self.set_flag(flags::N, value & 0x80 != 0);
                self.set_flag(flags::V, value & 0x40 != 0);
            }
        }
    }

    fn adc(&mut self, value: u8) {
        let carry_in = u8::from(self.get_flag(flags::C));
        let a = self.a;
        let binary_sum = a as u16 + value as u16 + carry_in as u16;
        self.set_flag(
            flags::V,
            (!(a ^ value) & (a ^ binary_sum as u8) & 0x80) != 0,
        );

        if self.get_flag(flags::D) {
            let mut lo = (a & 0x0F) + (value & 0x0F) + carry_in;
            let mut carry = 0;
            if lo > 9 {
                lo = lo.wrapping_add(6);
                carry = 1;
            }

            let mut hi = (a >> 4) + (value >> 4) + carry;
            if hi > 9 {
                hi = hi.wrapping_add(6);
            }

            self.set_flag(flags::C, hi > 0x0F);
            self.a = (hi << 4) | (lo & 0x0F);
            self.set_zn(self.a);
            return;
        }

        self.set_flag(flags::C, binary_sum > 0xFF);
        self.a = binary_sum as u8;
        self.set_zn(self.a);
    }

    fn sbc(&mut self, value: u8) {
        let carry_in = u8::from(self.get_flag(flags::C));
        let a = self.a;
        let diff = a as i16 - value as i16 - (1 - carry_in) as i16;
        let result = diff as u8;
        self.set_flag(flags::V, ((a ^ result) & (a ^ value) & 0x80) != 0);

        if self.get_flag(flags::D) {
            let mut lo = (a & 0x0F) as i16 - (value & 0x0F) as i16 - (1 - carry_in) as i16;
            let mut borrow = 0i16;
            if lo < 0 {
                lo -= 6;
                borrow = 1;
            }

            let mut hi = (a >> 4) as i16 - (value >> 4) as i16 - borrow;
            if hi < 0 {
                hi -= 6;
            }

            self.set_flag(flags::C, diff >= 0);
            self.a = (((hi as u8) << 4) & 0xF0) | ((lo as u8) & 0x0F);
            self.set_zn(self.a);
            return;
        }

        self.set_flag(flags::C, diff >= 0);
        self.a = result;
        self.set_zn(self.a);
    }

    fn cmp(&mut self, reg: u8, value: u8) {
        let result = reg.wrapping_sub(value);
        self.set_flag(flags::C, reg >= value);
        self.set_zn(result);
    }

    fn apply_rmw_accumulator(&mut self, op: RmwOp, value: u8) -> u8 {
        match op {
            RmwOp::Inc => {
                let v = value.wrapping_add(1);
                self.set_zn(v);
                v
            }
            RmwOp::Dec => {
                let v = value.wrapping_sub(1);
                self.set_zn(v);
                v
            }
            RmwOp::Asl => {
                self.set_flag(flags::C, value & 0x80 != 0);
                let v = value << 1;
                self.set_zn(v);
                v
            }
            RmwOp::Lsr => {
                self.set_flag(flags::C, value & 0x01 != 0);
                let v = value >> 1;
                self.set_zn(v);
                v
            }
            RmwOp::Rol => {
                let carry_in = self.get_flag(flags::C) as u8;
                self.set_flag(flags::C, value & 0x80 != 0);
                let v = (value << 1) | carry_in;
                self.set_zn(v);
                v
            }
            RmwOp::Ror => {
                let carry_in = self.get_flag(flags::C) as u8;
                self.set_flag(flags::C, value & 0x01 != 0);
                let v = (value >> 1) | (carry_in << 7);
                self.set_zn(v);
                v
            }
            RmwOp::Dcp | RmwOp::Isb | RmwOp::Slo | RmwOp::Rla | RmwOp::Sre | RmwOp::Rra => {
                unreachable!("unofficial memory RMW op used via accumulator path")
            }
        }
    }

    fn apply_rmw_memory(&mut self, op: RmwOp, value: u8) -> u8 {
        match op {
            RmwOp::Inc | RmwOp::Dec | RmwOp::Asl | RmwOp::Lsr | RmwOp::Rol | RmwOp::Ror => {
                self.apply_rmw_accumulator(op, value)
            }
            RmwOp::Dcp => {
                let v = value.wrapping_sub(1);
                self.cmp(self.a, v);
                v
            }
            RmwOp::Isb => {
                let v = value.wrapping_add(1);
                self.sbc(v);
                v
            }
            RmwOp::Slo => {
                self.set_flag(flags::C, value & 0x80 != 0);
                let v = value << 1;
                self.a |= v;
                self.set_zn(self.a);
                v
            }
            RmwOp::Rla => {
                let carry_in = self.get_flag(flags::C) as u8;
                self.set_flag(flags::C, value & 0x80 != 0);
                let v = (value << 1) | carry_in;
                self.a &= v;
                self.set_zn(self.a);
                v
            }
            RmwOp::Sre => {
                self.set_flag(flags::C, value & 0x01 != 0);
                let v = value >> 1;
                self.a ^= v;
                self.set_zn(self.a);
                v
            }
            RmwOp::Rra => {
                let carry_in = self.get_flag(flags::C) as u8;
                self.set_flag(flags::C, value & 0x01 != 0);
                let v = (value >> 1) | (carry_in << 7);
                self.adc(v);
                v
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Cpu, flags};
    use crate::bus::Bus;

    struct TestBus {
        mem: [u8; 65536],
        reads: Vec<u16>,
        writes: Vec<(u16, u8)>,
    }

    impl Default for TestBus {
        fn default() -> Self {
            Self {
                mem: [0; 65536],
                reads: Vec::new(),
                writes: Vec::new(),
            }
        }
    }

    impl Bus for TestBus {
        fn read(&mut self, addr: u16) -> u8 {
            self.reads.push(addr);
            self.mem[addr as usize]
        }

        fn write(&mut self, addr: u16, val: u8) {
            self.writes.push((addr, val));
            self.mem[addr as usize] = val;
        }
    }

    fn step_instruction(cpu: &mut Cpu, bus: &mut TestBus) -> u32 {
        let mut cycles = 0;
        loop {
            cycles += 1;
            if cpu.step_cycle(bus) {
                return cycles;
            }
        }
    }

    #[test]
    fn jsr_takes_six_cycles_and_performs_dummy_stack_read() {
        let mut cpu = Cpu::new();
        let mut bus = TestBus::default();
        cpu.pc = 0x2000;
        cpu.sp = 0xFD;
        bus.mem[0x2000] = 0x20;
        bus.mem[0x2001] = 0x34;
        bus.mem[0x2002] = 0x12;

        let cycles = step_instruction(&mut cpu, &mut bus);

        assert_eq!(cycles, 6);
        assert_eq!(cpu.pc, 0x1234);
        assert_eq!(cpu.sp, 0xFB);
        assert_eq!(bus.reads, vec![0x2000, 0x2001, 0x01FD, 0x2002]);
        assert_eq!(bus.writes, vec![(0x01FD, 0x20), (0x01FC, 0x02)]);
    }

    #[test]
    fn rts_takes_six_cycles_and_returns_to_next_instruction() {
        let mut cpu = Cpu::new();
        let mut bus = TestBus::default();
        cpu.pc = 0x3000;
        cpu.sp = 0xFB;
        bus.mem[0x3000] = 0x60;
        bus.mem[0x01FC] = 0x34;
        bus.mem[0x01FD] = 0x12;

        let cycles = step_instruction(&mut cpu, &mut bus);

        assert_eq!(cycles, 6);
        assert_eq!(cpu.pc, 0x1235);
        assert_eq!(cpu.sp, 0xFD);
    }

    #[test]
    fn rti_takes_six_cycles_and_restores_flags_and_pc() {
        let mut cpu = Cpu::new();
        let mut bus = TestBus::default();
        cpu.pc = 0x4000;
        cpu.sp = 0xFA;
        bus.mem[0x4000] = 0x40;
        bus.mem[0x01FB] = 0xC3;
        bus.mem[0x01FC] = 0x78;
        bus.mem[0x01FD] = 0x56;

        let cycles = step_instruction(&mut cpu, &mut bus);

        assert_eq!(cycles, 6);
        assert_eq!(cpu.pc, 0x5678);
        assert_eq!(cpu.sp, 0xFD);
        assert_eq!(cpu.p, (0xC3 | flags::U) & !flags::B);
    }

    #[test]
    fn adc_uses_bcd_in_decimal_mode() {
        let mut cpu = Cpu::new();
        cpu.a = 0x45;
        cpu.p |= flags::D;
        cpu.set_flag(flags::C, false);

        cpu.adc(0x55);

        assert_eq!(cpu.a, 0x00);
        assert!(cpu.get_flag(flags::C));
        assert!(cpu.get_flag(flags::Z));
    }

    #[test]
    fn sbc_uses_bcd_in_decimal_mode() {
        let mut cpu = Cpu::new();
        cpu.a = 0x50;
        cpu.p |= flags::D;
        cpu.set_flag(flags::C, true);

        cpu.sbc(0x01);

        assert_eq!(cpu.a, 0x49);
        assert!(cpu.get_flag(flags::C));
        assert!(!cpu.get_flag(flags::Z));
    }
}
