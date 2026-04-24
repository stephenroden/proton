#![allow(unused_variables)]
use super::*;

// ---------------------------------------------------------------------------
// Helpers for common decode patterns
// ---------------------------------------------------------------------------

/// Decode r field (bits 2..0 or 5..3) → Register8
fn reg8(r: u8) -> Register8 {
    match r & 0x07 {
        0 => Register8::B,
        1 => Register8::C,
        2 => Register8::D,
        3 => Register8::E,
        4 => Register8::H,
        5 => Register8::L,
        6 => Register8::HLInd,
        7 => Register8::A,
        _ => unreachable!(),
    }
}

/// Decode r field with IX/IY substitution for H/L
fn reg8_xy(r: u8, prefix: Prefix) -> Register8 {
    match (r & 0x07, prefix) {
        (4, Prefix::DD) => Register8::IXH,
        (5, Prefix::DD) => Register8::IXL,
        (4, Prefix::FD) => Register8::IYH,
        (5, Prefix::FD) => Register8::IYL,
        _ => reg8(r),
    }
}

/// Decode rp field → Register16
pub fn rp(r: u8) -> Register16 {
    match r & 0x03 {
        0 => Register16::BC,
        1 => Register16::DE,
        2 => Register16::HL,
        3 => Register16::SP,
        _ => unreachable!(),
    }
}

/// Decode rp2 field (for PUSH/POP — SP replaced with AF)
fn rp2(r: u8) -> Register16 {
    match r & 0x03 {
        0 => Register16::BC,
        1 => Register16::DE,
        2 => Register16::HL,
        3 => Register16::AF,
        _ => unreachable!(),
    }
}

/// Decode cc field → BranchCondition
fn cc(c: u8) -> BranchCondition {
    match c & 0x07 {
        0 => BranchCondition::NZ,
        1 => BranchCondition::Z,
        2 => BranchCondition::NC,
        3 => BranchCondition::C,
        4 => BranchCondition::PO,
        5 => BranchCondition::PE,
        6 => BranchCondition::P,
        7 => BranchCondition::M,
        _ => unreachable!(),
    }
}

// ---------------------------------------------------------------------------
// CB-prefix decode
// ---------------------------------------------------------------------------

pub fn decode_cb(op: u8) -> Z80MicroState {
    let bit_n = (op >> 3) & 0x07;
    let r = reg8(op & 0x07);
    match op >> 6 {
        0 => {
            let shift = ShiftOp::from_bits((op >> 3) & 0x07);
            Z80MicroState::CbShift(shift, r)
        }
        1 => Z80MicroState::CbBit(bit_n, r),
        2 => Z80MicroState::CbRes(bit_n, r),
        3 => Z80MicroState::CbSet(bit_n, r),
        _ => unreachable!(),
    }
}

/// Decode DDCB/FDCB: the displacement byte was already read; `op` is the final byte.
pub fn decode_xycb(op: u8, prefix: Prefix, disp: i8) -> Z80MicroState {
    let bit_n = (op >> 3) & 0x07;
    match op >> 6 {
        0 => Z80MicroState::XyCbShift(ShiftOp::from_bits((op >> 3) & 0x07), prefix, disp),
        1 => Z80MicroState::XyCbBit(bit_n, prefix, disp),
        2 => Z80MicroState::XyCbRes(bit_n, prefix, disp),
        3 => Z80MicroState::XyCbSet(bit_n, prefix, disp),
        _ => unreachable!(),
    }
}

// ---------------------------------------------------------------------------
// ED-prefix decode
// ---------------------------------------------------------------------------

