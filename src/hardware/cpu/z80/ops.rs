/// Z80 flag bits
pub mod flags {
    pub const C: u8 = 1 << 0; // Carry
    pub const N: u8 = 1 << 1; // Subtract
    pub const PV: u8 = 1 << 2; // Parity / Overflow
    pub const H: u8 = 1 << 4; // Half carry
    pub const Z: u8 = 1 << 6; // Zero
    pub const S: u8 = 1 << 7; // Sign
}

use flags::*;

// ---------------------------------------------------------------------------
// Flag helpers
// ---------------------------------------------------------------------------

/// Parity of a byte: true = even number of set bits
pub fn parity(v: u8) -> bool {
    v.count_ones() % 2 == 0
}

fn set_szp(f: &mut u8, result: u8) {
    *f &= !(S | Z | PV);
    *f |= result & S;
    if result == 0 {
        *f |= Z;
    }
    if parity(result) {
        *f |= PV;
    }
}

fn set_szp_n(f: &mut u8, result: u8, n: bool) {
    set_szp(f, result);
    if n {
        *f |= N;
    } else {
        *f &= !N;
    }
}

// ---------------------------------------------------------------------------
// 8-bit arithmetic
// ---------------------------------------------------------------------------

pub fn add8(a: u8, b: u8, f: &mut u8) -> u8 {
    let result = a.wrapping_add(b);
    let carry = (a as u16 + b as u16) > 0xFF;
    let half = (a & 0x0F) + (b & 0x0F) > 0x0F;
    let overflow = (!(a ^ b) & (a ^ result)) & 0x80 != 0;
    *f = 0;
    *f |= result & S;
    if result == 0 {
        *f |= Z;
    }
    if half {
        *f |= H;
    }
    if overflow {
        *f |= PV;
    }
    if carry {
        *f |= C;
    }
    result
}

pub fn adc8(a: u8, b: u8, f: &mut u8) -> u8 {
    let cin = (*f & C) as u16;
    let result16 = a as u16 + b as u16 + cin;
    let result = result16 as u8;
    let half = (a & 0x0F) + (b & 0x0F) + cin as u8 > 0x0F;
    let overflow = (!(a ^ b) & (a ^ result)) & 0x80 != 0;
    *f = 0;
    *f |= result & S;
    if result == 0 {
        *f |= Z;
    }
    if half {
        *f |= H;
    }
    if overflow {
        *f |= PV;
    }
    if result16 > 0xFF {
        *f |= C;
    }
    result
}

pub fn sub8(a: u8, b: u8, f: &mut u8) -> u8 {
    let result = a.wrapping_sub(b);
    let borrow = (a as u16) < (b as u16);
    let half = (a & 0x0F) < (b & 0x0F);
    let overflow = ((a ^ b) & (a ^ result)) & 0x80 != 0;
    *f = N;
    *f |= result & S;
    if result == 0 {
        *f |= Z;
    }
    if half {
        *f |= H;
    }
    if overflow {
        *f |= PV;
    }
    if borrow {
        *f |= C;
    }
    result
}

pub fn sbc8(a: u8, b: u8, f: &mut u8) -> u8 {
    let cin = (*f & C) as u16;
    let subtrahend = b as u16 + cin;
    let result16 = (a as u16).wrapping_sub(subtrahend);
    let result = result16 as u8;
    let half = (a & 0x0F) < (b & 0x0F) + cin as u8;
    let overflow = ((a ^ b) & (a ^ result)) & 0x80 != 0;
    *f = N;
    *f |= result & S;
    if result == 0 {
        *f |= Z;
    }
    if half {
        *f |= H;
    }
    if overflow {
        *f |= PV;
    }
    if (a as u16) < subtrahend {
        *f |= C;
    }
    result
}

pub fn and8(a: u8, b: u8, f: &mut u8) -> u8 {
    let result = a & b;
    *f = H;
    set_szp(f, result);
    result
}

pub fn or8(a: u8, b: u8, f: &mut u8) -> u8 {
    let result = a | b;
    *f = 0;
    set_szp(f, result);
    result
}

pub fn xor8(a: u8, b: u8, f: &mut u8) -> u8 {
    let result = a ^ b;
    *f = 0;
    set_szp(f, result);
    result
}

pub fn cp8(a: u8, b: u8, f: &mut u8) {
    sub8(a, b, f);
}

