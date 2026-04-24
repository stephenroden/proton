#![allow(unused_variables, dead_code)]
mod decode;
pub mod ops;

use crate::bus::Z80Bus;
use ops::flags;

// ---------------------------------------------------------------------------
// Register enumerations
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Register8 {
    A,
    B,
    C,
    D,
    E,
    H,
    L,
    IXH,
    IXL,
    IYH,
    IYL,
    /// (HL) / (IX+d) / (IY+d) — resolved at runtime
    HLInd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Register16 {
    AF,
    BC,
    DE,
    HL,
    IX,
    IY,
    SP,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BranchCondition {
    Always,
    NZ,
    Z,
    NC,
    C,
    PO,
    PE,
    P,
    M,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShiftOp {
    Rlc,
    Rrc,
    Rl,
    Rr,
    Sla,
    Sra,
    Sll,
    Srl,
}

impl ShiftOp {
    pub fn from_bits(b: u8) -> Self {
        match b & 0x07 {
            0 => ShiftOp::Rlc,
            1 => ShiftOp::Rrc,
            2 => ShiftOp::Rl,
            3 => ShiftOp::Rr,
            4 => ShiftOp::Sla,
            5 => ShiftOp::Sra,
            6 => ShiftOp::Sll,
            7 => ShiftOp::Srl,
            _ => unreachable!(),
        }
    }
}

/// Which index-register prefix is active
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prefix {
    None,
    DD,
    FD,
}

// ---------------------------------------------------------------------------
// Micro-state machine
// ---------------------------------------------------------------------------

#[allow(clippy::enum_variant_names)]
#[derive(Clone, Copy, Debug)]
pub enum Z80MicroState {
    // ── Fetch ──
    FetchOpcode,
    FetchCb,                 // next byte is CB-prefix opcode
    FetchCbOp(u8),           // CB opcode read, execute
    FetchDd,                 // entering DD prefix
    FetchFd,                 // entering FD prefix
    FetchEd,                 // entering ED prefix
    FetchXyCbDisp(Prefix),   // DD/FD CB — read displacement
    FetchXyCbOp(Prefix, i8), // DD/FD CB d — read final op

    // ── Misc 1-byte ──
    Nop,
    Halt,
    Di,
    Ei,
    ExAfAf,
    Exx,
    Daa,
    Cpl,
    Scf,
    Ccf,
    Rlca,
    Rrca,
    Rla,
    Rra,

    // ── LD r, r' ──
    LdRR(Register8, Register8),         // includes (HL)-involving variants
    LdRRHlRead(Register8, u16),         // cycle 2: read from (HL)
    LdRRHlWrite(u8, u16),               // cycle 2: write to (HL)
    LdRRXyDispRead(Register8, Prefix),  // read d for LD r,(IX/IY+d)
    LdRRXyRead(Register8, u16),         // read (IX+d)/(IY+d)
    LdRRXyDispWrite(Register8, Prefix), // read d for LD (IX/IY+d),r
    LdRRXyWrite(u8, u16),               // write (IX+d)/(IY+d)

    // ── LD r, n ──
    LdRImm(Register8),    // read immediate into r (or (HL)/(IX+d))
    LdRImmHlVal(u8),      // cycle 3: write imm to (HL)
    LdRImmXyDisp(Prefix), // read d for (IX/IY+d),n
    LdRImmXyVal(u16),     // read n, then write to (IX/IY+d)

    // ── LD rp, nn ──
    LdRp16ImmLo(Register16),
    LdRp16ImmHi(Register16, u8),

    // ── LD (BC/DE), A / LD A, (BC/DE) ──
    LdBcIndA,
    LdDeIndA,
    LdABcInd,
    LdADeInd,

    // ── LD (nn), HL/IX/IY / LD HL/IX/IY, (nn) ──
    LdNnIndHlLo(bool, Register16), // false=store, true=load; read lo of nn
    LdNnIndHlHi(bool, Register16, u8), // read hi of nn
    LdNnIndHlWrite1(u16, Register16), // write lo
    LdNnIndHlWrite2(u16, Register16, u8), // write hi (store)
    LdNnIndHlRead1(u16, Register16), // read lo (load)
    LdNnIndHlRead2(u16, Register16, u8), // read hi (load)

    // ── LD (nn), A / LD A, (nn) ──
    LdNnIndALo,
    LdNnIndAHi(u8),
    LdNnIndAWrite(u16),
    LdANnIndLo,
    LdANnIndHi(u8),
    LdANnIndRead(u16),

    // ── LD SP, HL/IX/IY ──
    LdSpHl(Prefix),

    // ── INC/DEC r ──
    IncR(Register8),
    IncRHlRead(u16),
    IncRHlWrite(u8, u16),
    IncRXyDisp(Prefix, bool), // bool=dec
    IncRXyRead(u16, bool),    // bool=dec
    IncRXyWrite(u8, u16, bool),
    DecR(Register8),

    // ── INC/DEC rp ──
    IncRp(Register16),
    DecRp(Register16),

    // ── ADD HL, rp ──
    AddHlRp(Register16, Register16),
    AddHlRpWait(Register16, Register16), // extra internal cycle

    // ── ALU A, r ──
    AddAR(Register8),
    AdcAR(Register8),
    SubR(Register8),
    SbcAR(Register8),
    AndR(Register8),
    XorR(Register8),
    OrR(Register8),
    CpR(Register8),
    AluAHlRead(AluOp, u16),
    AluAXyDisp(AluOp, Prefix),
    AluAXyRead(AluOp, u16),

    // ── ALU A, n ──
    AddAImm,
    AdcAImm,
    SubImm,
    SbcAImm,
    AndImm,
    XorImm,
    OrImm,
    CpImm,

    // ── Branches ──
    JrFetch(BranchCondition),
    JrJump(i8),
    DjnzFetch,
    DjnzJump(i8),
    JpNnLo,
    JpNnHi(u8),
    JpCcNnLo(BranchCondition),
    JpCcNnHi(BranchCondition, u8),
    JpHl(Prefix),
    CallNnLo,
    CallNnHi(u8),
    CallPushHi(u16),
    CallPushLo(u16, u8),
    CallFinish(u16, u8),
    CallCcNnLo(BranchCondition),
    CallCcNnHi(BranchCondition, u8),
    Ret,
    RetLo,
    RetHi(u8),
    RetCc(BranchCondition),
    RetCcPop(BranchCondition),
    Rst(u8),
    RstPushHi(u8),
    RstPushLo(u8, u8),

    // ── Stack ──
    PushRp(Register16),
    PushHi(u8, u8), // (hi_val, lo_val)
    PushLo(u8),
    PopRp(Register16),
    PopLo(Register16),
    PopHi(Register16, u8),

    // ── EX (SP), HL/IX/IY ──
    ExSpHlRead1(Prefix),
    ExSpHlRead2(Prefix, u8),
    ExSpHlWrite1(Prefix, u16, u8, u8),
    ExSpHlWrite2(Prefix, u16, u8),
    ExSpHlFinal(u16),
    ExDeHl,

    // ── I/O ──
    InAN,
    InANRead(u16),
    OutNA,
    OutNAWrite(u16),
    // ED IN/OUT
    EdInC(Register8),
    EdInCRead(Register8, u16),
    EdOutC(Register8),
    EdOutCWrite(u16, u8),

    // ── Interrupts / special ──
    NmiPush1(u16),       // NMI: push PC hi
    NmiPush2(u16, u8),   // push PC lo
    NmiJump(u16),        // load PC from NMI vector
    IntAck,              // INT acknowledge cycle
    IntPush1(u16),       // push PC hi
    IntPush2(u16, u8),   // push PC lo
    IntVectorLo(u8),     // IM 2: read lo vector byte (carries data-bus byte)
    IntVectorHi(u8, u8), // IM 2: read hi vector byte (carries data-bus byte, lo)

    // ── CB-prefix ──
    CbShift(ShiftOp, Register8),
    CbShiftHlRead(ShiftOp, u16),
    CbShiftHlWrite(ShiftOp, u8, u16),
    CbBit(u8, Register8),
    CbBitHlRead(u8, u16),
    CbSet(u8, Register8),
    CbSetHlRead(u8, u16),
    CbSetHlWrite(u8, u16),
    CbRes(u8, Register8),
    CbResHlRead(u8, u16),
    CbResHlWrite(u8, u16),

    // ── DD/FD CB-prefix ──
    XyCbShift(ShiftOp, Prefix, i8),
    XyCbShiftRead(ShiftOp, u16),
    XyCbShiftWrite(ShiftOp, u8, u16),
    XyCbBit(u8, Prefix, i8),
    XyCbBitRead(u8, u16),
    XyCbSet(u8, Prefix, i8),
    XyCbSetRead(u8, u16),
    XyCbSetWrite(u8, u16),
    XyCbRes(u8, Prefix, i8),
    XyCbResRead(u8, u16),
    XyCbResWrite(u8, u16),

    // ── ED-prefix ──
    EdNop,
    EdNeg,
    EdRetN,
    EdRetNLo,
    EdRetNHi(u8),
    EdRetI,
    EdRetILo,
    EdRetIHi(u8),
    EdIm(u8),
    EdLdIA,
    EdLdRA,
    EdLdAI,
    EdLdAR,
    EdRld,
    EdRldRead(u16),
    EdRldWrite(u16, u8, u8),
    EdRrd,
    EdRrdRead(u16),
    EdRrdWrite(u16, u8, u8),
    EdSbcHl(Register16),
    EdSbcHlWait(Register16),
    EdAdcHl(Register16),
    EdAdcHlWait(Register16),
    EdLdNnRp16Lo(Register16, bool), // bool = load (true) or store (false)
    EdLdNnRp16Hi(Register16, bool, u8),
    EdLdNnRp16Rw1(Register16, bool, u16),
    EdLdNnRp16Rw2(Register16, bool, u16, u8),
    // Block instructions
    EdLdi,
    EdLdiRead(u8),
    EdLdiWrite(u8, u8),
    EdLdd,
    EdLddRead(u8),
    EdLddWrite(u8, u8),
    EdLdir,
    EdLdirRead(u8),
    EdLdirWrite(u8, u8),
    EdLdirLoop,
    EdLddr,
    EdLddrRead(u8),
    EdLddrWrite(u8, u8),
    EdLddrLoop,
    EdCpi,
    EdCpiRead(u8),
    EdCpiWait,
    EdCpd,
    EdCpdRead(u8),
    EdCpdWait,
    EdCpir,
    EdCpirRead(u8),
    EdCpirWait,
    EdCpirLoop,
    EdCpdr,
    EdCpdrRead(u8),
    EdCpdrWait,
    EdCpdrLoop,
    EdIni,
    EdIniAck(u8),
    EdIniWrite(u8, u8),
    EdInd,
    EdIndAck(u8),
    EdIndWrite(u8, u8),
    EdInir,
    EdInirAck(u8),
    EdInirWrite(u8, u8),
    EdInirLoop,
    EdIndr,
    EdIndrAck(u8),
    EdIndrWrite(u8, u8),
    EdIndrLoop,
    EdOuti,
    EdOutiRead(u8),
    EdOutiAck(u8, u8),
    EdOutd,
    EdOutdRead(u8),
    EdOutdAck(u8, u8),
    EdOtir,
    EdOtirRead(u8),
    EdOtirAck(u8, u8),
    EdOtirLoop,
    EdOtdr,
    EdOtdrRead(u8),
    EdOtdrAck(u8, u8),
    EdOtdrLoop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AluOp {
    AddA,
    AdcA,
    Sub,
    SbcA,
    And,
    Xor,
    Or,
    Cp,
}

// ---------------------------------------------------------------------------
// Z80 CPU struct
// ---------------------------------------------------------------------------

pub struct Z80 {
    pub a: u8,
    pub f: u8,
    pub b: u8,
    pub c: u8,
    pub d: u8,
    pub e: u8,
    pub h: u8,
    pub l: u8,
    // Shadow registers
    pub a_: u8,
    pub f_: u8,
    pub b_: u8,
    pub c_: u8,
    pub d_: u8,
    pub e_: u8,
    pub h_: u8,
    pub l_: u8,
    pub ix: u16,
    pub iy: u16,
    pub sp: u16,
    pub pc: u16,
    pub i: u8,
    pub r: u8,
    pub iff1: bool,
    pub iff2: bool,
    pub im: u8,
    pub halted: bool,
    pub cycles: u64,
    micro_state: Z80MicroState,
    /// Active DD/FD prefix for the current instruction fetch sequence
    prefix: Prefix,
    /// Data bus byte sampled during INT acknowledge (used for IM2 vector lookup)
    int_vec_byte: u8,
    /// EI inhibits maskable interrupt acceptance until the following instruction
    /// has completed.
    ei_delay: u8,
    retn_seen: bool,
}

impl Z80 {
    pub fn new() -> Self {
        Self {
            a: 0xFF,
            f: 0xFF,
            b: 0xFF,
            c: 0xFF,
            d: 0xFF,
            e: 0xFF,
            h: 0xFF,
            l: 0xFF,
            a_: 0xFF,
            f_: 0xFF,
            b_: 0xFF,
            c_: 0xFF,
            d_: 0xFF,
            e_: 0xFF,
            h_: 0xFF,
            l_: 0xFF,
            ix: 0xFFFF,
            iy: 0xFFFF,
            sp: 0xFFFF,
            pc: 0x0000,
            i: 0,
            r: 0,
            iff1: false,
            iff2: false,
            im: 0,
            halted: false,
            cycles: 0,
            micro_state: Z80MicroState::FetchOpcode,
            prefix: Prefix::None,
            int_vec_byte: 0xFF,
            ei_delay: 0,
            retn_seen: false,
        }
    }

    pub fn reset(&mut self) {
        self.pc = 0x0000;
        self.sp = 0xFFFF;
        self.iff1 = false;
        self.iff2 = false;
        self.im = 0;
        self.halted = false;
        self.micro_state = Z80MicroState::FetchOpcode;
        self.prefix = Prefix::None;
        self.r = 0;
        self.ei_delay = 0;
        self.retn_seen = false;
    }

    pub fn at_instruction_boundary(&self) -> bool {
        matches!(self.micro_state, Z80MicroState::FetchOpcode) && self.prefix == Prefix::None
    }

    pub fn maskable_interrupts_inhibited(&self) -> bool {
        self.ei_delay != 0
    }

    pub fn take_retn_event(&mut self) -> bool {
        let seen = self.retn_seen;
        self.retn_seen = false;
        seen
    }

    // ── 16-bit register pair accessors ──

    pub fn bc(&self) -> u16 {
        u16::from_be_bytes([self.b, self.c])
    }
    pub fn de(&self) -> u16 {
        u16::from_be_bytes([self.d, self.e])
    }
    pub fn hl(&self) -> u16 {
        u16::from_be_bytes([self.h, self.l])
    }
    pub fn af(&self) -> u16 {
        u16::from_be_bytes([self.a, self.f])
    }

    pub fn set_bc(&mut self, v: u16) {
        let [hi, lo] = v.to_be_bytes();
        self.b = hi;
        self.c = lo;
    }
    pub fn set_de(&mut self, v: u16) {
        let [hi, lo] = v.to_be_bytes();
        self.d = hi;
        self.e = lo;
    }
    pub fn set_hl(&mut self, v: u16) {
        let [hi, lo] = v.to_be_bytes();
        self.h = hi;
        self.l = lo;
    }
    pub fn set_af(&mut self, v: u16) {
        let [hi, lo] = v.to_be_bytes();
        self.a = hi;
        self.f = lo;
    }

    pub fn rp_read(&self, rp: Register16) -> u16 {
        match rp {
            Register16::AF => self.af(),
            Register16::BC => self.bc(),
            Register16::DE => self.de(),
            Register16::HL => self.hl(),
            Register16::IX => self.ix,
            Register16::IY => self.iy,
            Register16::SP => self.sp,
        }
    }

    pub fn rp_write(&mut self, rp: Register16, v: u16) {
        match rp {
            Register16::AF => self.set_af(v),
            Register16::BC => self.set_bc(v),
            Register16::DE => self.set_de(v),
            Register16::HL => self.set_hl(v),
            Register16::IX => self.ix = v,
            Register16::IY => self.iy = v,
            Register16::SP => self.sp = v,
        }
    }

    // ── 8-bit register accessors (non-indirect) ──

    fn r8_read(&self, r: Register8) -> u8 {
        match r {
            Register8::A => self.a,
            Register8::B => self.b,
            Register8::C => self.c,
            Register8::D => self.d,
            Register8::E => self.e,
            Register8::H => self.h,
            Register8::L => self.l,
            Register8::IXH => (self.ix >> 8) as u8,
            Register8::IXL => self.ix as u8,
            Register8::IYH => (self.iy >> 8) as u8,
            Register8::IYL => self.iy as u8,
            Register8::HLInd => panic!("HLInd must be resolved before r8_read"),
        }
    }

    fn r8_write(&mut self, r: Register8, v: u8) {
        match r {
            Register8::A => self.a = v,
            Register8::B => self.b = v,
            Register8::C => self.c = v,
            Register8::D => self.d = v,
            Register8::E => self.e = v,
            Register8::H => self.h = v,
            Register8::L => self.l = v,
            Register8::IXH => self.ix = (self.ix & 0x00FF) | ((v as u16) << 8),
            Register8::IXL => self.ix = (self.ix & 0xFF00) | v as u16,
            Register8::IYH => self.iy = (self.iy & 0x00FF) | ((v as u16) << 8),
            Register8::IYL => self.iy = (self.iy & 0xFF00) | v as u16,
            Register8::HLInd => panic!("HLInd must be resolved before r8_write"),
        }
    }

    /// Effective address for (HL), (IX+d), (IY+d) based on prefix
    fn hl_addr(&self) -> u16 {
        self.hl()
    }

    fn xy_addr(&self, prefix: Prefix, disp: i8) -> u16 {
        let base = match prefix {
            Prefix::DD => self.ix,
            Prefix::FD => self.iy,
            Prefix::None => self.hl(),
        };
        base.wrapping_add(disp as u16)
    }

    fn hl_reg_for_prefix(&self, prefix: Prefix) -> Register16 {
        match prefix {
            Prefix::DD => Register16::IX,
            Prefix::FD => Register16::IY,
            Prefix::None => Register16::HL,
        }
    }

    // ── Condition test ──

    fn test_cc(&self, cc: BranchCondition) -> bool {
        match cc {
            BranchCondition::Always => true,
            BranchCondition::NZ => self.f & flags::Z == 0,
            BranchCondition::Z => self.f & flags::Z != 0,
            BranchCondition::NC => self.f & flags::C == 0,
            BranchCondition::C => self.f & flags::C != 0,
            BranchCondition::PO => self.f & flags::PV == 0,
            BranchCondition::PE => self.f & flags::PV != 0,
            BranchCondition::P => self.f & flags::S == 0,
            BranchCondition::M => self.f & flags::S != 0,
        }
    }

    // ── Stack helpers ──

    fn push_byte(&mut self, bus: &mut impl Z80Bus, v: u8) {
        self.sp = self.sp.wrapping_sub(1);
        bus.write(self.sp, v);
    }

    fn pop_byte(&mut self, bus: &mut impl Z80Bus) -> u8 {
        let v = bus.read(self.sp);
        self.sp = self.sp.wrapping_add(1);
        v
    }

    // ── Apply ALU operation to A ──

    fn alu_op(&mut self, op: AluOp, val: u8) {
        match op {
            AluOp::AddA => self.a = ops::add8(self.a, val, &mut self.f),
            AluOp::AdcA => self.a = ops::adc8(self.a, val, &mut self.f),
            AluOp::Sub => self.a = ops::sub8(self.a, val, &mut self.f),
            AluOp::SbcA => self.a = ops::sbc8(self.a, val, &mut self.f),
            AluOp::And => self.a = ops::and8(self.a, val, &mut self.f),
            AluOp::Xor => self.a = ops::xor8(self.a, val, &mut self.f),
            AluOp::Or => self.a = ops::or8(self.a, val, &mut self.f),
            AluOp::Cp => {
                ops::cp8(self.a, val, &mut self.f);
            }
        }
    }

    // ── Shift/rotate helper ──

    fn apply_shift(&mut self, op: ShiftOp, val: u8) -> u8 {
        match op {
            ShiftOp::Rlc => ops::rlc(val, &mut self.f),
            ShiftOp::Rrc => ops::rrc(val, &mut self.f),
            ShiftOp::Rl => ops::rl(val, &mut self.f),
            ShiftOp::Rr => ops::rr(val, &mut self.f),
            ShiftOp::Sla => ops::sla(val, &mut self.f),
            ShiftOp::Sra => ops::sra(val, &mut self.f),
            ShiftOp::Sll => ops::sll(val, &mut self.f),
            ShiftOp::Srl => ops::srl(val, &mut self.f),
        }
    }

    // ── Interrupt entry ──

    pub fn begin_nmi(&mut self) {
        self.halted = false;
        self.iff2 = self.iff1;
        self.iff1 = false;
        self.ei_delay = 0;
        let pc = self.pc;
        self.micro_state = Z80MicroState::NmiPush1(pc);
    }

    pub fn begin_int(&mut self) {
        self.halted = false;
        self.iff1 = false;
        self.iff2 = false;
        self.ei_delay = 0;
        let pc = self.pc;
        self.micro_state = Z80MicroState::IntAck;
        // We'll use pc via IntPush1 in the next cycles
        let _ = pc;
    }

    // ── Fetch helpers ──

    fn fetch_byte(&mut self, bus: &mut impl Z80Bus) -> u8 {
        let v = bus.read(self.pc);
        self.pc = self.pc.wrapping_add(1);
        self.r = self.r.wrapping_add(1);
        v
    }

    // ---------------------------------------------------------------------------
    // step_cycle — advance one micro-state and report its timing cost
    // ---------------------------------------------------------------------------

    /// Advance the CPU by one micro-state transition and return the number of
    /// Z80 T-states that transition consumed.
    pub fn step_cycle(&mut self, bus: &mut impl Z80Bus) -> u8 {
        let state = self.micro_state;
        let taken = self.step_t_states(state);
        let next = self.step_state(state, bus);
        if !matches!(state, Z80MicroState::FetchOpcode)
            && matches!(next, Z80MicroState::FetchOpcode)
            && self.ei_delay != 0
        {
            self.ei_delay -= 1;
        }
        self.micro_state = next;
        taken
    }

    fn step_t_states(&self, state: Z80MicroState) -> u8 {
        match state {
            Z80MicroState::FetchOpcode
            | Z80MicroState::FetchCb
            | Z80MicroState::FetchDd
            | Z80MicroState::FetchFd
            | Z80MicroState::FetchEd
            | Z80MicroState::IntAck
            | Z80MicroState::InANRead(_)
            | Z80MicroState::OutNAWrite(_)
            | Z80MicroState::EdInCRead(_, _)
            | Z80MicroState::EdOutCWrite(_, _)
            | Z80MicroState::EdIniAck(_)
            | Z80MicroState::EdIndAck(_)
            | Z80MicroState::EdInirAck(_)
            | Z80MicroState::EdIndrAck(_)
            | Z80MicroState::EdOutiAck(_, _)
            | Z80MicroState::EdOutdAck(_, _)
            | Z80MicroState::EdOtirAck(_, _)
            | Z80MicroState::EdOtdrAck(_, _) => 4,

            Z80MicroState::FetchXyCbDisp(_)
            | Z80MicroState::FetchXyCbOp(_, _)
            | Z80MicroState::LdRRHlRead(_, _)
            | Z80MicroState::LdRRHlWrite(_, _)
            | Z80MicroState::LdRRXyDispRead(_, _)
            | Z80MicroState::LdRRXyRead(_, _)
            | Z80MicroState::LdRRXyDispWrite(_, _)
            | Z80MicroState::LdRRXyWrite(_, _)
            | Z80MicroState::LdRImm(_)
            | Z80MicroState::LdRImmHlVal(_)
            | Z80MicroState::LdRImmXyDisp(_)
            | Z80MicroState::LdRImmXyVal(_)
            | Z80MicroState::LdRp16ImmLo(_)
            | Z80MicroState::LdRp16ImmHi(_, _)
            | Z80MicroState::LdNnIndHlLo(_, _)
            | Z80MicroState::LdNnIndHlHi(_, _, _)
            | Z80MicroState::LdNnIndHlWrite1(_, _)
            | Z80MicroState::LdNnIndHlWrite2(_, _, _)
            | Z80MicroState::LdNnIndHlRead1(_, _)
            | Z80MicroState::LdNnIndHlRead2(_, _, _)
            | Z80MicroState::LdNnIndALo
            | Z80MicroState::LdNnIndAHi(_)
            | Z80MicroState::LdNnIndAWrite(_)
            | Z80MicroState::LdANnIndLo
            | Z80MicroState::LdANnIndHi(_)
            | Z80MicroState::LdANnIndRead(_)
            | Z80MicroState::IncRHlRead(_)
            | Z80MicroState::IncRHlWrite(_, _)
            | Z80MicroState::IncRXyDisp(_, _)
            | Z80MicroState::IncRXyRead(_, _)
            | Z80MicroState::IncRXyWrite(_, _, _)
            | Z80MicroState::AluAHlRead(_, _)
            | Z80MicroState::AluAXyDisp(_, _)
            | Z80MicroState::AluAXyRead(_, _)
            | Z80MicroState::AddAImm
            | Z80MicroState::AdcAImm
            | Z80MicroState::SubImm
            | Z80MicroState::SbcAImm
            | Z80MicroState::AndImm
            | Z80MicroState::XorImm
            | Z80MicroState::OrImm
            | Z80MicroState::CpImm
            | Z80MicroState::JrFetch(_)
            | Z80MicroState::DjnzFetch
            | Z80MicroState::JpNnLo
            | Z80MicroState::JpNnHi(_)
            | Z80MicroState::JpCcNnLo(_)
            | Z80MicroState::JpCcNnHi(_, _)
            | Z80MicroState::CallNnLo
            | Z80MicroState::CallNnHi(_)
            | Z80MicroState::CallPushHi(_)
            | Z80MicroState::CallPushLo(_, _)
            | Z80MicroState::CallCcNnLo(_)
            | Z80MicroState::CallCcNnHi(_, _)
            | Z80MicroState::RetLo
            | Z80MicroState::RetHi(_)
            | Z80MicroState::RetCcPop(_)
            | Z80MicroState::RstPushHi(_)
            | Z80MicroState::RstPushLo(_, _)
            | Z80MicroState::PushHi(_, _)
            | Z80MicroState::PushLo(_)
            | Z80MicroState::PopLo(_)
            | Z80MicroState::PopHi(_, _)
            | Z80MicroState::ExSpHlRead1(_)
            | Z80MicroState::ExSpHlRead2(_, _)
            | Z80MicroState::ExSpHlWrite1(_, _, _, _)
            | Z80MicroState::ExSpHlWrite2(_, _, _)
            | Z80MicroState::NmiPush1(_)
            | Z80MicroState::NmiPush2(_, _)
            | Z80MicroState::IntPush1(_)
            | Z80MicroState::IntPush2(_, _)
            | Z80MicroState::IntVectorLo(_)
            | Z80MicroState::IntVectorHi(_, _)
            | Z80MicroState::CbShiftHlRead(_, _)
            | Z80MicroState::CbShiftHlWrite(_, _, _)
            | Z80MicroState::CbBitHlRead(_, _)
            | Z80MicroState::CbSetHlRead(_, _)
            | Z80MicroState::CbSetHlWrite(_, _)
            | Z80MicroState::CbResHlRead(_, _)
            | Z80MicroState::CbResHlWrite(_, _)
            | Z80MicroState::XyCbShiftRead(_, _)
            | Z80MicroState::XyCbShiftWrite(_, _, _)
            | Z80MicroState::XyCbBitRead(_, _)
            | Z80MicroState::XyCbSetRead(_, _)
            | Z80MicroState::XyCbSetWrite(_, _)
            | Z80MicroState::XyCbResRead(_, _)
            | Z80MicroState::XyCbResWrite(_, _)
            | Z80MicroState::EdRetNLo
            | Z80MicroState::EdRetNHi(_)
            | Z80MicroState::EdRetILo
            | Z80MicroState::EdRetIHi(_)
            | Z80MicroState::EdRldRead(_)
            | Z80MicroState::EdRldWrite(_, _, _)
            | Z80MicroState::EdRrdRead(_)
            | Z80MicroState::EdRrdWrite(_, _, _)
            | Z80MicroState::EdLdNnRp16Lo(_, _)
            | Z80MicroState::EdLdNnRp16Hi(_, _, _)
            | Z80MicroState::EdLdNnRp16Rw1(_, _, _)
            | Z80MicroState::EdLdNnRp16Rw2(_, _, _, _)
            | Z80MicroState::EdLdiRead(_)
            | Z80MicroState::EdLdiWrite(_, _)
            | Z80MicroState::EdLddRead(_)
            | Z80MicroState::EdLddWrite(_, _)
            | Z80MicroState::EdLdirRead(_)
            | Z80MicroState::EdLdirWrite(_, _)
            | Z80MicroState::EdLddrRead(_)
            | Z80MicroState::EdLddrWrite(_, _)
            | Z80MicroState::EdCpiRead(_)
            | Z80MicroState::EdCpdRead(_)
            | Z80MicroState::EdCpirRead(_)
            | Z80MicroState::EdCpdrRead(_)
            | Z80MicroState::EdIniWrite(_, _)
            | Z80MicroState::EdIndWrite(_, _)
            | Z80MicroState::EdInirWrite(_, _)
            | Z80MicroState::EdIndrWrite(_, _)
            | Z80MicroState::EdOutiRead(_)
            | Z80MicroState::EdOutdRead(_)
            | Z80MicroState::EdOtirRead(_)
            | Z80MicroState::EdOtdrRead(_) => 3,

            Z80MicroState::JrJump(_)
            | Z80MicroState::DjnzJump(_)
            | Z80MicroState::CallFinish(_, _)
            | Z80MicroState::AddHlRpWait(_, _)
            | Z80MicroState::EdSbcHlWait(_)
            | Z80MicroState::EdAdcHlWait(_)
            | Z80MicroState::EdCpiWait
            | Z80MicroState::EdCpdWait
            | Z80MicroState::EdCpirWait
            | Z80MicroState::EdCpdrWait
            | Z80MicroState::EdLdirLoop
            | Z80MicroState::EdLddrLoop
            | Z80MicroState::EdInirLoop
            | Z80MicroState::EdIndrLoop
            | Z80MicroState::EdOtirLoop
            | Z80MicroState::EdOtdrLoop => 5,

            _ => 0,
        }
    }

    fn step_state(&mut self, state: Z80MicroState, bus: &mut impl Z80Bus) -> Z80MicroState {
        match state {
            // ----------------------------------------------------------------
            // Opcode fetch
            // ----------------------------------------------------------------
            Z80MicroState::FetchOpcode => {
                if self.halted {
                    // HALT repeatedly performs opcode fetch timing without advancing R.
                    return Z80MicroState::FetchOpcode;
                }
                let op = bus.read(self.pc);
                self.pc = self.pc.wrapping_add(1);
                self.r = self.r.wrapping_add(1);
                let prefix = self.prefix;
                self.prefix = Prefix::None;
                decode::decode_main(op, prefix)
            }

            Z80MicroState::FetchCb => {
                let op = self.fetch_byte(bus);
                decode::decode_cb(op)
            }

            Z80MicroState::FetchDd => {
                self.prefix = Prefix::DD;
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::FetchFd => {
                self.prefix = Prefix::FD;
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::FetchEd => {
                let op = self.fetch_byte(bus);
                decode::decode_ed(op)
            }

            Z80MicroState::FetchXyCbDisp(prefix) => {
                let d = self.fetch_byte(bus) as i8;
                Z80MicroState::FetchXyCbOp(prefix, d)
            }

            Z80MicroState::FetchXyCbOp(prefix, d) => {
                let op = self.fetch_byte(bus);
                decode::decode_xycb(op, prefix, d)
            }

            // ----------------------------------------------------------------
            // Misc
            // ----------------------------------------------------------------
            Z80MicroState::Nop => Z80MicroState::FetchOpcode,

            Z80MicroState::Halt => {
                self.halted = true;
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::Di => {
                self.iff1 = false;
                self.iff2 = false;
                self.ei_delay = 0;
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::Ei => {
                // EI enables IFF immediately but maskable interrupt acceptance is
                // deferred until the following instruction completes.
                self.iff1 = true;
                self.iff2 = true;
                self.ei_delay = 2;
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::ExAfAf => {
                core::mem::swap(&mut self.a, &mut self.a_);
                core::mem::swap(&mut self.f, &mut self.f_);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::Exx => {
                core::mem::swap(&mut self.b, &mut self.b_);
                core::mem::swap(&mut self.c, &mut self.c_);
                core::mem::swap(&mut self.d, &mut self.d_);
                core::mem::swap(&mut self.e, &mut self.e_);
                core::mem::swap(&mut self.h, &mut self.h_);
                core::mem::swap(&mut self.l, &mut self.l_);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::Daa => {
                self.a = ops::daa(self.a, &mut self.f);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::Cpl => {
                self.a = !self.a;
                self.f |= flags::H | flags::N;
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::Scf => {
                self.f &= !(flags::H | flags::N);
                self.f |= flags::C;
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::Ccf => {
                let old_c = self.f & flags::C;
                self.f &= !(flags::H | flags::N | flags::C);
                if old_c != 0 {
                    self.f |= flags::H;
                } else {
                    self.f |= flags::C;
                }
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::Rlca => {
                self.a = ops::rlca(self.a, &mut self.f);
                Z80MicroState::FetchOpcode
            }
            Z80MicroState::Rrca => {
                self.a = ops::rrca(self.a, &mut self.f);
                Z80MicroState::FetchOpcode
            }
            Z80MicroState::Rla => {
                self.a = ops::rla(self.a, &mut self.f);
                Z80MicroState::FetchOpcode
            }
            Z80MicroState::Rra => {
                self.a = ops::rra(self.a, &mut self.f);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // LD r, r'
            // ----------------------------------------------------------------
            Z80MicroState::LdRR(dst, src) => {
                match (dst, src) {
                    (Register8::HLInd, _) => {
                        // Write to (HL) — need extra cycle
                        let val = self.r8_read(src);
                        let addr = self.hl_addr();
                        Z80MicroState::LdRRHlWrite(val, addr)
                    }
                    (_, Register8::HLInd) => {
                        // Read from (HL) — need extra cycle
                        let addr = self.hl_addr();
                        Z80MicroState::LdRRHlRead(dst, addr)
                    }
                    _ => {
                        let val = self.r8_read(src);
                        self.r8_write(dst, val);
                        Z80MicroState::FetchOpcode
                    }
                }
            }

            Z80MicroState::LdRRHlRead(dst, addr) => {
                let val = bus.read(addr);
                self.r8_write(dst, val);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::LdRRHlWrite(val, addr) => {
                bus.write(addr, val);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::LdRRXyDispRead(dst, prefix) => {
                let d = self.fetch_byte(bus) as i8;
                let addr = self.xy_addr(prefix, d);
                Z80MicroState::LdRRXyRead(dst, addr)
            }

            Z80MicroState::LdRRXyRead(dst, addr) => {
                let val = bus.read(addr);
                self.r8_write(dst, val);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::LdRRXyDispWrite(src, prefix) => {
                let d = self.fetch_byte(bus) as i8;
                let addr = self.xy_addr(prefix, d);
                let val = self.r8_read(src);
                Z80MicroState::LdRRXyWrite(val, addr)
            }

            Z80MicroState::LdRRXyWrite(val, addr) => {
                bus.write(addr, val);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // LD r, n
            // ----------------------------------------------------------------
            Z80MicroState::LdRImm(dst) => {
                let n = self.fetch_byte(bus);
                match dst {
                    Register8::HLInd => Z80MicroState::LdRImmHlVal(n),
                    _ => {
                        self.r8_write(dst, n);
                        Z80MicroState::FetchOpcode
                    }
                }
            }

            Z80MicroState::LdRImmHlVal(n) => {
                let addr = self.hl_addr();
                bus.write(addr, n);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::LdRImmXyDisp(prefix) => {
                let d = self.fetch_byte(bus) as i8;
                let addr = self.xy_addr(prefix, d);
                Z80MicroState::LdRImmXyVal(addr)
            }

            Z80MicroState::LdRImmXyVal(addr) => {
                let n = self.fetch_byte(bus);
                bus.write(addr, n);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // LD rp, nn
            // ----------------------------------------------------------------
            Z80MicroState::LdRp16ImmLo(rp) => {
                let lo = self.fetch_byte(bus);
                Z80MicroState::LdRp16ImmHi(rp, lo)
            }

            Z80MicroState::LdRp16ImmHi(rp, lo) => {
                let hi = self.fetch_byte(bus);
                self.rp_write(rp, u16::from_le_bytes([lo, hi]));
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // LD (BC/DE), A  /  LD A, (BC/DE)
            // ----------------------------------------------------------------
            Z80MicroState::LdBcIndA => {
                bus.write(self.bc(), self.a);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::LdDeIndA => {
                bus.write(self.de(), self.a);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::LdABcInd => {
                self.a = bus.read(self.bc());
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::LdADeInd => {
                self.a = bus.read(self.de());
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // LD (nn), HL  /  LD HL, (nn)  — also IX/IY variants
            // ----------------------------------------------------------------
            Z80MicroState::LdNnIndHlLo(load, rp) => {
                let lo = self.fetch_byte(bus);
                Z80MicroState::LdNnIndHlHi(load, rp, lo)
            }

            Z80MicroState::LdNnIndHlHi(load, rp, lo) => {
                let hi = self.fetch_byte(bus);
                let addr = u16::from_le_bytes([lo, hi]);
                if load {
                    Z80MicroState::LdNnIndHlRead1(addr, rp)
                } else {
                    Z80MicroState::LdNnIndHlWrite1(addr, rp)
                }
            }

            Z80MicroState::LdNnIndHlWrite1(addr, rp) => {
                let val = self.rp_read(rp);
                bus.write(addr, val as u8);
                Z80MicroState::LdNnIndHlWrite2(addr.wrapping_add(1), rp, (val >> 8) as u8)
            }

            Z80MicroState::LdNnIndHlWrite2(addr, _rp, hi) => {
                bus.write(addr, hi);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::LdNnIndHlRead1(addr, rp) => {
                let lo = bus.read(addr);
                Z80MicroState::LdNnIndHlRead2(addr.wrapping_add(1), rp, lo)
            }

            Z80MicroState::LdNnIndHlRead2(addr, rp, lo) => {
                let hi = bus.read(addr);
                self.rp_write(rp, u16::from_le_bytes([lo, hi]));
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // LD (nn), A  /  LD A, (nn)
            // ----------------------------------------------------------------
            Z80MicroState::LdNnIndALo => {
                let lo = self.fetch_byte(bus);
                Z80MicroState::LdNnIndAHi(lo)
            }

            Z80MicroState::LdNnIndAHi(lo) => {
                let hi = self.fetch_byte(bus);
                let addr = u16::from_le_bytes([lo, hi]);
                Z80MicroState::LdNnIndAWrite(addr)
            }

            Z80MicroState::LdNnIndAWrite(addr) => {
                bus.write(addr, self.a);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::LdANnIndLo => {
                let lo = self.fetch_byte(bus);
                Z80MicroState::LdANnIndHi(lo)
            }

            Z80MicroState::LdANnIndHi(lo) => {
                let hi = self.fetch_byte(bus);
                let addr = u16::from_le_bytes([lo, hi]);
                Z80MicroState::LdANnIndRead(addr)
            }

            Z80MicroState::LdANnIndRead(addr) => {
                self.a = bus.read(addr);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // LD SP, HL/IX/IY
            // ----------------------------------------------------------------
            Z80MicroState::LdSpHl(prefix) => {
                let rp = self.hl_reg_for_prefix(prefix);
                self.sp = self.rp_read(rp);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // INC / DEC r
            // ----------------------------------------------------------------
            Z80MicroState::IncR(r) => match r {
                Register8::HLInd => {
                    let addr = self.hl_addr();
                    Z80MicroState::IncRHlRead(addr)
                }
                _ => {
                    let v = self.r8_read(r);
                    let result = ops::inc8(v, &mut self.f);
                    self.r8_write(r, result);
                    Z80MicroState::FetchOpcode
                }
            },

            Z80MicroState::IncRHlRead(addr) => {
                let v = bus.read(addr);
                Z80MicroState::IncRHlWrite(v, addr)
            }

            Z80MicroState::IncRHlWrite(v, addr) => {
                let result = ops::inc8(v, &mut self.f);
                bus.write(addr, result);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::IncRXyDisp(prefix, dec) => {
                let d = self.fetch_byte(bus) as i8;
                let addr = self.xy_addr(prefix, d);
                Z80MicroState::IncRXyRead(addr, dec)
            }

            Z80MicroState::IncRXyRead(addr, dec) => {
                let v = bus.read(addr);
                Z80MicroState::IncRXyWrite(v, addr, dec)
            }

            Z80MicroState::IncRXyWrite(v, addr, dec) => {
                let result = if dec {
                    ops::dec8(v, &mut self.f)
                } else {
                    ops::inc8(v, &mut self.f)
                };
                bus.write(addr, result);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::DecR(r) => match r {
                Register8::HLInd => {
                    let addr = self.hl_addr();
                    let v = bus.read(addr);
                    let result = ops::dec8(v, &mut self.f);
                    bus.write(addr, result);
                    Z80MicroState::FetchOpcode
                }
                _ => {
                    let v = self.r8_read(r);
                    let result = ops::dec8(v, &mut self.f);
                    self.r8_write(r, result);
                    Z80MicroState::FetchOpcode
                }
            },

            // ----------------------------------------------------------------
            // INC / DEC rp
            // ----------------------------------------------------------------
            Z80MicroState::IncRp(rp) => {
                let v = self.rp_read(rp).wrapping_add(1);
                self.rp_write(rp, v);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::DecRp(rp) => {
                let v = self.rp_read(rp).wrapping_sub(1);
                self.rp_write(rp, v);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // ADD HL, rp
            // ----------------------------------------------------------------
            Z80MicroState::AddHlRp(target, rp) => Z80MicroState::AddHlRpWait(target, rp),

            Z80MicroState::AddHlRpWait(target, rp) => {
                let lhs = self.rp_read(target);
                let val = self.rp_read(rp);
                let result = ops::add16(lhs, val, &mut self.f);
                self.rp_write(target, result);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // ALU A, r
            // ----------------------------------------------------------------
            Z80MicroState::AddAR(r) => self.alu_r(AluOp::AddA, r, bus),
            Z80MicroState::AdcAR(r) => self.alu_r(AluOp::AdcA, r, bus),
            Z80MicroState::SubR(r) => self.alu_r(AluOp::Sub, r, bus),
            Z80MicroState::SbcAR(r) => self.alu_r(AluOp::SbcA, r, bus),
            Z80MicroState::AndR(r) => self.alu_r(AluOp::And, r, bus),
            Z80MicroState::XorR(r) => self.alu_r(AluOp::Xor, r, bus),
            Z80MicroState::OrR(r) => self.alu_r(AluOp::Or, r, bus),
            Z80MicroState::CpR(r) => self.alu_r(AluOp::Cp, r, bus),

            Z80MicroState::AluAHlRead(op, addr) => {
                let val = bus.read(addr);
                self.alu_op(op, val);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::AluAXyDisp(op, prefix) => {
                let d = self.fetch_byte(bus) as i8;
                let addr = self.xy_addr(prefix, d);
                Z80MicroState::AluAXyRead(op, addr)
            }

            Z80MicroState::AluAXyRead(op, addr) => {
                let val = bus.read(addr);
                self.alu_op(op, val);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // ALU A, n
            // ----------------------------------------------------------------
            Z80MicroState::AddAImm => {
                let n = self.fetch_byte(bus);
                self.alu_op(AluOp::AddA, n);
                Z80MicroState::FetchOpcode
            }
            Z80MicroState::AdcAImm => {
                let n = self.fetch_byte(bus);
                self.alu_op(AluOp::AdcA, n);
                Z80MicroState::FetchOpcode
            }
            Z80MicroState::SubImm => {
                let n = self.fetch_byte(bus);
                self.alu_op(AluOp::Sub, n);
                Z80MicroState::FetchOpcode
            }
            Z80MicroState::SbcAImm => {
                let n = self.fetch_byte(bus);
                self.alu_op(AluOp::SbcA, n);
                Z80MicroState::FetchOpcode
            }
            Z80MicroState::AndImm => {
                let n = self.fetch_byte(bus);
                self.alu_op(AluOp::And, n);
                Z80MicroState::FetchOpcode
            }
            Z80MicroState::XorImm => {
                let n = self.fetch_byte(bus);
                self.alu_op(AluOp::Xor, n);
                Z80MicroState::FetchOpcode
            }
            Z80MicroState::OrImm => {
                let n = self.fetch_byte(bus);
                self.alu_op(AluOp::Or, n);
                Z80MicroState::FetchOpcode
            }
            Z80MicroState::CpImm => {
                let n = self.fetch_byte(bus);
                self.alu_op(AluOp::Cp, n);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // Branches — JR
            // ----------------------------------------------------------------
            Z80MicroState::JrFetch(cc) => {
                let offset = self.fetch_byte(bus) as i8;
                if self.test_cc(cc) {
                    Z80MicroState::JrJump(offset)
                } else {
                    Z80MicroState::FetchOpcode
                }
            }

            Z80MicroState::JrJump(offset) => {
                self.pc = self.pc.wrapping_add(offset as u16);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // DJNZ
            // ----------------------------------------------------------------
            Z80MicroState::DjnzFetch => {
                let offset = self.fetch_byte(bus) as i8;
                self.b = self.b.wrapping_sub(1);
                if self.b != 0 {
                    Z80MicroState::DjnzJump(offset)
                } else {
                    Z80MicroState::FetchOpcode
                }
            }

            Z80MicroState::DjnzJump(offset) => {
                self.pc = self.pc.wrapping_add(offset as u16);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // JP nn
            // ----------------------------------------------------------------
            Z80MicroState::JpNnLo => {
                let lo = self.fetch_byte(bus);
                Z80MicroState::JpNnHi(lo)
            }

            Z80MicroState::JpNnHi(lo) => {
                let hi = self.fetch_byte(bus);
                self.pc = u16::from_le_bytes([lo, hi]);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // JP cc, nn
            // ----------------------------------------------------------------
            Z80MicroState::JpCcNnLo(cc) => {
                let lo = self.fetch_byte(bus);
                Z80MicroState::JpCcNnHi(cc, lo)
            }

            Z80MicroState::JpCcNnHi(cc, lo) => {
                let hi = self.fetch_byte(bus);
                if self.test_cc(cc) {
                    self.pc = u16::from_le_bytes([lo, hi]);
                }
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // JP (HL) / JP (IX) / JP (IY)
            // ----------------------------------------------------------------
            Z80MicroState::JpHl(prefix) => {
                let rp = self.hl_reg_for_prefix(prefix);
                self.pc = self.rp_read(rp);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // CALL nn
            // ----------------------------------------------------------------
            Z80MicroState::CallNnLo => {
                let lo = self.fetch_byte(bus);
                Z80MicroState::CallNnHi(lo)
            }

            Z80MicroState::CallNnHi(lo) => {
                let hi = self.fetch_byte(bus);
                let target = u16::from_le_bytes([lo, hi]);
                Z80MicroState::CallPushHi(target)
            }

            Z80MicroState::CallPushHi(target) => {
                let pc_hi = (self.pc >> 8) as u8;
                Z80MicroState::CallPushLo(target, pc_hi)
            }

            Z80MicroState::CallPushLo(target, pc_hi) => {
                let pc_lo = self.pc as u8;
                self.push_byte(bus, pc_hi);
                Z80MicroState::CallFinish(target, pc_lo)
            }

            Z80MicroState::CallFinish(target, pc_lo) => {
                self.push_byte(bus, pc_lo);
                self.pc = target;
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // CALL cc, nn
            // ----------------------------------------------------------------
            Z80MicroState::CallCcNnLo(cc) => {
                let lo = self.fetch_byte(bus);
                Z80MicroState::CallCcNnHi(cc, lo)
            }

            Z80MicroState::CallCcNnHi(cc, lo) => {
                let hi = self.fetch_byte(bus);
                let target = u16::from_le_bytes([lo, hi]);
                if self.test_cc(cc) {
                    Z80MicroState::CallPushHi(target)
                } else {
                    Z80MicroState::FetchOpcode
                }
            }

            // ----------------------------------------------------------------
            // RET
            // ----------------------------------------------------------------
            Z80MicroState::Ret => Z80MicroState::RetLo,

            Z80MicroState::RetLo => {
                let lo = self.pop_byte(bus);
                Z80MicroState::RetHi(lo)
            }

            Z80MicroState::RetHi(lo) => {
                let hi = self.pop_byte(bus);
                self.pc = u16::from_le_bytes([lo, hi]);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // RET cc
            // ----------------------------------------------------------------
            Z80MicroState::RetCc(cc) => {
                if self.test_cc(cc) {
                    Z80MicroState::RetCcPop(cc)
                } else {
                    Z80MicroState::FetchOpcode
                }
            }

            Z80MicroState::RetCcPop(_) => {
                // Extra cycle, then do actual pop
                Z80MicroState::RetLo
            }

            // ----------------------------------------------------------------
            // RST p
            // ----------------------------------------------------------------
            Z80MicroState::Rst(p) => Z80MicroState::RstPushHi(p),

            Z80MicroState::RstPushHi(p) => {
                let pc_hi = (self.pc >> 8) as u8;
                let pc_lo = self.pc as u8;
                self.push_byte(bus, pc_hi);
                Z80MicroState::RstPushLo(p, pc_lo)
            }

            Z80MicroState::RstPushLo(p, pc_lo) => {
                self.push_byte(bus, pc_lo);
                self.pc = p as u16;
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // PUSH / POP
            // ----------------------------------------------------------------
            Z80MicroState::PushRp(rp) => {
                let val = self.rp_read(rp);
                let hi = (val >> 8) as u8;
                let lo = val as u8;
                Z80MicroState::PushHi(hi, lo)
            }

            Z80MicroState::PushHi(hi, lo) => {
                self.push_byte(bus, hi);
                Z80MicroState::PushLo(lo)
            }

            Z80MicroState::PushLo(lo) => {
                self.push_byte(bus, lo);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::PopRp(rp) => Z80MicroState::PopLo(rp),

            Z80MicroState::PopLo(rp) => {
                let lo = self.pop_byte(bus);
                Z80MicroState::PopHi(rp, lo)
            }

            Z80MicroState::PopHi(rp, lo) => {
                let hi = self.pop_byte(bus);
                self.rp_write(rp, u16::from_le_bytes([lo, hi]));
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // EX (SP), HL/IX/IY
            // ----------------------------------------------------------------
            Z80MicroState::ExSpHlRead1(prefix) => {
                let lo = bus.read(self.sp);
                Z80MicroState::ExSpHlRead2(prefix, lo)
            }

            Z80MicroState::ExSpHlRead2(prefix, lo) => {
                let hi = bus.read(self.sp.wrapping_add(1));
                let rp = self.hl_reg_for_prefix(prefix);
                let hl_val = self.rp_read(rp);
                Z80MicroState::ExSpHlWrite1(prefix, hl_val, hi, lo)
            }

            Z80MicroState::ExSpHlWrite1(prefix, hl_val, hi, lo) => {
                let sp_val = u16::from_le_bytes([lo, hi]);
                let rp = self.hl_reg_for_prefix(prefix);
                self.rp_write(rp, sp_val);
                let hl_lo = hl_val as u8;
                let hl_hi = (hl_val >> 8) as u8;
                bus.write(self.sp, hl_lo);
                Z80MicroState::ExSpHlWrite2(prefix, hl_val, hl_hi)
            }

            Z80MicroState::ExSpHlWrite2(_prefix, hl_val, hl_hi) => {
                bus.write(self.sp.wrapping_add(1), hl_hi);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::ExSpHlFinal(_) => Z80MicroState::FetchOpcode,

            Z80MicroState::ExDeHl => {
                let de = self.de();
                let hl = self.hl();
                self.set_de(hl);
                self.set_hl(de);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // IN A, (n)  /  OUT (n), A
            // ----------------------------------------------------------------
            Z80MicroState::InAN => {
                let n = self.fetch_byte(bus);
                let port = (self.a as u16) << 8 | n as u16;
                Z80MicroState::InANRead(port)
            }

            Z80MicroState::InANRead(port) => {
                self.a = bus.io_read(port);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::OutNA => {
                let n = self.fetch_byte(bus);
                let port = (self.a as u16) << 8 | n as u16;
                Z80MicroState::OutNAWrite(port)
            }

            Z80MicroState::OutNAWrite(port) => {
                bus.io_write(port, self.a);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // ED: IN r, (C)  /  OUT (C), r
            // ----------------------------------------------------------------
            Z80MicroState::EdInC(r) => {
                let port = self.bc();
                Z80MicroState::EdInCRead(r, port)
            }

            Z80MicroState::EdInCRead(r, port) => {
                let val = bus.io_read(port);
                if r != Register8::HLInd {
                    self.r8_write(r, val);
                }
                // Set flags: S, Z, PV (parity), clear H, N
                self.f &= flags::C;
                self.f |= val & flags::S;
                if val == 0 {
                    self.f |= flags::Z;
                }
                if ops::parity(val) {
                    self.f |= flags::PV;
                }
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::EdOutC(r) => {
                let port = self.bc();
                let val = if r == Register8::HLInd {
                    0
                } else {
                    self.r8_read(r)
                };
                Z80MicroState::EdOutCWrite(port, val)
            }

            Z80MicroState::EdOutCWrite(port, val) => {
                bus.io_write(port, val);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // Interrupts
            // ----------------------------------------------------------------
            Z80MicroState::NmiPush1(pc) => {
                let hi = (pc >> 8) as u8;
                Z80MicroState::NmiPush2(pc, hi)
            }

            Z80MicroState::NmiPush2(pc, hi) => {
                self.push_byte(bus, hi);
                let lo = pc as u8;
                self.push_byte(bus, lo);
                Z80MicroState::NmiJump(pc)
            }

            Z80MicroState::NmiJump(_) => {
                self.pc = 0x0066;
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::IntAck => {
                let pc = self.pc;
                self.int_vec_byte = bus.int_vector_byte();
                Z80MicroState::IntPush1(pc)
            }

            Z80MicroState::IntPush1(pc) => {
                let hi = (pc >> 8) as u8;
                self.push_byte(bus, hi);
                Z80MicroState::IntPush2(pc, hi)
            }

            Z80MicroState::IntPush2(pc, _) => {
                let lo = pc as u8;
                self.push_byte(bus, lo);
                match self.im {
                    1 => {
                        self.pc = 0x0038;
                        Z80MicroState::FetchOpcode
                    }
                    2 => Z80MicroState::IntVectorLo(self.int_vec_byte),
                    _ => {
                        // IM 0: execute RST 38 as default
                        self.pc = 0x0038;
                        Z80MicroState::FetchOpcode
                    }
                }
            }

            Z80MicroState::IntVectorLo(vec_byte) => {
                let addr = ((self.i as u16) << 8) | (vec_byte as u16);
                let lo = bus.read(addr);
                Z80MicroState::IntVectorHi(vec_byte, lo)
            }

            Z80MicroState::IntVectorHi(vec_byte, lo) => {
                let addr = (((self.i as u16) << 8) | (vec_byte as u16)).wrapping_add(1);
                let hi = bus.read(addr);
                self.pc = u16::from_le_bytes([lo, hi]);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // CB: shift/rotate on register
            // ----------------------------------------------------------------
            Z80MicroState::CbShift(op, r) => match r {
                Register8::HLInd => {
                    let addr = self.hl_addr();
                    Z80MicroState::CbShiftHlRead(op, addr)
                }
                _ => {
                    let v = self.r8_read(r);
                    let result = self.apply_shift(op, v);
                    self.r8_write(r, result);
                    Z80MicroState::FetchOpcode
                }
            },

            Z80MicroState::CbShiftHlRead(op, addr) => {
                let v = bus.read(addr);
                Z80MicroState::CbShiftHlWrite(op, v, addr)
            }

            Z80MicroState::CbShiftHlWrite(op, v, addr) => {
                let result = self.apply_shift(op, v);
                bus.write(addr, result);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::CbBit(bit, r) => match r {
                Register8::HLInd => {
                    let addr = self.hl_addr();
                    Z80MicroState::CbBitHlRead(bit, addr)
                }
                _ => {
                    let v = self.r8_read(r);
                    ops::bit(bit, v, &mut self.f);
                    Z80MicroState::FetchOpcode
                }
            },

            Z80MicroState::CbBitHlRead(bit, addr) => {
                let v = bus.read(addr);
                ops::bit(bit, v, &mut self.f);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::CbSet(bit, r) => match r {
                Register8::HLInd => {
                    let addr = self.hl_addr();
                    Z80MicroState::CbSetHlRead(bit, addr)
                }
                _ => {
                    let v = self.r8_read(r);
                    self.r8_write(r, ops::set_bit(bit, v));
                    Z80MicroState::FetchOpcode
                }
            },

            Z80MicroState::CbSetHlRead(bit, addr) => {
                let v = bus.read(addr);
                Z80MicroState::CbSetHlWrite(ops::set_bit(bit, v), addr)
            }

            Z80MicroState::CbSetHlWrite(v, addr) => {
                bus.write(addr, v);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::CbRes(bit, r) => match r {
                Register8::HLInd => {
                    let addr = self.hl_addr();
                    Z80MicroState::CbResHlRead(bit, addr)
                }
                _ => {
                    let v = self.r8_read(r);
                    self.r8_write(r, ops::res_bit(bit, v));
                    Z80MicroState::FetchOpcode
                }
            },

            Z80MicroState::CbResHlRead(bit, addr) => {
                let v = bus.read(addr);
                Z80MicroState::CbResHlWrite(ops::res_bit(bit, v), addr)
            }

            Z80MicroState::CbResHlWrite(v, addr) => {
                bus.write(addr, v);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // DD/FD CB: shift/BIT/SET/RES on (IX+d)/(IY+d)
            // ----------------------------------------------------------------
            Z80MicroState::XyCbShift(op, prefix, d) => {
                let addr = self.xy_addr(prefix, d);
                Z80MicroState::XyCbShiftRead(op, addr)
            }

            Z80MicroState::XyCbShiftRead(op, addr) => {
                let v = bus.read(addr);
                Z80MicroState::XyCbShiftWrite(op, v, addr)
            }

            Z80MicroState::XyCbShiftWrite(op, v, addr) => {
                let result = self.apply_shift(op, v);
                bus.write(addr, result);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::XyCbBit(bit, prefix, d) => {
                let addr = self.xy_addr(prefix, d);
                Z80MicroState::XyCbBitRead(bit, addr)
            }

            Z80MicroState::XyCbBitRead(bit, addr) => {
                let v = bus.read(addr);
                ops::bit(bit, v, &mut self.f);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::XyCbSet(bit, prefix, d) => {
                let addr = self.xy_addr(prefix, d);
                Z80MicroState::XyCbSetRead(bit, addr)
            }

            Z80MicroState::XyCbSetRead(bit, addr) => {
                let v = bus.read(addr);
                Z80MicroState::XyCbSetWrite(ops::set_bit(bit, v), addr)
            }

            Z80MicroState::XyCbSetWrite(v, addr) => {
                bus.write(addr, v);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::XyCbRes(bit, prefix, d) => {
                let addr = self.xy_addr(prefix, d);
                Z80MicroState::XyCbResRead(bit, addr)
            }

            Z80MicroState::XyCbResRead(bit, addr) => {
                let v = bus.read(addr);
                Z80MicroState::XyCbResWrite(ops::res_bit(bit, v), addr)
            }

            Z80MicroState::XyCbResWrite(v, addr) => {
                bus.write(addr, v);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // ED-prefix misc
            // ----------------------------------------------------------------
            Z80MicroState::EdNop => Z80MicroState::FetchOpcode,

            Z80MicroState::EdNeg => {
                self.a = ops::sub8(0, self.a, &mut self.f);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::EdIm(mode) => {
                self.im = mode;
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::EdLdIA => {
                self.i = self.a;
                Z80MicroState::FetchOpcode
            }
            Z80MicroState::EdLdRA => {
                self.r = self.a;
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::EdLdAI => {
                self.a = self.i;
                self.f &= flags::C;
                self.f |= self.a & flags::S;
                if self.a == 0 {
                    self.f |= flags::Z;
                }
                if self.iff2 {
                    self.f |= flags::PV;
                }
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::EdLdAR => {
                self.a = self.r;
                self.f &= flags::C;
                self.f |= self.a & flags::S;
                if self.a == 0 {
                    self.f |= flags::Z;
                }
                if self.iff2 {
                    self.f |= flags::PV;
                }
                Z80MicroState::FetchOpcode
            }

            // RETN: pop PC, restore IFF1 from IFF2
            Z80MicroState::EdRetN => Z80MicroState::EdRetNLo,
            Z80MicroState::EdRetNLo => {
                let lo = self.pop_byte(bus);
                Z80MicroState::EdRetNHi(lo)
            }
            Z80MicroState::EdRetNHi(lo) => {
                let hi = self.pop_byte(bus);
                self.pc = u16::from_le_bytes([lo, hi]);
                self.iff1 = self.iff2;
                self.retn_seen = true;
                Z80MicroState::FetchOpcode
            }

            // RETI: same as RETN for our purposes
            Z80MicroState::EdRetI => Z80MicroState::EdRetILo,
            Z80MicroState::EdRetILo => {
                let lo = self.pop_byte(bus);
                Z80MicroState::EdRetIHi(lo)
            }
            Z80MicroState::EdRetIHi(lo) => {
                let hi = self.pop_byte(bus);
                self.pc = u16::from_le_bytes([lo, hi]);
                self.iff1 = self.iff2;
                Z80MicroState::FetchOpcode
            }

            // RLD / RRD
            Z80MicroState::EdRld => {
                let addr = self.hl();
                Z80MicroState::EdRldRead(addr)
            }
            Z80MicroState::EdRldRead(addr) => {
                let mem = bus.read(addr);
                Z80MicroState::EdRldWrite(addr, mem, 0)
            }
            Z80MicroState::EdRldWrite(addr, mem, _) => {
                let (new_a, new_mem) = ops::rld(self.a, mem, &mut self.f);
                self.a = new_a;
                bus.write(addr, new_mem);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::EdRrd => {
                let addr = self.hl();
                Z80MicroState::EdRrdRead(addr)
            }
            Z80MicroState::EdRrdRead(addr) => {
                let mem = bus.read(addr);
                Z80MicroState::EdRrdWrite(addr, mem, 0)
            }
            Z80MicroState::EdRrdWrite(addr, mem, _) => {
                let (new_a, new_mem) = ops::rrd(self.a, mem, &mut self.f);
                self.a = new_a;
                bus.write(addr, new_mem);
                Z80MicroState::FetchOpcode
            }

            // SBC HL, rp
            Z80MicroState::EdSbcHl(rp) => Z80MicroState::EdSbcHlWait(rp),
            Z80MicroState::EdSbcHlWait(rp) => {
                let val = self.rp_read(rp);
                let result = ops::sbc16(self.hl(), val, &mut self.f);
                self.set_hl(result);
                Z80MicroState::FetchOpcode
            }

            // ADC HL, rp
            Z80MicroState::EdAdcHl(rp) => Z80MicroState::EdAdcHlWait(rp),
            Z80MicroState::EdAdcHlWait(rp) => {
                let val = self.rp_read(rp);
                let result = ops::adc16(self.hl(), val, &mut self.f);
                self.set_hl(result);
                Z80MicroState::FetchOpcode
            }

            // LD (nn), rp  /  LD rp, (nn)  — ED prefix 16-bit
            Z80MicroState::EdLdNnRp16Lo(rp, load) => {
                let lo = self.fetch_byte(bus);
                Z80MicroState::EdLdNnRp16Hi(rp, load, lo)
            }
            Z80MicroState::EdLdNnRp16Hi(rp, load, lo) => {
                let hi = self.fetch_byte(bus);
                let addr = u16::from_le_bytes([lo, hi]);
                Z80MicroState::EdLdNnRp16Rw1(rp, load, addr)
            }
            Z80MicroState::EdLdNnRp16Rw1(rp, load, addr) => {
                if load {
                    let lo = bus.read(addr);
                    Z80MicroState::EdLdNnRp16Rw2(rp, load, addr.wrapping_add(1), lo)
                } else {
                    let val = self.rp_read(rp);
                    bus.write(addr, val as u8);
                    Z80MicroState::EdLdNnRp16Rw2(rp, load, addr.wrapping_add(1), (val >> 8) as u8)
                }
            }
            Z80MicroState::EdLdNnRp16Rw2(rp, load, addr, byte) => {
                if load {
                    let hi = bus.read(addr);
                    self.rp_write(rp, u16::from_le_bytes([byte, hi]));
                } else {
                    bus.write(addr, byte);
                }
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // Block instructions — LDI / LDD / LDIR / LDDR
            // ----------------------------------------------------------------
            Z80MicroState::EdLdi => {
                let v = bus.read(self.hl());
                Z80MicroState::EdLdiRead(v)
            }
            Z80MicroState::EdLdiRead(v) => {
                bus.write(self.de(), v);
                Z80MicroState::EdLdiWrite(v, 0)
            }
            Z80MicroState::EdLdiWrite(v, _) => {
                self.set_hl(self.hl().wrapping_add(1));
                self.set_de(self.de().wrapping_add(1));
                let bc = self.bc().wrapping_sub(1);
                self.set_bc(bc);
                self.f &= !(flags::H | flags::N | flags::PV);
                if bc != 0 {
                    self.f |= flags::PV;
                }
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::EdLdd => {
                let v = bus.read(self.hl());
                Z80MicroState::EdLddRead(v)
            }
            Z80MicroState::EdLddRead(v) => {
                bus.write(self.de(), v);
                Z80MicroState::EdLddWrite(v, 0)
            }
            Z80MicroState::EdLddWrite(v, _) => {
                self.set_hl(self.hl().wrapping_sub(1));
                self.set_de(self.de().wrapping_sub(1));
                let bc = self.bc().wrapping_sub(1);
                self.set_bc(bc);
                self.f &= !(flags::H | flags::N | flags::PV);
                if bc != 0 {
                    self.f |= flags::PV;
                }
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::EdLdir => {
                let v = bus.read(self.hl());
                Z80MicroState::EdLdirRead(v)
            }
            Z80MicroState::EdLdirRead(v) => {
                bus.write(self.de(), v);
                Z80MicroState::EdLdirWrite(v, 0)
            }
            Z80MicroState::EdLdirWrite(v, _) => {
                self.set_hl(self.hl().wrapping_add(1));
                self.set_de(self.de().wrapping_add(1));
                let bc = self.bc().wrapping_sub(1);
                self.set_bc(bc);
                self.f &= !(flags::H | flags::N | flags::PV);
                if bc != 0 {
                    self.f |= flags::PV;
                    Z80MicroState::EdLdirLoop
                } else {
                    Z80MicroState::FetchOpcode
                }
            }
            Z80MicroState::EdLdirLoop => {
                // 2 extra cycles, then repeat
                self.pc = self.pc.wrapping_sub(2);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::EdLddr => {
                let v = bus.read(self.hl());
                Z80MicroState::EdLddrRead(v)
            }
            Z80MicroState::EdLddrRead(v) => {
                bus.write(self.de(), v);
                Z80MicroState::EdLddrWrite(v, 0)
            }
            Z80MicroState::EdLddrWrite(v, _) => {
                self.set_hl(self.hl().wrapping_sub(1));
                self.set_de(self.de().wrapping_sub(1));
                let bc = self.bc().wrapping_sub(1);
                self.set_bc(bc);
                self.f &= !(flags::H | flags::N | flags::PV);
                if bc != 0 {
                    self.f |= flags::PV;
                    Z80MicroState::EdLddrLoop
                } else {
                    Z80MicroState::FetchOpcode
                }
            }
            Z80MicroState::EdLddrLoop => {
                self.pc = self.pc.wrapping_sub(2);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // Block instructions — CPI / CPD / CPIR / CPDR
            // ----------------------------------------------------------------
            Z80MicroState::EdCpi => {
                let v = bus.read(self.hl());
                Z80MicroState::EdCpiRead(v)
            }
            Z80MicroState::EdCpiRead(v) => Z80MicroState::EdCpiWait,
            Z80MicroState::EdCpiWait => {
                // Reuse state by reading HL again (already incremented below — stub)
                let v = bus.read(self.hl()); // read before increment
                let result = self.a.wrapping_sub(v);
                self.set_hl(self.hl().wrapping_add(1));
                let bc = self.bc().wrapping_sub(1);
                self.set_bc(bc);
                let half = (self.a & 0x0F) < (v & 0x0F);
                self.f &= flags::C;
                self.f |= flags::N;
                self.f |= result & flags::S;
                if result == 0 {
                    self.f |= flags::Z;
                }
                if half {
                    self.f |= flags::H;
                }
                if bc != 0 {
                    self.f |= flags::PV;
                }
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::EdCpd => {
                let v = bus.read(self.hl());
                Z80MicroState::EdCpdRead(v)
            }
            Z80MicroState::EdCpdRead(_v) => Z80MicroState::EdCpdWait,
            Z80MicroState::EdCpdWait => {
                let v = bus.read(self.hl());
                let result = self.a.wrapping_sub(v);
                self.set_hl(self.hl().wrapping_sub(1));
                let bc = self.bc().wrapping_sub(1);
                self.set_bc(bc);
                let half = (self.a & 0x0F) < (v & 0x0F);
                self.f &= flags::C;
                self.f |= flags::N;
                self.f |= result & flags::S;
                if result == 0 {
                    self.f |= flags::Z;
                }
                if half {
                    self.f |= flags::H;
                }
                if bc != 0 {
                    self.f |= flags::PV;
                }
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::EdCpir => {
                let v = bus.read(self.hl());
                Z80MicroState::EdCpirRead(v)
            }
            Z80MicroState::EdCpirRead(_v) => Z80MicroState::EdCpirWait,
            Z80MicroState::EdCpirWait => {
                let v = bus.read(self.hl());
                let result = self.a.wrapping_sub(v);
                self.set_hl(self.hl().wrapping_add(1));
                let bc = self.bc().wrapping_sub(1);
                self.set_bc(bc);
                let half = (self.a & 0x0F) < (v & 0x0F);
                self.f &= flags::C;
                self.f |= flags::N;
                self.f |= result & flags::S;
                if result == 0 {
                    self.f |= flags::Z;
                }
                if half {
                    self.f |= flags::H;
                }
                if bc != 0 && result != 0 {
                    self.f |= flags::PV;
                    Z80MicroState::EdCpirLoop
                } else {
                    Z80MicroState::FetchOpcode
                }
            }
            Z80MicroState::EdCpirLoop => {
                self.pc = self.pc.wrapping_sub(2);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::EdCpdr => {
                let v = bus.read(self.hl());
                Z80MicroState::EdCpdrRead(v)
            }
            Z80MicroState::EdCpdrRead(_v) => Z80MicroState::EdCpdrWait,
            Z80MicroState::EdCpdrWait => {
                let v = bus.read(self.hl());
                let result = self.a.wrapping_sub(v);
                self.set_hl(self.hl().wrapping_sub(1));
                let bc = self.bc().wrapping_sub(1);
                self.set_bc(bc);
                let half = (self.a & 0x0F) < (v & 0x0F);
                self.f &= flags::C;
                self.f |= flags::N;
                self.f |= result & flags::S;
                if result == 0 {
                    self.f |= flags::Z;
                }
                if half {
                    self.f |= flags::H;
                }
                if bc != 0 && result != 0 {
                    self.f |= flags::PV;
                    Z80MicroState::EdCpdrLoop
                } else {
                    Z80MicroState::FetchOpcode
                }
            }
            Z80MicroState::EdCpdrLoop => {
                self.pc = self.pc.wrapping_sub(2);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // Block I/O — INI / IND / INIR / INDR
            // ----------------------------------------------------------------
            Z80MicroState::EdIni => {
                let port = self.bc();
                Z80MicroState::EdIniAck(self.b)
            }
            Z80MicroState::EdIniAck(b) => {
                let port = self.bc();
                let val = bus.io_read(port);
                Z80MicroState::EdIniWrite(b, val)
            }
            Z80MicroState::EdIniWrite(b, val) => {
                bus.write(self.hl(), val);
                self.set_hl(self.hl().wrapping_add(1));
                self.b = b.wrapping_sub(1);
                self.f = flags::N;
                if self.b == 0 {
                    self.f |= flags::Z;
                }
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::EdInd => Z80MicroState::EdIndAck(self.b),
            Z80MicroState::EdIndAck(b) => {
                let port = self.bc();
                let val = bus.io_read(port);
                Z80MicroState::EdIndWrite(b, val)
            }
            Z80MicroState::EdIndWrite(b, val) => {
                bus.write(self.hl(), val);
                self.set_hl(self.hl().wrapping_sub(1));
                self.b = b.wrapping_sub(1);
                self.f = flags::N;
                if self.b == 0 {
                    self.f |= flags::Z;
                }
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::EdInir => Z80MicroState::EdInirAck(self.b),
            Z80MicroState::EdInirAck(b) => {
                let val = bus.io_read(self.bc());
                Z80MicroState::EdInirWrite(b, val)
            }
            Z80MicroState::EdInirWrite(b, val) => {
                bus.write(self.hl(), val);
                self.set_hl(self.hl().wrapping_add(1));
                self.b = b.wrapping_sub(1);
                self.f = flags::N;
                if self.b == 0 {
                    self.f |= flags::Z;
                    Z80MicroState::FetchOpcode
                } else {
                    Z80MicroState::EdInirLoop
                }
            }
            Z80MicroState::EdInirLoop => {
                self.pc = self.pc.wrapping_sub(2);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::EdIndr => Z80MicroState::EdIndrAck(self.b),
            Z80MicroState::EdIndrAck(b) => {
                let val = bus.io_read(self.bc());
                Z80MicroState::EdIndrWrite(b, val)
            }
            Z80MicroState::EdIndrWrite(b, val) => {
                bus.write(self.hl(), val);
                self.set_hl(self.hl().wrapping_sub(1));
                self.b = b.wrapping_sub(1);
                self.f = flags::N;
                if self.b == 0 {
                    self.f |= flags::Z;
                    Z80MicroState::FetchOpcode
                } else {
                    Z80MicroState::EdIndrLoop
                }
            }
            Z80MicroState::EdIndrLoop => {
                self.pc = self.pc.wrapping_sub(2);
                Z80MicroState::FetchOpcode
            }

            // ----------------------------------------------------------------
            // Block I/O — OUTI / OUTD / OTIR / OTDR
            // ----------------------------------------------------------------
            Z80MicroState::EdOuti => {
                let val = bus.read(self.hl());
                Z80MicroState::EdOutiRead(val)
            }
            Z80MicroState::EdOutiRead(val) => Z80MicroState::EdOutiAck(self.b, val),
            Z80MicroState::EdOutiAck(b, val) => {
                bus.io_write(self.bc(), val);
                self.set_hl(self.hl().wrapping_add(1));
                self.b = b.wrapping_sub(1);
                self.f = flags::N;
                if self.b == 0 {
                    self.f |= flags::Z;
                }
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::EdOutd => {
                let val = bus.read(self.hl());
                Z80MicroState::EdOutdRead(val)
            }
            Z80MicroState::EdOutdRead(val) => Z80MicroState::EdOutdAck(self.b, val),
            Z80MicroState::EdOutdAck(b, val) => {
                bus.io_write(self.bc(), val);
                self.set_hl(self.hl().wrapping_sub(1));
                self.b = b.wrapping_sub(1);
                self.f = flags::N;
                if self.b == 0 {
                    self.f |= flags::Z;
                }
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::EdOtir => {
                let val = bus.read(self.hl());
                Z80MicroState::EdOtirRead(val)
            }
            Z80MicroState::EdOtirRead(val) => Z80MicroState::EdOtirAck(self.b, val),
            Z80MicroState::EdOtirAck(b, val) => {
                bus.io_write(self.bc(), val);
                self.set_hl(self.hl().wrapping_add(1));
                self.b = b.wrapping_sub(1);
                self.f = flags::N;
                if self.b == 0 {
                    self.f |= flags::Z;
                    Z80MicroState::FetchOpcode
                } else {
                    Z80MicroState::EdOtirLoop
                }
            }
            Z80MicroState::EdOtirLoop => {
                self.pc = self.pc.wrapping_sub(2);
                Z80MicroState::FetchOpcode
            }

            Z80MicroState::EdOtdr => {
                let val = bus.read(self.hl());
                Z80MicroState::EdOtdrRead(val)
            }
            Z80MicroState::EdOtdrRead(val) => Z80MicroState::EdOtdrAck(self.b, val),
            Z80MicroState::EdOtdrAck(b, val) => {
                bus.io_write(self.bc(), val);
                self.set_hl(self.hl().wrapping_sub(1));
                self.b = b.wrapping_sub(1);
                self.f = flags::N;
                if self.b == 0 {
                    self.f |= flags::Z;
                    Z80MicroState::FetchOpcode
                } else {
                    Z80MicroState::EdOtdrLoop
                }
            }
            Z80MicroState::EdOtdrLoop => {
                self.pc = self.pc.wrapping_sub(2);
                Z80MicroState::FetchOpcode
            }

            // Catch-all for states not yet reached in normal flow
            _ => Z80MicroState::FetchOpcode,
        }
    }

    // ── ALU helper that handles HLInd indirection ──

    fn alu_r(&mut self, op: AluOp, r: Register8, bus: &mut impl Z80Bus) -> Z80MicroState {
        match r {
            Register8::HLInd => {
                let addr = self.hl_addr();
                Z80MicroState::AluAHlRead(op, addr)
            }
            _ => {
                let val = self.r8_read(r);
                self.alu_op(op, val);
                Z80MicroState::FetchOpcode
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Z80, ops::flags};
    use crate::bus::{Bus, Z80Bus};

    struct TestBus {
        mem: [u8; 0x10000],
    }

    impl TestBus {
        fn new(program: &[u8]) -> Self {
            let mut mem = [0u8; 0x10000];
            mem[..program.len()].copy_from_slice(program);
            Self { mem }
        }
    }

    impl Bus for TestBus {
        fn read(&mut self, addr: u16) -> u8 {
            self.mem[addr as usize]
        }

        fn write(&mut self, addr: u16, val: u8) {
            self.mem[addr as usize] = val;
        }
    }

    impl Z80Bus for TestBus {
        fn io_read(&mut self, _port: u16) -> u8 {
            0xFF
        }

        fn io_write(&mut self, _port: u16, _val: u8) {}
    }

    fn run_instruction(cpu: &mut Z80, bus: &mut TestBus) -> u8 {
        let mut total = 0;
        loop {
            total += cpu.step_cycle(bus);
            if cpu.at_instruction_boundary() {
                return total;
            }
        }
    }

    #[test]
    fn instructions_have_distinct_timing_costs() {
        let mut cpu = Z80::new();
        let mut bus = TestBus::new(&[0x00, 0x3E, 0x12]); // NOP; LD A,0x12

        let nop_cost = run_instruction(&mut cpu, &mut bus);
        let ld_a_imm_cost = run_instruction(&mut cpu, &mut bus);

        assert_eq!(nop_cost, 4);
        assert_eq!(ld_a_imm_cost, 7);
    }

    #[test]
    fn halt_does_not_advance_r_on_phantom_fetches() {
        let mut cpu = Z80::new();
        let mut bus = TestBus::new(&[0x76]); // HALT

        let halt_cost = run_instruction(&mut cpu, &mut bus);
        let r_after_halt = cpu.r;
        let phantom_cost = cpu.step_cycle(&mut bus);

        assert_eq!(halt_cost, 4);
        assert_eq!(phantom_cost, 4);
        assert_eq!(cpu.r, r_after_halt);
    }

    #[test]
    fn ei_inhibits_interrupt_acceptance_until_following_instruction_completes() {
        let mut cpu = Z80::new();
        let mut bus = TestBus::new(&[0xFB, 0x00]); // EI; NOP

        run_instruction(&mut cpu, &mut bus);
        assert!(cpu.iff1);
        assert!(cpu.maskable_interrupts_inhibited());

        run_instruction(&mut cpu, &mut bus);
        assert!(!cpu.maskable_interrupts_inhibited());
    }

    #[test]
    fn sbc_wraps_without_host_integer_overflow() {
        let mut cpu = Z80::new();
        cpu.a = 0x00;
        cpu.f = flags::C;
        let mut bus = TestBus::new(&[0xDE, 0x00]); // SBC A,0

        run_instruction(&mut cpu, &mut bus);

        assert_eq!(cpu.a, 0xFF);
        assert_eq!(cpu.f & flags::C, flags::C);
    }

    #[test]
    fn sbc_hl_wraps_without_host_integer_overflow() {
        let mut cpu = Z80::new();
        cpu.set_hl(0x0000);
        cpu.set_bc(0x0000);
        cpu.f = flags::C;
        let mut bus = TestBus::new(&[0xED, 0x42]); // SBC HL,BC

        run_instruction(&mut cpu, &mut bus);

        assert_eq!(cpu.hl(), 0xFFFF);
        assert_eq!(cpu.f & flags::C, flags::C);
    }

    #[test]
    fn dd_ld_a_ix_displacement_reads_indexed_memory() {
        let mut cpu = Z80::new();
        cpu.ix = 0x2000;
        cpu.set_hl(0x3000);
        let mut bus = TestBus::new(&[0xDD, 0x7E, 0x05]); // LD A,(IX+5)
        bus.mem[0x2005] = 0x42;
        bus.mem[0x3000] = 0x99;

        run_instruction(&mut cpu, &mut bus);

        assert_eq!(cpu.a, 0x42);
        assert_eq!(cpu.pc, 3);
    }

    #[test]
    fn dd_ld_ix_displacement_a_writes_indexed_memory() {
        let mut cpu = Z80::new();
        cpu.a = 0x5A;
        cpu.ix = 0x2002;
        cpu.set_hl(0x3000);
        let mut bus = TestBus::new(&[0xDD, 0x77, 0xFE]); // LD (IX-2),A

        run_instruction(&mut cpu, &mut bus);

        assert_eq!(bus.mem[0x2000], 0x5A);
        assert_eq!(bus.mem[0x3000], 0x00);
    }

    #[test]
    fn dd_ld_ix_displacement_immediate_fetches_displacement_before_value() {
        let mut cpu = Z80::new();
        cpu.ix = 0x2100;
        let mut bus = TestBus::new(&[0xDD, 0x36, 0x02, 0xA5]); // LD (IX+2),0xA5

        run_instruction(&mut cpu, &mut bus);

        assert_eq!(bus.mem[0x2102], 0xA5);
        assert_eq!(cpu.pc, 4);
    }

    #[test]
    fn dd_alu_uses_indexed_memory_operand() {
        let mut cpu = Z80::new();
        cpu.a = 0x10;
        cpu.ix = 0x4000;
        cpu.set_hl(0x5000);
        let mut bus = TestBus::new(&[0xDD, 0x86, 0x01]); // ADD A,(IX+1)
        bus.mem[0x4001] = 0x22;
        bus.mem[0x5000] = 0x70;

        run_instruction(&mut cpu, &mut bus);

        assert_eq!(cpu.a, 0x32);
    }

    #[test]
    fn dd_inc_and_dec_use_indexed_memory() {
        let mut cpu = Z80::new();
        cpu.ix = 0x4100;
        let mut bus = TestBus::new(&[0xDD, 0x34, 0x03, 0xDD, 0x35, 0x03]);
        bus.mem[0x4103] = 0x7F;

        run_instruction(&mut cpu, &mut bus);
        assert_eq!(bus.mem[0x4103], 0x80);

        run_instruction(&mut cpu, &mut bus);
        assert_eq!(bus.mem[0x4103], 0x7F);
    }

    #[test]
    fn dd_add_updates_ix_not_hl() {
        let mut cpu = Z80::new();
        cpu.ix = 0x1000;
        cpu.b = 0x00;
        cpu.c = 0x10;
        cpu.set_hl(0x4444);
        let mut bus = TestBus::new(&[0xDD, 0x09]); // ADD IX,BC

        run_instruction(&mut cpu, &mut bus);

        assert_eq!(cpu.ix, 0x1010);
        assert_eq!(cpu.hl(), 0x4444);
    }

    #[test]
    fn dd_ld_nn_ix_and_ix_nn_target_ix() {
        let mut cpu = Z80::new();
        cpu.ix = 0xCAFE;
        cpu.set_hl(0x1234);
        let mut bus = TestBus::new(&[
            0xDD, 0x22, 0x00, 0x20, // LD (0x2000),IX
            0xDD, 0x2A, 0x02, 0x20, // LD IX,(0x2002)
        ]);
        bus.mem[0x2002] = 0x78;
        bus.mem[0x2003] = 0x56;

        run_instruction(&mut cpu, &mut bus);
        assert_eq!(bus.mem[0x2000], 0xFE);
        assert_eq!(bus.mem[0x2001], 0xCA);

        run_instruction(&mut cpu, &mut bus);
        assert_eq!(cpu.ix, 0x5678);
        assert_eq!(cpu.hl(), 0x1234);
    }

    #[test]
    fn ddcb_displacement_does_not_corrupt_ix() {
        let mut cpu = Z80::new();
        cpu.ix = 0x2400;
        let mut bus = TestBus::new(&[0xDD, 0xCB, 0x04, 0x46]); // BIT 0,(IX+4)
        bus.mem[0x2404] = 0x01;

        run_instruction(&mut cpu, &mut bus);

        assert_eq!(cpu.ix, 0x2400);
        assert_eq!(cpu.f & flags::Z, 0);
    }
}