pub fn decode_ed(op: u8) -> Z80MicroState {
    match op {
        // IN r,(C)
        0x40 => Z80MicroState::EdInC(Register8::B),
        0x48 => Z80MicroState::EdInC(Register8::C),
        0x50 => Z80MicroState::EdInC(Register8::D),
        0x58 => Z80MicroState::EdInC(Register8::E),
        0x60 => Z80MicroState::EdInC(Register8::H),
        0x68 => Z80MicroState::EdInC(Register8::L),
        0x70 => Z80MicroState::EdInC(Register8::HLInd), // read into F (undoc: discarded)
        0x78 => Z80MicroState::EdInC(Register8::A),
        // OUT (C),r
        0x41 => Z80MicroState::EdOutC(Register8::B),
        0x49 => Z80MicroState::EdOutC(Register8::C),
        0x51 => Z80MicroState::EdOutC(Register8::D),
        0x59 => Z80MicroState::EdOutC(Register8::E),
        0x61 => Z80MicroState::EdOutC(Register8::H),
        0x69 => Z80MicroState::EdOutC(Register8::L),
        0x71 => Z80MicroState::EdOutC(Register8::HLInd), // OUT (C),0 (undoc)
        0x79 => Z80MicroState::EdOutC(Register8::A),
        // SBC HL, rp
        0x42 => Z80MicroState::EdSbcHl(Register16::BC),
        0x52 => Z80MicroState::EdSbcHl(Register16::DE),
        0x62 => Z80MicroState::EdSbcHl(Register16::HL),
        0x72 => Z80MicroState::EdSbcHl(Register16::SP),
        // ADC HL, rp
        0x4A => Z80MicroState::EdAdcHl(Register16::BC),
        0x5A => Z80MicroState::EdAdcHl(Register16::DE),
        0x6A => Z80MicroState::EdAdcHl(Register16::HL),
        0x7A => Z80MicroState::EdAdcHl(Register16::SP),
        // LD (nn), rp / LD rp, (nn)
        0x43 => Z80MicroState::EdLdNnRp16Lo(Register16::BC, false),
        0x53 => Z80MicroState::EdLdNnRp16Lo(Register16::DE, false),
        0x63 => Z80MicroState::EdLdNnRp16Lo(Register16::HL, false),
        0x73 => Z80MicroState::EdLdNnRp16Lo(Register16::SP, false),
        0x4B => Z80MicroState::EdLdNnRp16Lo(Register16::BC, true),
        0x5B => Z80MicroState::EdLdNnRp16Lo(Register16::DE, true),
        0x6B => Z80MicroState::EdLdNnRp16Lo(Register16::HL, true),
        0x7B => Z80MicroState::EdLdNnRp16Lo(Register16::SP, true),
        // NEG
        0x44 | 0x4C | 0x54 | 0x5C | 0x64 | 0x6C | 0x74 | 0x7C => Z80MicroState::EdNeg,
        // RETN / RETI
        0x45 | 0x55 | 0x65 | 0x75 => Z80MicroState::EdRetN,
        0x4D => Z80MicroState::EdRetI,
        0x5D | 0x6D | 0x7D => Z80MicroState::EdRetN,
        // IM 0/1/2
        0x46 | 0x4E | 0x66 | 0x6E => Z80MicroState::EdIm(0),
        0x56 | 0x76 => Z80MicroState::EdIm(1),
        0x5E | 0x7E => Z80MicroState::EdIm(2),
        // LD I/R,A and LD A,I/R
        0x47 => Z80MicroState::EdLdIA, // LD I,A
        0x4F => Z80MicroState::EdLdRA, // LD R,A
        0x57 => Z80MicroState::EdLdAI, // LD A,I
        0x5F => Z80MicroState::EdLdAR, // LD A,R
        // RLD / RRD
        0x67 => Z80MicroState::EdRld,
        0x6F => Z80MicroState::EdRrd,
        // Block instructions
        0xA0 => Z80MicroState::EdLdi,
        0xA1 => Z80MicroState::EdCpi,
        0xA2 => Z80MicroState::EdIni,
        0xA3 => Z80MicroState::EdOuti,
        0xA8 => Z80MicroState::EdLdd,
        0xA9 => Z80MicroState::EdCpd,
        0xAA => Z80MicroState::EdInd,
        0xAB => Z80MicroState::EdOutd,
        0xB0 => Z80MicroState::EdLdir,
        0xB1 => Z80MicroState::EdCpir,
        0xB2 => Z80MicroState::EdInir,
        0xB3 => Z80MicroState::EdOtir,
        0xB8 => Z80MicroState::EdLddr,
        0xB9 => Z80MicroState::EdCpdr,
        0xBA => Z80MicroState::EdIndr,
        0xBB => Z80MicroState::EdOtdr,
        _ => Z80MicroState::EdNop, // undefined ED opcodes behave as NOP (2-byte NOP)
    }
}