pub fn inc8(v: u8, f: &mut u8) -> u8 {
    let result = v.wrapping_add(1);
    let overflow = v == 0x7F;
    let half = (v & 0x0F) == 0x0F;
    *f &= C; // preserve carry
    *f |= result & S;
    if result == 0 {
        *f |= Z;
    }
    if half {
        *f |= H;
    }
    if overflow {
        *f |= PV;
    }
    result
}

pub fn dec8(v: u8, f: &mut u8) -> u8 {
    let result = v.wrapping_sub(1);
    let overflow = v == 0x80;
    let half = (v & 0x0F) == 0;
    *f &= C; // preserve carry
    *f |= N;
    *f |= result & S;
    if result == 0 {
        *f |= Z;
    }
    if half {
        *f |= H;
    }
    if overflow {
        *f |= PV;
    }
    result
}

// ---------------------------------------------------------------------------
// 16-bit arithmetic
// ---------------------------------------------------------------------------

pub fn add16(hl: u16, rr: u16, f: &mut u8) -> u16 {
    let result = (hl as u32).wrapping_add(rr as u32);
    let half = ((hl & 0x0FFF) + (rr & 0x0FFF)) > 0x0FFF;
    *f &= S | Z | PV; // preserve S, Z, PV
    *f &= !N;
    if half {
        *f |= H;
    }
    if result > 0xFFFF {
        *f |= C;
    } else {
        *f &= !C;
    }
    result as u16
}

pub fn adc16(hl: u16, rr: u16, f: &mut u8) -> u16 {
    let cin = (*f & C) as u32;
    let result32 = hl as u32 + rr as u32 + cin;
    let result = result32 as u16;
    let half = ((hl & 0x0FFF) as u32 + (rr & 0x0FFF) as u32 + cin) > 0x0FFF;
    let overflow = (!(hl ^ rr) & (hl ^ result)) & 0x8000 != 0;
    *f = 0;
    if result & 0x8000 != 0 {
        *f |= S;
    }
    if result == 0 {
        *f |= Z;
    }
    if half {
        *f |= H;
    }
    if overflow {
        *f |= PV;
    }
    if result32 > 0xFFFF {
        *f |= C;
    }
    result
}

pub fn sbc16(hl: u16, rr: u16, f: &mut u8) -> u16 {
    let cin = (*f & C) as u32;
    let subtrahend = rr as u32 + cin;
    let result32 = (hl as u32).wrapping_sub(subtrahend);
    let result = result32 as u16;
    let half = (hl & 0x0FFF) < (rr & 0x0FFF) + cin as u16;
    let overflow = ((hl ^ rr) & (hl ^ result)) & 0x8000 != 0;
    *f = N;
    if result & 0x8000 != 0 {
        *f |= S;
    }
    if result == 0 {
        *f |= Z;
    }
    if half {
        *f |= H;
    }
    if overflow {
        *f |= PV;
    }
    if (hl as u32) < subtrahend {
        *f |= C;
    }
    result
}

// ---------------------------------------------------------------------------
// Rotates / shifts
// ---------------------------------------------------------------------------

pub fn rlca(a: u8, f: &mut u8) -> u8 {
    let result = a.rotate_left(1);
    *f &= !(H | N | C);
    if a & 0x80 != 0 {
        *f |= C;
    }
    result
}

pub fn rrca(a: u8, f: &mut u8) -> u8 {
    let result = a.rotate_right(1);
    *f &= !(H | N | C);
    if a & 0x01 != 0 {
        *f |= C;
    }
    result
}

pub fn rla(a: u8, f: &mut u8) -> u8 {
    let old_c = (*f & C) != 0;
    let new_c = a & 0x80 != 0;
    let result = (a << 1) | (old_c as u8);
    *f &= !(H | N | C);
    if new_c {
        *f |= C;
    }
    result
}

pub fn rra(a: u8, f: &mut u8) -> u8 {
    let old_c = (*f & C) != 0;
    let new_c = a & 0x01 != 0;
    let result = (a >> 1) | ((old_c as u8) << 7);
    *f &= !(H | N | C);
    if new_c {
        *f |= C;
    }
    result
}

pub fn rlc(v: u8, f: &mut u8) -> u8 {
    let result = v.rotate_left(1);
    *f = 0;
    if v & 0x80 != 0 {
        *f |= C;
    }
    set_szp_n(f, result, false);
    result
}

pub fn rrc(v: u8, f: &mut u8) -> u8 {
    let result = v.rotate_right(1);
    *f = 0;
    if v & 0x01 != 0 {
        *f |= C;
    }
    set_szp_n(f, result, false);
    result
}

