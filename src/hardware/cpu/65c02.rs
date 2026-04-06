use super::*;

pub(super) fn decode(opcode: u8, cpu: &Cpu) -> MicroState {
    match opcode {
        0x1A => MicroState::TwoCycle(TwoCycleOp::IncA),
        0x3A => MicroState::TwoCycle(TwoCycleOp::DecA),
        0x5A => MicroState::PushIdle(cpu.y),
        0x7A => MicroState::PlaIdle(PullTarget::Y),
        0xDA => MicroState::PushIdle(cpu.x),
        0xFA => MicroState::PlaIdle(PullTarget::X),
        0x12 => MicroState::ZeroPageIndirectFetch(ReadOp::Ora),
        0x32 => MicroState::ZeroPageIndirectFetch(ReadOp::And),
        0x52 => MicroState::ZeroPageIndirectFetch(ReadOp::Eor),
        0x72 => MicroState::ZeroPageIndirectFetch(ReadOp::Adc),
        0x92 => MicroState::ZeroPageIndirectStoreAFetch,
        0xB2 => MicroState::ZeroPageIndirectFetch(ReadOp::Load(RegTarget::A)),
        0xD2 => MicroState::ZeroPageIndirectFetch(ReadOp::CmpA),
        0xF2 => MicroState::ZeroPageIndirectFetch(ReadOp::Sbc),
        0x80 => MicroState::BranchOffset(BranchCond::Bra),
        0x89 => MicroState::ImmediateRead(ReadOp::BitImmediate),
        0x04 => MicroState::ZeroPageRmwAddr(RmwOp::Tsb),
        0x14 => MicroState::ZeroPageRmwAddr(RmwOp::Trb),
        0x34 => MicroState::ZeroPageIndexedBase(ReadOp::Bit, IndexReg::X),
        0x54 => MicroState::ZeroPageIndexedBase(ReadOp::Nop, IndexReg::X),
        0x64 => MicroState::ZeroPageStoreValue(0),
        0x74 => MicroState::ZeroPageIndexedStoreValueBase(0, IndexReg::X),
        0x0C => MicroState::AbsoluteRmwLo(RmwOp::Tsb),
        0x3C => MicroState::AbsoluteIndexedLo(ReadOp::Bit, IndexReg::X),
        0x7C => MicroState::JmpIndexedIndirectLo,
        0x9C => MicroState::AbsoluteStoreValueLo(0),
        0x9E => MicroState::AbsoluteIndexedStoreValueLo(0, IndexReg::X),
        _ => super::mos6502::decode(opcode, cpu),
    }
}