// ---------------------------------------------------------------------------
// Main opcode decode
// ---------------------------------------------------------------------------

pub fn decode_main(op: u8, prefix: Prefix) -> Z80MicroState {
    // Decode using the classic x/y/z/p/q breakdown
    let x = op >> 6;
    let y = (op >> 3) & 0x07;
    let z = op & 0x07;
    let p = y >> 1;
    let q = y & 1;

    match x {
        0 => decode_x0(op, y, z, p, q, prefix),
        1 => decode_x1(op, y, z, prefix),
        2 => decode_x2(op, y, z, prefix),
        3 => decode_x3(op, y, z, p, q, prefix),
        _ => unreachable!(),
    }
}

fn decode_x0(op: u8, y: u8, z: u8, p: u8, q: u8, prefix: Prefix) -> Z80MicroState {
    match z {
        0 => match y {
            0 => Z80MicroState::Nop,
            1 => Z80MicroState::ExAfAf,
            2 => Z80MicroState::DjnzFetch,
            3 => Z80MicroState::JrFetch(BranchCondition::Always),
            4..=7 => Z80MicroState::JrFetch(cc(y - 4)),
            _ => unreachable!(),
        },
        1 => match q {
            0 => Z80MicroState::LdRp16ImmLo(rp_xy(p, prefix)),
            1 => Z80MicroState::AddHlRp(rp_xy(2, prefix), rp_xy(p, prefix)),
            _ => unreachable!(),
        },
        2 => match (q, p) {
            (0, 0) => Z80MicroState::LdBcIndA,
            (0, 1) => Z80MicroState::LdDeIndA,
            (0, 2) => Z80MicroState::LdNnIndHlLo(false, rp_xy(2, prefix)), // LD (nn),HL/IX/IY
            (0, 3) => Z80MicroState::LdNnIndALo,
            (1, 0) => Z80MicroState::LdABcInd,
            (1, 1) => Z80MicroState::LdADeInd,
            (1, 2) => Z80MicroState::LdNnIndHlLo(true, rp_xy(2, prefix)), // LD HL/IX/IY,(nn)
            (1, 3) => Z80MicroState::LdANnIndLo,
            _ => unreachable!(),
        },
        3 => match q {
            0 => Z80MicroState::IncRp(rp_xy(p, prefix)),
            1 => Z80MicroState::DecRp(rp_xy(p, prefix)),
            _ => unreachable!(),
        },
        4 if y == 6 && prefix != Prefix::None => Z80MicroState::IncRXyDisp(prefix, false),
        4 => Z80MicroState::IncR(reg8_xy(y, prefix)),
        5 if y == 6 && prefix != Prefix::None => Z80MicroState::IncRXyDisp(prefix, true),
        5 => Z80MicroState::DecR(reg8_xy(y, prefix)),
        6 if y == 6 && prefix != Prefix::None => Z80MicroState::LdRImmXyDisp(prefix),
        6 => Z80MicroState::LdRImm(reg8_xy(y, prefix)),
        7 => match y {
            0 => Z80MicroState::Rlca,
            1 => Z80MicroState::Rrca,
            2 => Z80MicroState::Rla,
            3 => Z80MicroState::Rra,
            4 => Z80MicroState::Daa,
            5 => Z80MicroState::Cpl,
            6 => Z80MicroState::Scf,
            7 => Z80MicroState::Ccf,
            _ => unreachable!(),
        },
        _ => unreachable!(),
    }
}

fn decode_x1(_op: u8, y: u8, z: u8, prefix: Prefix) -> Z80MicroState {
    if y == 6 && z == 6 {
        return Z80MicroState::Halt;
    }
    if prefix != Prefix::None && z == 6 {
        return Z80MicroState::LdRRXyDispRead(reg8_xy(y, prefix), prefix);
    }
    if prefix != Prefix::None && y == 6 {
        return Z80MicroState::LdRRXyDispWrite(reg8_xy(z, prefix), prefix);
    }
    let dst = reg8_xy(y, prefix);
    let src = reg8_xy(z, prefix);
    Z80MicroState::LdRR(dst, src)
}