pub fn rl(v: u8, f: &mut u8) -> u8 {
    let old_c = (*f & C) != 0;
    let new_c = v & 0x80 != 0;
    let result = (v << 1) | (old_c as u8);
    *f = 0;
    if new_c {
        *f |= C;
    }
    set_szp_n(f, result, false);
    result
}

pub fn rr(v: u8, f: &mut u8) -> u8 {
    let old_c = (*f & C) != 0;
    let new_c = v & 0x01 != 0;
    let result = (v >> 1) | ((old_c as u8) << 7);
    *f = 0;
    if new_c {
        *f |= C;
    }
    set_szp_n(f, result, false);
    result
}

pub fn sla(v: u8, f: &mut u8) -> u8 {
    let new_c = v & 0x80 != 0;
    let result = v << 1;
    *f = 0;
    if new_c {
        *f |= C;
    }
    set_szp_n(f, result, false);
    result
}

pub fn sra(v: u8, f: &mut u8) -> u8 {
    let new_c = v & 0x01 != 0;
    let result = (v >> 1) | (v & 0x80);
    *f = 0;
    if new_c {
        *f |= C;
    }
    set_szp_n(f, result, false);
    result
}

pub fn sll(v: u8, f: &mut u8) -> u8 {
    let new_c = v & 0x80 != 0;
    let result = (v << 1) | 0x01;
    *f = 0;
    if new_c {
        *f |= C;
    }
    set_szp_n(f, result, false);
    result
}

pub fn srl(v: u8, f: &mut u8) -> u8 {
    let new_c = v & 0x01 != 0;
    let result = v >> 1;
    *f = 0;
    if new_c {
        *f |= C;
    }
    set_szp_n(f, result, false);
    result
}

// ---------------------------------------------------------------------------
// BIT / SET / RES
// ---------------------------------------------------------------------------

pub fn bit(bit: u8, v: u8, f: &mut u8) {
    let mask = 1u8 << bit;
    *f &= C;
    *f |= H;
    if v & mask == 0 {
        *f |= Z | PV;
    }
    if bit == 7 && v & mask != 0 {
        *f |= S;
    }
}

pub fn set_bit(bit: u8, v: u8) -> u8 {
    v | (1 << bit)
}

pub fn res_bit(bit: u8, v: u8) -> u8 {
    v & !(1 << bit)
}

// ---------------------------------------------------------------------------
// DAA
// ---------------------------------------------------------------------------

pub fn daa(a: u8, f: &mut u8) -> u8 {
    let n = (*f & N) != 0;
    let c = (*f & C) != 0;
    let h = (*f & H) != 0;

    let mut correction = 0u8;
    let mut new_c = false;

    if !n {
        if h || (a & 0x0F) > 9 {
            correction |= 0x06;
        }
        if c || a > 0x99 {
            correction |= 0x60;
            new_c = true;
        }
    } else {
        if h {
            correction |= 0x06;
        }
        if c {
            correction |= 0x60;
            new_c = true;
        }
    }

    let result = if n {
        a.wrapping_sub(correction)
    } else {
        a.wrapping_add(correction)
    };

    *f &= N; // preserve N
    if new_c {
        *f |= C;
    }
    if result == 0 {
        *f |= Z;
    }
    *f |= result & S;
    if parity(result) {
        *f |= PV;
    }
    result
}

// ---------------------------------------------------------------------------
// RLD / RRD (operates on A and (HL))
// ---------------------------------------------------------------------------

/// RLD: high nibble of (HL) → low nibble of A, low nibble of (HL) → high nibble of (HL),
/// low nibble of A → low nibble of (HL).  Returns (new_a, new_mem).
pub fn rld(a: u8, mem: u8, f: &mut u8) -> (u8, u8) {
    let new_a = (a & 0xF0) | (mem >> 4);
    let new_mem = (mem << 4) | (a & 0x0F);
    *f &= C;
    set_szp(f, new_a);
    (new_a, new_mem)
}

/// RRD: low nibble of A → high nibble of (HL), high nibble of (HL) → low nibble of A,
/// low nibble of (HL) → high nibble of (HL).  Returns (new_a, new_mem).
pub fn rrd(a: u8, mem: u8, f: &mut u8) -> (u8, u8) {
    let new_a = (a & 0xF0) | (mem & 0x0F);
    let new_mem = (a << 4) | (mem >> 4);
    *f &= C;
    set_szp(f, new_a);
    (new_a, new_mem)
}