fn decode_x2(_op: u8, y: u8, z: u8, prefix: Prefix) -> Z80MicroState {
    let alu_op = match y {
        0 => AluOp::AddA,
        1 => AluOp::AdcA,
        2 => AluOp::Sub,
        3 => AluOp::SbcA,
        4 => AluOp::And,
        5 => AluOp::Xor,
        6 => AluOp::Or,
        7 => AluOp::Cp,
        _ => unreachable!(),
    };
    if prefix != Prefix::None && z == 6 {
        return Z80MicroState::AluAXyDisp(alu_op, prefix);
    }
    let src = reg8_xy(z, prefix);
    match y {
        0 => Z80MicroState::AddAR(src),
        1 => Z80MicroState::AdcAR(src),
        2 => Z80MicroState::SubR(src),
        3 => Z80MicroState::SbcAR(src),
        4 => Z80MicroState::AndR(src),
        5 => Z80MicroState::XorR(src),
        6 => Z80MicroState::OrR(src),
        7 => Z80MicroState::CpR(src),
        _ => unreachable!(),
    }
}

fn decode_x3(op: u8, y: u8, z: u8, p: u8, q: u8, prefix: Prefix) -> Z80MicroState {
    match z {
        0 => Z80MicroState::RetCc(cc(y)),
        1 => match q {
            0 => Z80MicroState::PopRp(rp2_xy(p, prefix)),
            1 => match p {
                0 => Z80MicroState::Ret,
                1 => Z80MicroState::Exx,
                2 => Z80MicroState::JpHl(prefix),
                3 => Z80MicroState::LdSpHl(prefix),
                _ => unreachable!(),
            },
            _ => unreachable!(),
        },
        2 => Z80MicroState::JpCcNnLo(cc(y)),
        3 => match y {
            0 => Z80MicroState::JpNnLo,
            1 => match prefix {
                Prefix::DD | Prefix::FD => Z80MicroState::FetchXyCbDisp(prefix),
                Prefix::None => Z80MicroState::FetchCb,
            },
            2 => Z80MicroState::OutNA,
            3 => Z80MicroState::InAN,
            4 => Z80MicroState::ExSpHlRead1(prefix),
            5 => Z80MicroState::ExDeHl,
            6 => Z80MicroState::Di,
            7 => Z80MicroState::Ei,
            _ => unreachable!(),
        },
        4 => Z80MicroState::CallCcNnLo(cc(y)),
        5 => match q {
            0 => Z80MicroState::PushRp(rp2_xy(p, prefix)),
            1 => match p {
                0 => Z80MicroState::CallNnLo,
                1 => Z80MicroState::FetchDd,
                2 => Z80MicroState::FetchEd,
                3 => Z80MicroState::FetchFd,
                _ => unreachable!(),
            },
            _ => unreachable!(),
        },
        6 => {
            // Immediate ALU
            match y {
                0 => Z80MicroState::AddAImm,
                1 => Z80MicroState::AdcAImm,
                2 => Z80MicroState::SubImm,
                3 => Z80MicroState::SbcAImm,
                4 => Z80MicroState::AndImm,
                5 => Z80MicroState::XorImm,
                6 => Z80MicroState::OrImm,
                7 => Z80MicroState::CpImm,
                _ => unreachable!(),
            }
        }
        7 => Z80MicroState::Rst(y * 8),
        _ => unreachable!(),
    }
}

// ---------------------------------------------------------------------------
// Helpers for IX/IY register16 substitution
// ---------------------------------------------------------------------------

/// For x=0 / x=3 group instructions: substitute HL→IX or HL→IY in rp table
fn rp_xy(p: u8, prefix: Prefix) -> Register16 {
    match (p, prefix) {
        (2, Prefix::DD) => Register16::IX,
        (2, Prefix::FD) => Register16::IY,
        _ => rp(p),
    }
}

/// For PUSH/POP: substitute HL→IX or HL→IY
fn rp2_xy(p: u8, prefix: Prefix) -> Register16 {
    match (p, prefix) {
        (2, Prefix::DD) => Register16::IX,
        (2, Prefix::FD) => Register16::IY,
        _ => rp2(p),
    }
}
