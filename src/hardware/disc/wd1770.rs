use super::disc_image::{DiscImage, SectorHeader, TrackRecord};

// Status register bits (type I and type II share some positions)
const ST_MOTOR_ON: u8 = 0x80;
const ST_WPROT: u8 = 0x40; // type II/III write protect
const ST_SPINUP_DONE: u8 = 0x20; // type I only
const ST_RECORD_TYPE: u8 = 0x20; // type II/III deleted data address mark
const ST_RNF: u8 = 0x10; // type I: seek error; type II: record not found
const ST_CRC_ERROR: u8 = 0x08; // type II/III crc error
const ST_TRACK0: u8 = 0x04; // type I: on track 0
const ST_LOST_DATA: u8 = 0x04; // type II/III: lost data
const ST_DRQ: u8 = 0x02; // type II: data request
const ST_BUSY: u8 = 0x01;

const BYTE_CYCLES_MFM: u32 = 64;
const BYTE_CYCLES_FM: u32 = 128;
const CPU_CYCLES_PER_MS: u32 = 2_000;
const STEP_RATE_CYCLES: [u32; 4] = [
    6 * CPU_CYCLES_PER_MS,
    12 * CPU_CYCLES_PER_MS,
    20 * CPU_CYCLES_PER_MS,
    30 * CPU_CYCLES_PER_MS,
];
const SETTLE_CYCLES: u32 = 15 * CPU_CYCLES_PER_MS;
const MOTOR_SPINDOWN_CYCLES: u32 = 4_000_000;
const INDEX_PULSE_PERIOD_CYCLES: u32 = 400_000;
const INDEX_PULSE_WIDTH_CYCLES: u32 = 2_000;
const SPINUP_WAIT_CYCLES: u32 = INDEX_PULSE_PERIOD_CYCLES * 6;
const TYPE2_COMPLETE_CYCLES: u32 = 64;
const GAP4A_LEN: usize = 32;
const GAP1_LEN: usize = 16;
const GAP2_LEN: usize = 8;
const GAP3_LEN: usize = 16;
const SYNC_LEN: usize = 6;

enum CmdState {
    Idle,
    /// Type II read sector in progress; DRQ fires NMI for each byte.
    Type2Read,
    Type2Write,
    ReadAddress,
    ReadTrack,
    WriteTrack,
}

#[derive(Clone, Copy)]
enum IndexInterruptMode {
    None,
    Once,
    Continuous,
}

#[derive(Clone, Copy)]
struct Type1Completion {
    new_current_track: u8,
    new_track: u8,
    new_step_direction: i8,
    status: u8,
}

enum PendingAction {
    SpinUp {
        command: u8,
    },
    TimedResult {
        status: u8,
        type1_status: bool,
    },
    Type1Move {
        completion: Type1Completion,
        settle: bool,
        verify: bool,
    },
    Type1Settle(Type1Completion),
    Type1Verify(Type1Completion),
}

/// WD1770 Floppy Disc Controller
///
/// Address map in Sheila (BBC B / 1770 upgrade):
///   $FE80        — FDC hardware latch (control register, write/read)
///   $FE84 (reg 0) — Status (R) / Command (W)
///   $FE85 (reg 1) — Track register
///   $FE86 (reg 2) — Sector register
///   $FE87 (reg 3) — Data register
pub struct Wd1770 {
    // Programmer-visible WD1770 registers
    pub status: u8,
    pub track: u8,
    pub sector: u8,
    pub data: u8,

    // FDC hardware latch ($FE80): drive/side/density/reset
    pub latch: u8,

    // Internal state
    current_track: u8,
    track_step: u8,
    step_direction: i8,
    cmd_state: CmdState,
    multi_sector: bool,

    // Sector transfer buffer
    buf: Vec<u8>,
    transfer_len: usize,
    buf_pos: usize,
    byte_timer: u32,
    command_timer: u32,
    motor_spin_down: u32,

    // Interrupt/DMA signals
    pub intrq: bool,
    pub nmi_pending: bool,

    // Decoded from latch
    drive: u8,
    side: u8,
    density_single: bool,
    reset_asserted: bool,
    motor_on: bool,
    index_counter: u32,
    index_pulse: bool,
    index_interrupt_mode: IndexInterruptMode,
    type1_status: bool,
    type1_spinup_done: bool,
    pending_action: Option<PendingAction>,
    read_address_sector: u8,
    track_transfer_started: bool,

    pub disc: Option<DiscImage>,
    weak_track_seed: u32,

    /// Every command byte written to the command register, in order.
    /// Useful for tests and post-mortem diagnostics.
    pub cmd_log: Vec<u8>,
}

impl Wd1770 {
    fn trace_enabled() -> bool {
        std::env::var_os("PROTON_WD1770_TRACE").is_some()
    }

    fn trace(&self, message: impl std::fmt::Display) {
        if Self::trace_enabled() {
            eprintln!("WD1770: {message}");
        }
    }

    fn trace_result_status(&self) {
        self.trace(format!("result status {:02x}", self.status));
    }

    fn assert_intrq(&mut self) {
        self.intrq = true;
        self.nmi_pending = true;
    }

    fn clear_intrq(&mut self) {
        self.intrq = false;
        self.nmi_pending = false;
    }

    fn trace_sector_read(
        &self,
        physical_sector: u8,
        header: Option<SectorHeader>,
        data_len: usize,
        bad_header_crc: bool,
        bad_data_crc: bool,
        deleted_data_mark: bool,
        data: &[u8],
    ) {
        if !Self::trace_enabled() {
            return;
        }
        let preview = data
            .iter()
            .take(16)
            .map(|byte| format!("{byte:02x}"))
            .collect::<Vec<_>>()
            .join(" ");
        self.trace(format!(
            "read sector tr {} sr {} phys {} header={:02x}/{:02x}/{:02x}/{:02x} len {} hdr_crc={} data_crc={} deleted={} data={}",
            self.track,
            self.sector,
            physical_sector,
            header.map(|h| h.track).unwrap_or(0),
            header.map(|h| h.side).unwrap_or(0),
            header.map(|h| h.sector).unwrap_or(0),
            header.map(|h| h.size_code).unwrap_or(0),
            data_len,
            bad_header_crc,
            bad_data_crc,
            deleted_data_mark,
            preview
        ));
    }

    pub fn new() -> Self {
        Self {
            status: 0,
            track: 0,
            sector: 1,
            data: 0,
            latch: 0x01, // drive 0 selected at power-on
            current_track: 0,
            track_step: 1,
            step_direction: 1,
            cmd_state: CmdState::Idle,
            multi_sector: false,
            buf: Vec::new(),
            transfer_len: 0,
            buf_pos: 0,
            byte_timer: 0,
            command_timer: 0,
            motor_spin_down: 0,
            intrq: false,
            nmi_pending: false,
            drive: 0,
            side: 0,
            density_single: false,
            reset_asserted: true,
            motor_on: false,
            index_counter: 0,
            index_pulse: false,
            index_interrupt_mode: IndexInterruptMode::None,
            type1_status: true,
            type1_spinup_done: false,
            pending_action: None,
            read_address_sector: 0,
            track_transfer_started: false,
            disc: None,
            weak_track_seed: 0x1357_9BDF,
            cmd_log: Vec::new(),
        }
    }

    pub fn insert_disc(&mut self, disc: DiscImage) {
        self.abort_current_command();
        self.track_step = disc.inferred_track_step();
        self.disc = Some(disc);
    }

    pub fn nmi_line_active(&self) -> bool {
        self.intrq || (self.status & ST_DRQ) != 0
    }

    pub fn eject_disc(&mut self) {
        self.abort_current_command();
        self.disc = None;
    }

    fn abort_current_command(&mut self) {
        self.cmd_state = CmdState::Idle;
        self.multi_sector = false;
        self.buf.clear();
        self.transfer_len = 0;
        self.buf_pos = 0;
        self.byte_timer = 0;
        self.command_timer = 0;
        self.pending_action = None;
        self.index_interrupt_mode = IndexInterruptMode::None;
        self.type1_status = true;
        self.type1_spinup_done = false;
        self.clear_intrq();
        self.track_transfer_started = false;
        self.status &= !(ST_BUSY | ST_DRQ | ST_LOST_DATA | ST_CRC_ERROR | ST_RNF | ST_RECORD_TYPE);
        self.data = 0;
        self.sector = 1;
    }

    pub fn reset(&mut self) {
        self.status = 0;
        self.motor_on = false;
        if self.current_track == 0 {
            self.status |= ST_TRACK0;
        }
        self.track = self.current_track;
        self.sector = 1;
        self.data = 0;
        self.cmd_state = CmdState::Idle;
        self.multi_sector = false;
        self.buf.clear();
        self.transfer_len = 0;
        self.buf_pos = 0;
        self.byte_timer = 0;
        self.command_timer = 0;
        self.motor_spin_down = 0;
        self.intrq = false;
        self.nmi_pending = false;
        self.drive = if (self.latch & 0x01) != 0 { 0 } else { 1 };
        self.side = (self.latch >> 2) & 1;
        self.density_single = (self.latch & 0x08) != 0;
        self.reset_asserted = (self.latch & 0x20) == 0;
        self.index_counter = 0;
        self.index_pulse = false;
        self.index_interrupt_mode = IndexInterruptMode::None;
        self.type1_status = true;
        self.type1_spinup_done = false;
        self.pending_action = None;
        self.read_address_sector = 0;
        self.track_transfer_started = false;
    }

    /// Write to FDC hardware latch at $FE80.
    ///
    /// Bit layout (BBC B WD1770 upgrade):
    ///   bit 0: drive 0 select (1 = selected)
    ///   bit 1: drive 1 select (1 = selected)
    ///   bit 2: side select    (0 = side 0, 1 = side 1)
    ///   bit 3: density        (0 = MFM/DD, 1 = FM/SD)
    ///   bit 5: WD1770 reset   (0 = reset asserted, 1 = running)
    pub fn write_latch(&mut self, val: u8) {
        let was_reset_asserted = self.reset_asserted;
        self.latch = val;
        self.trace(format!("control register now {:02x}", val));
        self.drive = if (val & 0x01) != 0 { 0 } else { 1 };
        self.side = (val >> 2) & 1;
        self.density_single = (val & 0x08) != 0;
        self.reset_asserted = (val & 0x20) == 0;
        if self.reset_asserted && !was_reset_asserted {
            self.reset();
        }
    }

    /// Read WD1770 register (offset 0–3 from $FE84).
    pub fn read(&mut self, reg: u8) -> u8 {
        match reg {
            0 => self.read_status(),
            1 => self.track,
            2 => self.sector,
            3 => self.read_data(),
            _ => 0xFF,
        }
    }

    /// Write WD1770 register (offset 0–3 from $FE84).
    pub fn write(&mut self, reg: u8, val: u8) {
        match reg {
            0 => self.execute_command(val),
            1 => {
                if self.status & ST_BUSY == 0 {
                    self.track = val;
                    self.trace(format!("track register now {}", val));
                }
            }
            2 => {
                if self.status & ST_BUSY == 0 {
                    self.sector = val;
                    self.trace(format!("sector register now {}", val));
                }
            }
            3 => self.write_data(val),
            _ => {}
        }
    }

    fn complete_type1(&mut self) {
        self.cmd_state = CmdState::Idle;
        self.multi_sector = false;
        self.type1_status = true;
        self.assert_intrq();
        self.trace_result_status();
    }

    fn read_status(&mut self) -> u8 {
        self.status &= !ST_MOTOR_ON;
        if self.motor_on {
            self.status |= ST_MOTOR_ON;
        }
        if self.type1_status {
            self.status &= !(ST_SPINUP_DONE | ST_TRACK0);
            if self.type1_spinup_done && self.motor_on {
                self.status |= ST_SPINUP_DONE;
            }
            if self.current_track == 0 {
                self.status |= ST_TRACK0;
            }
            self.status &= !ST_DRQ;
            if self.index_pulse {
                self.status |= ST_DRQ;
            }
        } else if matches!(self.cmd_state, CmdState::Idle) {
            self.status &= !ST_DRQ;
        }
        let s = self.status;
        self.intrq = false; // reading status clears INTRQ
        s
    }

    fn read_data(&mut self) -> u8 {
        let byte = self.data;
        let read_limit = if matches!(self.cmd_state, CmdState::Type2Read) {
            self.transfer_len.min(self.buf.len())
        } else {
            self.buf.len()
        };
        if matches!(
            self.cmd_state,
            CmdState::Type2Read | CmdState::ReadAddress | CmdState::ReadTrack
        ) {
            self.status &= !ST_DRQ;
            self.buf_pos += 1;
            if matches!(self.cmd_state, CmdState::ReadTrack) {
                if self.buf_pos >= read_limit {
                    self.schedule_type2_completion();
                }
                return byte;
            }
            if self.buf_pos >= read_limit {
                // All bytes transferred — sector read complete
                let was_read_address = matches!(self.cmd_state, CmdState::ReadAddress);
                if was_read_address {
                    self.status &= !ST_DRQ;
                    if self.physical_sector_has_header_crc_error(self.read_address_sector) {
                        self.status |= ST_CRC_ERROR;
                    }
                    if let Some(disc) = self.disc.as_ref() {
                        let sectors_per_track = disc.sectors_per_track().max(1);
                        self.read_address_sector =
                            self.read_address_sector.wrapping_add(1) % sectors_per_track;
                    }
                    self.sector = self.buf.first().copied().unwrap_or(self.sector);
                    self.schedule_type2_completion();
                    return byte;
                } else {
                    if self.current_sector_has_data_crc_error() {
                        self.status &= !ST_DRQ;
                        self.status |= ST_CRC_ERROR;
                        self.schedule_type2_completion();
                        return byte;
                    }
                    if self.multi_sector {
                        let next_sector = self.sector.wrapping_add(1);
                        let next_record = self.disc.as_ref().and_then(|d| {
                            d.find_track_record_matching_id(
                                self.access_track(),
                                self.side,
                                self.track,
                                next_sector,
                            )
                        });
                        let next_physical_sector = self.disc.as_ref().and_then(|d| {
                            d.find_sector_matching_id(
                                self.access_track(),
                                self.side,
                                self.track,
                                next_sector,
                            )
                        });
                        let next_data = self
                            .disc
                            .as_ref()
                            .and_then(|d| {
                                d.read_sector_matching_id(
                                    self.access_track(),
                                    self.side,
                                    self.track,
                                    next_sector,
                                )
                            })
                            .map(|s| s.to_vec());
                        if let (Some(physical_sector), Some(data)) =
                            (next_physical_sector, next_data)
                        {
                            let sectors_per_track = self
                                .disc
                                .as_ref()
                                .map(|disc| disc.sectors_per_track())
                                .unwrap_or(1);
                            self.sector = next_sector;
                            self.buf = data;
                            self.transfer_len = self
                                .current_sector_transfer_len()
                                .unwrap_or(self.buf.len())
                                .min(self.buf.len());
                            self.buf_pos = 0;
                            self.status = ST_BUSY;
                            self.status &= !ST_LOST_DATA;
                            self.cmd_state = CmdState::Type2Read;
                            self.nmi_pending = false;
                            self.byte_timer = next_record
                                .and_then(|record| self.rotational_delay_to_record_data(record))
                                .unwrap_or_else(|| {
                                    self.rotational_delay_to_sector(
                                        physical_sector,
                                        sectors_per_track,
                                    )
                                })
                                + self.byte_cycles();
                            return byte;
                        }
                        self.sector = next_sector;
                        self.status = ST_RNF;
                    } else {
                        self.status &= !ST_DRQ;
                        self.schedule_type2_completion();
                        return byte;
                    }
                    self.schedule_type2_completion();
                    return byte;
                }
            }
        }
        byte
    }

    fn write_data(&mut self, val: u8) {
        self.data = val;
        if !matches!(self.cmd_state, CmdState::Type2Write | CmdState::WriteTrack) {
            return;
        }
        self.status &= !ST_DRQ;

        if matches!(self.cmd_state, CmdState::WriteTrack) {
            if !self.write_track_append_byte(val) {
                self.status |= ST_LOST_DATA;
                self.status &= !ST_BUSY;
                self.cmd_state = CmdState::Idle;
                self.assert_intrq();
                return;
            }
            self.byte_timer = self.byte_cycles();
            return;
        }

        if self.buf_pos >= self.buf.len() {
            return;
        }
        self.buf[self.buf_pos] = val;
        self.buf_pos += 1;
        if self.buf_pos < self.buf.len() {
            self.byte_timer = self.byte_cycles();
            return;
        }

        match self.cmd_state {
            CmdState::Type2Write => {
                let Some(disc) = self.disc.as_mut() else {
                    self.status = ST_RNF;
                    self.cmd_state = CmdState::Idle;
                    self.intrq = true;
                    self.nmi_pending = true;
                    self.trace_result_status();
                    return;
                };
                if !disc.write_sector_by_header(
                    self.current_track,
                    self.side,
                    self.sector,
                    &self.buf,
                ) {
                    self.status = ST_RNF;
                    self.cmd_state = CmdState::Idle;
                    self.intrq = true;
                    self.nmi_pending = true;
                    self.trace_result_status();
                    return;
                }

                if self.multi_sector {
                    let next_sector = self.sector.wrapping_add(1);
                    let next_record = self.disc.as_ref().and_then(|d| {
                        d.find_track_record_matching_id(
                            self.access_track(),
                            self.side,
                            self.track,
                            next_sector,
                        )
                    });
                    let next_physical_sector = self.disc.as_ref().and_then(|d| {
                        d.find_sector_matching_id(
                            self.access_track(),
                            self.side,
                            self.track,
                            next_sector,
                        )
                    });
                    if let Some(physical_sector) = next_physical_sector {
                        let sectors_per_track = self
                            .disc
                            .as_ref()
                            .map(|disc| disc.sectors_per_track())
                            .unwrap_or(1);
                        self.sector = next_sector;
                        self.buf_pos = 0;
                        self.buf.fill(0);
                        self.transfer_len = self.buf.len();
                        self.status = ST_BUSY;
                        self.nmi_pending = false;
                        self.byte_timer = next_record
                            .and_then(|record| self.rotational_delay_to_record_data(record))
                            .unwrap_or_else(|| {
                                self.rotational_delay_to_sector(physical_sector, sectors_per_track)
                            })
                            + self.byte_cycles();
                    } else {
                        self.sector = next_sector;
                        self.status = ST_RNF;
                        self.cmd_state = CmdState::Idle;
                        self.intrq = true;
                        self.nmi_pending = true;
                        self.byte_timer = 0;
                        self.trace_result_status();
                    }
                } else {
                    self.cmd_state = CmdState::Idle;
                    self.status &= !ST_BUSY;
                    self.status &= !ST_DRQ;
                    self.intrq = true;
                    self.nmi_pending = true;
                    self.byte_timer = 0;
                    self.trace_result_status();
                }
            }
            CmdState::WriteTrack => {
                self.finish_write_track_rotation();
            }
            _ => {}
        }
    }

    fn execute_command(&mut self, cmd: u8) {
        if self.status & ST_BUSY != 0 && (cmd >> 4) != 0xD {
            return;
        }
        self.cmd_log.push(cmd);
        self.trace(format!(
            "command {:02x} tr {} sr {} dr {} cr {:02x} ptrk {} hpos {}",
            cmd,
            self.track,
            self.sector,
            self.data,
            self.latch,
            self.access_track(),
            self.index_counter
        ));
        self.intrq = false;
        self.nmi_pending = false;
        let was_motor_on = self.motor_on;
        self.motor_on = true;
        self.motor_spin_down = MOTOR_SPINDOWN_CYCLES;
        self.command_timer = 0;
        self.pending_action = None;
        self.type1_spinup_done = was_motor_on;

        if (cmd >> 4) != 0xD {
            self.status = if self.motor_on {
                ST_MOTOR_ON | ST_BUSY
            } else {
                ST_BUSY
            };
        }

        if (cmd >> 4) != 0xD && !self.reset_asserted && (cmd & 0x08) == 0 && !was_motor_on {
            self.status = ST_BUSY | ST_MOTOR_ON;
            self.pending_action = Some(PendingAction::SpinUp { command: cmd });
            self.command_timer = SPINUP_WAIT_CYCLES;
            self.type1_status = (cmd >> 4) <= 0x7;
            self.type1_spinup_done = false;
            return;
        }

        self.dispatch_command(cmd);
    }

    fn dispatch_command(&mut self, cmd: u8) {
        match cmd >> 4 {
            // Type I: Restore (seek to track 0)
            0x0 => {
                let completion = Type1Completion {
                    new_current_track: 0,
                    new_track: 0,
                    new_step_direction: -1,
                    status: ST_TRACK0,
                };
                self.begin_type1(completion, self.current_track.max(1), cmd);
            }
            // Type I: Seek (seek to track in data register)
            0x1 => {
                let register_track = self.track;
                let step_count = self.data.abs_diff(register_track);
                let new_step_direction = if self.data >= register_track { 1 } else { -1 };
                let new_current_track = if new_step_direction >= 0 {
                    self.current_track.saturating_add(step_count).min(79)
                } else {
                    self.current_track.saturating_sub(step_count)
                };
                let mut status = 0;
                if new_current_track == 0 {
                    status |= ST_TRACK0;
                }
                let completion = Type1Completion {
                    new_current_track,
                    new_track: self.data,
                    new_step_direction,
                    status,
                };
                self.begin_type1(completion, step_count.max(1), cmd);
            }
            // Type I: Step (2/3), Step In (4/5), Step Out (6/7)
            0x2 | 0x3 => {
                let new_current_track = if self.step_direction < 0 {
                    self.current_track.saturating_sub(1)
                } else {
                    self.current_track.saturating_add(1).min(79)
                };
                let new_track = if cmd & 0x10 != 0 {
                    new_current_track
                } else {
                    self.track
                };
                let mut status = 0;
                if new_current_track == 0 {
                    status |= ST_TRACK0;
                }
                let completion = Type1Completion {
                    new_current_track,
                    new_track,
                    new_step_direction: self.step_direction,
                    status,
                };
                self.begin_type1(completion, 1, cmd);
            }
            0x4 | 0x5 => {
                let new_current_track = self.current_track.saturating_add(1).min(79);
                let new_track = if cmd & 0x10 != 0 {
                    new_current_track
                } else {
                    self.track
                };
                let completion = Type1Completion {
                    new_current_track,
                    new_track,
                    new_step_direction: 1,
                    status: 0,
                };
                self.begin_type1(completion, 1, cmd);
            }
            0x6 | 0x7 => {
                let new_current_track = self.current_track.saturating_sub(1);
                let new_track = if cmd & 0x10 != 0 {
                    new_current_track
                } else {
                    self.track
                };
                let mut status = 0;
                if new_current_track == 0 {
                    status |= ST_TRACK0;
                }
                let completion = Type1Completion {
                    new_current_track,
                    new_track,
                    new_step_direction: -1,
                    status,
                };
                self.begin_type1(completion, 1, cmd);
            }
            // Type II: Read Sector (8/9)
            0x8 | 0x9 => self.do_read_sector((cmd & 0x10) != 0),
            // Type II: Write Sector — not supported
            0xA | 0xB => {
                self.do_write_sector((cmd & 0x10) != 0);
            }
            // Type III: Read Address
            0xC => {
                if !self.media_density_matches() {
                    self.type1_status = false;
                    self.status = ST_RNF;
                    self.intrq = true;
                    self.nmi_pending = true;
                    self.byte_timer = 0;
                    self.trace_result_status();
                    return;
                }
                let Some(disc) = self.disc.as_ref() else {
                    self.type1_status = false;
                    self.status = ST_RNF;
                    self.intrq = true;
                    self.nmi_pending = true;
                    self.byte_timer = 0;
                    self.trace_result_status();
                    return;
                };
                let sectors_per_track = disc.sectors_per_track();
                if sectors_per_track == 0
                    || disc.track_data(self.access_track(), self.side).is_none()
                {
                    self.type1_status = false;
                    self.status = ST_RNF;
                    self.intrq = true;
                    self.nmi_pending = true;
                    self.byte_timer = 0;
                    self.trace_result_status();
                    return;
                }
                let (physical_sector, header, delay) =
                    if let Some(record) = self.next_track_record_at_rotation() {
                        (
                            record.physical_sector,
                            record.header,
                            self.rotational_delay_to_record_id(&record)
                                .unwrap_or(self.byte_cycles()),
                        )
                    } else {
                        let physical_sector = self.current_rotational_sector(sectors_per_track);
                        let header =
                            self.read_address_header(physical_sector)
                                .unwrap_or(SectorHeader {
                                    track: self.current_track,
                                    side: self.side,
                                    sector: physical_sector,
                                    size_code: disc.sector_size_code(),
                                });
                        (
                            physical_sector,
                            header,
                            self.rotational_delay_to_sector(physical_sector, sectors_per_track),
                        )
                    };
                let mut crc =
                    self.id_crc_bytes(header.track, header.side, header.sector, header.size_code);
                if self.physical_sector_has_header_crc_error(physical_sector) {
                    crc[1] ^= 0xFF;
                }
                let id = [
                    header.track,
                    header.side,
                    header.sector,
                    header.size_code,
                    crc[0],
                    crc[1],
                ];
                self.buf = id.to_vec();
                self.transfer_len = self.buf.len();
                self.buf_pos = 0;
                self.status = ST_BUSY;
                self.cmd_state = CmdState::ReadAddress;
                self.nmi_pending = false;
                self.byte_timer = delay + self.byte_cycles();
            }
            // Type IV: Force Interrupt
            0xD => {
                self.cmd_state = CmdState::Idle;
                self.multi_sector = false;
                self.buf.clear();
                self.transfer_len = 0;
                self.byte_timer = 0;
                self.command_timer = 0;
                self.status = 0;
                self.index_interrupt_mode = IndexInterruptMode::None;
                self.pending_action = None;
                self.type1_status = true;
                self.type1_spinup_done = self.motor_on;
                self.track_transfer_started = false;
                let flags = cmd & 0x0F;
                if (flags & 0x01) != 0 {
                    self.index_interrupt_mode = IndexInterruptMode::Continuous;
                } else if (flags & 0x02) != 0 || (flags & 0x04) != 0 {
                    self.index_interrupt_mode = IndexInterruptMode::Once;
                }
                if (flags & 0x08) != 0 {
                    self.assert_intrq();
                    self.trace_result_status();
                }
            }
            // Type III: Read Track
            0xE => self.do_read_track(),
            // Type III: Write Track
            0xF => self.do_write_track(),
            _ => {}
        }
    }

    fn begin_type1(&mut self, completion: Type1Completion, distance: u8, cmd: u8) {
        self.cmd_state = CmdState::Idle;
        self.multi_sector = false;
        self.buf.clear();
        self.transfer_len = 0;
        self.buf_pos = 0;
        self.byte_timer = 0;
        self.status = ST_BUSY | ST_MOTOR_ON;
        self.type1_status = true;
        self.pending_action = Some(PendingAction::Type1Move {
            completion,
            settle: (cmd & 0x04) != 0,
            verify: (cmd & 0x04) != 0,
        });
        self.command_timer = self.step_rate_cycles(cmd) * u32::from(distance.max(1));
    }

    fn verify_track_id_on_current_track(&self, expected_track: u8) -> bool {
        let Some(disc) = self.disc.as_ref() else {
            return false;
        };
        let physical_track = self.access_track();
        if let Some(records) = disc.track_records(physical_track, self.side) {
            return records
                .iter()
                .any(|record| record.header.track == expected_track);
        }
        let sectors_per_track = disc.sectors_per_track();
        if sectors_per_track == 0 || disc.track_data(physical_track, self.side).is_none() {
            return false;
        }
        (0..sectors_per_track).any(|physical_sector| {
            disc.sector_header(physical_track, self.side, physical_sector)
                .map(|header| header.track == expected_track)
                .unwrap_or(false)
        })
    }

    fn media_density_matches(&self) -> bool {
        self.disc
            .as_ref()
            .and_then(|disc| disc.track_is_double_density(self.access_track(), self.side))
            .map(|is_mfm| is_mfm != self.density_single)
            .unwrap_or(true)
    }

    fn media_write_protected(&self) -> bool {
        self.disc
            .as_ref()
            .map(|disc| disc.is_write_protected())
            .unwrap_or(false)
    }

    fn current_sector_has_header_crc_error(&self) -> bool {
        if let Some(disc) = self.disc.as_ref() {
            if let Some(records) = disc.track_records(self.access_track(), self.side) {
                let mut any_match = false;
                let mut any_good = false;
                let mut any_bad = false;
                for record in records {
                    if record.header.track == self.track && record.header.sector == self.sector {
                        any_match = true;
                        any_bad |= record.bad_header_crc;
                        any_good |= !record.bad_header_crc;
                    }
                }
                if any_match {
                    return any_bad && !any_good;
                }
            }
            return disc
                .find_sector_matching_id(self.access_track(), self.side, self.track, self.sector)
                .map(|physical_sector| {
                    disc.sector_has_header_crc_error(
                        self.access_track(),
                        self.side,
                        physical_sector,
                    )
                })
                .unwrap_or(false);
        }
        false
    }

    fn current_sector_has_data_crc_error(&self) -> bool {
        self.current_track_record_matching_id()
            .filter(|record| !record.bad_header_crc)
            .map(|record| record.bad_data_crc)
            .or_else(|| {
                self.disc.as_ref().and_then(|disc| {
                    disc.find_sector_matching_id(
                        self.access_track(),
                        self.side,
                        self.track,
                        self.sector,
                    )
                    .and_then(|physical_sector| {
                        (!disc.sector_has_header_crc_error(
                            self.access_track(),
                            self.side,
                            physical_sector,
                        ))
                        .then(|| {
                            disc.sector_has_data_crc_error(
                                self.access_track(),
                                self.side,
                                physical_sector,
                            )
                        })
                    })
                })
            })
            .unwrap_or(false)
    }

    fn current_sector_has_deleted_data_mark(&self) -> bool {
        self.current_track_record_matching_id()
            .filter(|record| !record.bad_header_crc)
            .map(|record| record.deleted_data_mark)
            .or_else(|| {
                self.disc.as_ref().and_then(|disc| {
                    disc.find_sector_matching_id(
                        self.access_track(),
                        self.side,
                        self.track,
                        self.sector,
                    )
                    .and_then(|physical_sector| {
                        (!disc.sector_has_header_crc_error(
                            self.access_track(),
                            self.side,
                            physical_sector,
                        ))
                        .then(|| {
                            disc.sector_has_deleted_data_mark(
                                self.access_track(),
                                self.side,
                                physical_sector,
                            )
                        })
                    })
                })
            })
            .unwrap_or(false)
    }

    fn current_sector_transfer_len(&self) -> Option<usize> {
        self.current_track_record_matching_id()
            .filter(|record| !record.bad_header_crc)
            .map(|record| record.data_len)
            .or_else(|| {
                self.disc.as_ref().and_then(|disc| {
                    let physical_sector = disc.find_sector_matching_id(
                        self.access_track(),
                        self.side,
                        self.track,
                        self.sector,
                    )?;
                    if disc.sector_has_header_crc_error(
                        self.access_track(),
                        self.side,
                        physical_sector,
                    ) {
                        return None;
                    }
                    let header =
                        disc.sector_header(self.access_track(), self.side, physical_sector)?;
                    Some(match header.size_code & 0x03 {
                        0 => 128,
                        1 => 256,
                        2 => 512,
                        3 => 1024,
                        _ => 256,
                    })
                })
            })
    }

    fn current_sector_physical(&self) -> Option<u8> {
        self.current_track_record_matching_id()
            .filter(|record| !record.bad_header_crc)
            .map(|record| record.physical_sector)
            .or_else(|| {
                self.disc.as_ref().and_then(|disc| {
                    let physical_sector = disc.find_sector_matching_id(
                        self.access_track(),
                        self.side,
                        self.track,
                        self.sector,
                    )?;
                    (!disc.sector_has_header_crc_error(
                        self.access_track(),
                        self.side,
                        physical_sector,
                    ))
                    .then_some(physical_sector)
                })
            })
    }

    fn current_track_record_matching_id(&self) -> Option<TrackRecord> {
        let physical_track = self.access_track();
        self.disc
            .as_ref()
            .and_then(|disc| {
                disc.track_records(physical_track, self.side)
                    .and_then(|records| {
                        records
                            .iter()
                            .find(|record| {
                                record.header.track == self.track
                                    && record.header.sector == self.sector
                                    && !record.bad_header_crc
                            })
                            .or_else(|| {
                                records.iter().find(|record| {
                                    record.header.track == self.track
                                        && record.header.sector == self.sector
                                })
                            })
                    })
            })
            .cloned()
    }

    fn access_track(&self) -> u8 {
        let physical = u16::from(self.current_track) * u16::from(self.track_step);
        if let Some(disc) = self.disc.as_ref() {
            physical.min(u16::from(disc.track_count().saturating_sub(1))) as u8
        } else {
            physical.min(u16::from(u8::MAX)) as u8
        }
    }

    fn sector_slot_cycles(&self, sectors_per_track: u8) -> u32 {
        let sectors = u32::from(sectors_per_track.max(1));
        (INDEX_PULSE_PERIOD_CYCLES / sectors).max(1)
    }

    fn rotational_delay_to_sector(&self, physical_sector: u8, sectors_per_track: u8) -> u32 {
        let slot_cycles = self.sector_slot_cycles(sectors_per_track);
        let period = slot_cycles * u32::from(sectors_per_track.max(1));
        let current_phase = self.index_counter.min(period.saturating_sub(1));
        let target_phase = slot_cycles * u32::from(physical_sector);
        if target_phase >= current_phase {
            target_phase - current_phase
        } else {
            period - (current_phase - target_phase)
        }
    }

    fn rotational_delay_to_bit_offset(&self, bit_offset: usize, bit_length: usize) -> u32 {
        if bit_length == 0 {
            return 0;
        }
        let period = INDEX_PULSE_PERIOD_CYCLES as u64;
        let current_phase = u64::from(self.index_counter.min(INDEX_PULSE_PERIOD_CYCLES - 1));
        let current_bit = current_phase * bit_length as u64 / period;
        let target_bit = bit_offset.min(bit_length.saturating_sub(1)) as u64;
        let delta_bits = if target_bit >= current_bit {
            target_bit - current_bit
        } else {
            bit_length as u64 - (current_bit - target_bit)
        };
        ((delta_bits * period) / bit_length as u64) as u32
    }

    fn rotational_delay_to_record_data(&self, record: &TrackRecord) -> Option<u32> {
        let bit_length = self
            .disc
            .as_ref()?
            .track_bit_length(self.access_track(), self.side)?;
        Some(self.rotational_delay_to_bit_offset(record.data_pos_bit_offset, bit_length))
    }

    fn rotational_delay_to_record_id(&self, record: &TrackRecord) -> Option<u32> {
        let bit_length = self
            .disc
            .as_ref()?
            .track_bit_length(self.access_track(), self.side)?;
        Some(self.rotational_delay_to_bit_offset(record.id_pos_bit_offset, bit_length))
    }

    fn next_track_record_at_rotation(&self) -> Option<TrackRecord> {
        let disc = self.disc.as_ref()?;
        let records = disc.track_records(self.access_track(), self.side)?;
        records
            .iter()
            .min_by_key(|record| {
                self.rotational_delay_to_record_id(record)
                    .unwrap_or(u32::MAX)
            })
            .cloned()
    }

    fn current_rotational_sector(&self, sectors_per_track: u8) -> u8 {
        let slot_cycles = self.sector_slot_cycles(sectors_per_track);
        let sector = (self.index_counter / slot_cycles) as u8;
        sector.min(sectors_per_track.saturating_sub(1))
    }

    fn rotational_delay_to_next_index(&self) -> u32 {
        if self.index_counter == 0 {
            INDEX_PULSE_PERIOD_CYCLES
        } else {
            INDEX_PULSE_PERIOD_CYCLES - self.index_counter
        }
    }

    fn physical_sector_has_header_crc_error(&self, physical_sector: u8) -> bool {
        self.disc
            .as_ref()
            .map(|disc| {
                disc.sector_has_header_crc_error(self.access_track(), self.side, physical_sector)
            })
            .unwrap_or(false)
    }

    fn read_address_header(&self, physical_sector: u8) -> Option<SectorHeader> {
        self.disc
            .as_ref()
            .and_then(|disc| disc.sector_header(self.access_track(), self.side, physical_sector))
    }

    fn id_crc_bytes(&self, track: u8, side: u8, sector: u8, size_code: u8) -> [u8; 2] {
        let mut crc = if self.density_single { 0xFFFF } else { 0xCDB4 };
        for byte in [0xFE, track, side, sector, size_code] {
            crc = crc16_ccitt_add_byte(crc, byte);
        }
        [(crc >> 8) as u8, (crc & 0xFF) as u8]
    }

    fn data_crc_bytes(&self, data_mark: u8, data: &[u8]) -> [u8; 2] {
        let mut crc = if self.density_single { 0xFFFF } else { 0xCDB4 };
        crc = crc16_ccitt_add_byte(crc, data_mark);
        for &byte in data {
            crc = crc16_ccitt_add_byte(crc, byte);
        }
        [(crc >> 8) as u8, (crc & 0xFF) as u8]
    }

    fn revolution_byte_capacity(&self) -> usize {
        (INDEX_PULSE_PERIOD_CYCLES / self.byte_cycles()).max(1) as usize
    }

    fn append_track_byte(&mut self, byte: u8) -> bool {
        if self.buf.len() >= self.revolution_byte_capacity() {
            return false;
        }
        self.buf.push(byte);
        self.buf_pos = self.buf.len();
        true
    }

    fn current_write_track_crc_bytes(&self) -> Option<[u8; 2]> {
        let marker_pos = self
            .buf
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, &byte)| {
                matches!(byte, 0xFE | 0xFB | 0xF8).then_some((index, byte))
            })?;
        let (marker_index, marker) = marker_pos;
        let sync_count = if self.density_single { 0x00 } else { 0xA1 };
        let required_sync = if self.density_single { 0 } else { 3 };
        if required_sync != 0 {
            if marker_index < required_sync
                || self.buf[marker_index - required_sync..marker_index]
                    .iter()
                    .copied()
                    .any(|byte| byte != sync_count)
            {
                return None;
            }
        }
        let payload = &self.buf[marker_index + 1..];
        Some(if self.density_single {
            crc16_ccitt_fm_prefixed(marker, payload)
        } else {
            crc16_ccitt_prefixed(marker, payload)
        })
    }

    fn write_track_append_byte(&mut self, val: u8) -> bool {
        match val {
            0xF5 if !self.density_single => self.append_track_byte(0xA1),
            0xF6 if !self.density_single => self.append_track_byte(0xC2),
            0xF7 => {
                let Some(crc) = self.current_write_track_crc_bytes() else {
                    return false;
                };
                self.append_track_byte(crc[0]) && self.append_track_byte(crc[1])
            }
            _ => self.append_track_byte(val),
        }
    }

    fn finish_write_track_rotation(&mut self) {
        if self.disc.is_none() {
            self.status = ST_RNF;
            self.cmd_state = CmdState::Idle;
            self.assert_intrq();
            self.trace_result_status();
            return;
        }
        let track_bytes = self.buf.clone();
        let access_track = self.access_track();
        let ok = self
            .disc
            .as_mut()
            .map(|disc| disc.ingest_formatted_track_data(access_track, self.side, &track_bytes))
            .unwrap_or(false);
        if !ok {
            self.status = ST_RNF;
            self.cmd_state = CmdState::Idle;
            self.assert_intrq();
            self.trace_result_status();
            return;
        }
        self.track_transfer_started = false;
        self.schedule_type2_completion();
    }

    fn synthesize_track_bytes(&mut self, disc: &DiscImage) -> Option<Vec<u8>> {
        if let Some(track_bytes) = disc.formatted_track_data_for_read(
            self.access_track(),
            self.side,
            &mut self.weak_track_seed,
        ) {
            return Some(track_bytes);
        }

        let physical_sectors = disc
            .track_records(self.access_track(), self.side)
            .map(|records| {
                records
                    .iter()
                    .map(|record| record.physical_sector)
                    .collect::<Vec<_>>()
            })
            .filter(|records| !records.is_empty())
            .unwrap_or_else(|| (0..disc.sectors_per_track()).collect());
        if physical_sectors.is_empty() {
            return None;
        }

        let mut track = Vec::new();
        track.extend(std::iter::repeat_n(0x4E, GAP4A_LEN));
        if !self.density_single {
            track.extend([0xC2, 0xC2, 0xC2, 0xFC]);
            track.extend(std::iter::repeat_n(0x4E, GAP1_LEN));
        }

        for physical_sector in physical_sectors {
            let header = disc
                .sector_header(self.current_track, self.side, physical_sector)
                .or_else(|| disc.sector_header(self.access_track(), self.side, physical_sector))
                .unwrap_or(SectorHeader {
                    track: self.current_track,
                    side: self.side,
                    sector: physical_sector,
                    size_code: disc.sector_size_code(),
                });
            let data = disc.read_sector(self.access_track(), self.side, physical_sector)?;

            track.extend(std::iter::repeat_n(0x00, SYNC_LEN));
            if !self.density_single {
                track.extend([0xA1, 0xA1, 0xA1]);
            }
            track.push(0xFE);
            track.extend([header.track, header.side, header.sector, header.size_code]);
            let mut id_crc =
                self.id_crc_bytes(header.track, header.side, header.sector, header.size_code);
            if disc.sector_has_header_crc_error(self.access_track(), self.side, physical_sector) {
                id_crc[1] ^= 0xFF;
            }
            track.extend(id_crc);
            track.extend(std::iter::repeat_n(0x4E, GAP2_LEN));

            track.extend(std::iter::repeat_n(0x00, SYNC_LEN));
            if !self.density_single {
                track.extend([0xA1, 0xA1, 0xA1]);
            }
            let data_mark = if disc.sector_has_deleted_data_mark(
                self.access_track(),
                self.side,
                physical_sector,
            ) {
                0xF8
            } else {
                0xFB
            };
            track.push(data_mark);
            track.extend_from_slice(data);
            let mut data_crc = self.data_crc_bytes(data_mark, data);
            if disc.sector_has_data_crc_error(self.access_track(), self.side, physical_sector) {
                data_crc[1] ^= 0xFF;
            }
            track.extend(data_crc);
            track.extend(std::iter::repeat_n(0x4E, GAP3_LEN));
        }

        let revolution_len = self.revolution_byte_capacity();
        if track.len() < revolution_len {
            track.extend(std::iter::repeat_n(0x4E, revolution_len - track.len()));
        } else if track.len() > revolution_len {
            track.truncate(revolution_len);
        }

        Some(track)
    }

    fn do_read_sector(&mut self, multi_sector: bool) {
        if !self.media_density_matches() {
            self.type1_status = false;
            self.multi_sector = false;
            self.status = ST_RNF;
            self.intrq = true;
            self.nmi_pending = true;
            self.byte_timer = 0;
            return;
        }
        let Some(physical_sector) = self.current_sector_physical() else {
            let timeout_status = if self.current_sector_has_header_crc_error() {
                ST_RNF | ST_CRC_ERROR
            } else {
                ST_RNF
            };
            self.schedule_type2_search_timeout(timeout_status);
            return;
        };

        // Extract sector data before mutating self
        let sector_data = self
            .disc
            .as_ref()
            .and_then(|d| d.read_sector(self.access_track(), self.side, physical_sector))
            .map(|s| s.to_vec());

        match sector_data {
            Some(data) => {
                let track_record = self.current_track_record_matching_id();
                let sectors_per_track = self
                    .disc
                    .as_ref()
                    .map(|disc| disc.sectors_per_track())
                    .unwrap_or(1);
                self.type1_status = false;
                self.multi_sector = multi_sector;
                self.buf = data;
                self.transfer_len = self
                    .current_sector_transfer_len()
                    .unwrap_or(self.buf.len())
                    .min(self.buf.len());
                self.trace_sector_read(
                    physical_sector,
                    track_record.as_ref().map(|record| record.header),
                    self.transfer_len,
                    self.current_sector_has_header_crc_error(),
                    self.current_sector_has_data_crc_error(),
                    self.current_sector_has_deleted_data_mark(),
                    &self.buf,
                );
                self.buf_pos = 0;
                self.status = ST_BUSY;
                self.cmd_state = CmdState::Type2Read;
                self.nmi_pending = false;
                self.byte_timer = track_record
                    .as_ref()
                    .and_then(|record| self.rotational_delay_to_record_data(record))
                    .unwrap_or_else(|| {
                        self.rotational_delay_to_sector(physical_sector, sectors_per_track)
                    })
                    + self.byte_cycles();
            }
            None => {
                self.schedule_type2_search_timeout(ST_RNF);
            }
        }
    }

    fn do_write_sector(&mut self, multi_sector: bool) {
        let Some(disc) = self.disc.as_ref() else {
            self.type1_status = false;
            self.multi_sector = false;
            self.status = ST_RNF;
            self.intrq = true;
            self.nmi_pending = true;
            return;
        };
        if !self.media_density_matches() {
            self.type1_status = false;
            self.multi_sector = false;
            self.status = ST_RNF;
            self.intrq = true;
            self.nmi_pending = true;
            return;
        }
        if self.media_write_protected() {
            self.type1_status = false;
            self.multi_sector = false;
            self.status = ST_WPROT;
            self.intrq = true;
            self.nmi_pending = true;
            return;
        }
        let Some(physical_sector) = self.current_sector_physical() else {
            self.schedule_type2_search_timeout(ST_RNF);
            return;
        };
        self.type1_status = false;
        let sector_len = disc.sector_size();
        let sectors_per_track = disc.sectors_per_track();
        let track_record = self.current_track_record_matching_id();
        self.multi_sector = multi_sector;
        self.buf = vec![0u8; sector_len];
        self.transfer_len = self.buf.len();
        self.buf_pos = 0;
        self.status = ST_BUSY;
        self.cmd_state = CmdState::Type2Write;
        self.nmi_pending = false;
        self.byte_timer = track_record
            .as_ref()
            .and_then(|record| self.rotational_delay_to_record_data(record))
            .unwrap_or_else(|| self.rotational_delay_to_sector(physical_sector, sectors_per_track))
            + self.byte_cycles();
    }

    fn do_read_track(&mut self) {
        if !self.media_density_matches() {
            self.type1_status = false;
            self.status = ST_RNF;
            self.intrq = true;
            self.nmi_pending = true;
            self.byte_timer = 0;
            return;
        }

        let track_data = self.disc.as_ref().cloned();

        match track_data.and_then(|disc| self.synthesize_track_bytes(&disc)) {
            Some(data) => {
                self.type1_status = false;
                self.multi_sector = false;
                self.buf = data;
                self.transfer_len = self.buf.len();
                self.buf_pos = 0;
                self.status = ST_BUSY;
                self.cmd_state = CmdState::ReadTrack;
                self.track_transfer_started = false;
                self.nmi_pending = false;
                self.byte_timer = self.rotational_delay_to_next_index() + self.byte_cycles();
            }
            None => {
                self.type1_status = false;
                self.status = ST_RNF;
                self.intrq = true;
                self.nmi_pending = true;
                self.byte_timer = 0;
            }
        }
    }

    fn do_write_track(&mut self) {
        let Some(_disc) = self.disc.as_ref().cloned() else {
            self.type1_status = false;
            self.status = ST_RNF;
            self.assert_intrq();
            return;
        };
        if !self.media_density_matches() {
            self.type1_status = false;
            self.status = ST_RNF;
            self.assert_intrq();
            return;
        }
        if self.media_write_protected() {
            self.type1_status = false;
            self.status = ST_WPROT;
            self.assert_intrq();
            return;
        }
        self.type1_status = false;
        self.multi_sector = false;
        self.buf.clear();
        self.transfer_len = self.revolution_byte_capacity();
        self.buf_pos = 0;
        self.status = ST_BUSY;
        self.cmd_state = CmdState::WriteTrack;
        self.track_transfer_started = false;
        self.nmi_pending = false;
        self.byte_timer = self.rotational_delay_to_next_index() + self.byte_cycles();
    }

    fn byte_cycles(&self) -> u32 {
        if self.density_single {
            BYTE_CYCLES_FM
        } else {
            BYTE_CYCLES_MFM
        }
    }

    fn step_rate_cycles(&self, cmd: u8) -> u32 {
        STEP_RATE_CYCLES[(cmd & 0x03) as usize]
    }

    fn schedule_type2_search_timeout(&mut self, status: u8) {
        self.type1_status = false;
        self.multi_sector = false;
        self.cmd_state = CmdState::Idle;
        self.buf.clear();
        self.transfer_len = 0;
        self.buf_pos = 0;
        self.byte_timer = 0;
        self.status = ST_BUSY | ST_MOTOR_ON;
        self.pending_action = Some(PendingAction::TimedResult {
            status,
            type1_status: false,
        });
        self.command_timer = INDEX_PULSE_PERIOD_CYCLES * 5;
        self.clear_intrq();
    }

    fn schedule_type2_completion(&mut self) {
        let final_status = self.status & !(ST_BUSY | ST_DRQ);
        self.type1_status = false;
        self.multi_sector = false;
        self.cmd_state = CmdState::Idle;
        self.byte_timer = 0;
        self.pending_action = Some(PendingAction::TimedResult {
            status: final_status,
            type1_status: false,
        });
        self.command_timer = TYPE2_COMPLETE_CYCLES;
        self.clear_intrq();
    }

    fn finish_type1(&mut self, completion: Type1Completion) {
        self.current_track = completion.new_current_track;
        self.track = completion.new_track;
        self.step_direction = completion.new_step_direction;
        self.status = completion.status;
        self.complete_type1();
    }

    pub fn tick_cpu_cycle(&mut self) {
        if self.motor_on {
            self.index_counter = self.index_counter.wrapping_add(1);
            if self.index_counter >= INDEX_PULSE_PERIOD_CYCLES {
                self.index_counter = 0;
            }
            let was_index = self.index_pulse;
            self.index_pulse = self.index_counter < INDEX_PULSE_WIDTH_CYCLES;
            if !was_index && self.index_pulse {
                match self.index_interrupt_mode {
                    IndexInterruptMode::None => {}
                    IndexInterruptMode::Once => {
                        self.index_interrupt_mode = IndexInterruptMode::None;
                        self.assert_intrq();
                        self.trace_result_status();
                    }
                    IndexInterruptMode::Continuous => {
                        self.assert_intrq();
                        self.trace_result_status();
                    }
                }
                if matches!(self.cmd_state, CmdState::WriteTrack) && self.track_transfer_started {
                    self.finish_write_track_rotation();
                }
            }
        } else {
            self.index_counter = 0;
            self.index_pulse = false;
        }

        if self.motor_on && self.motor_spin_down > 0 {
            self.motor_spin_down -= 1;
            if self.motor_spin_down == 0 && matches!(self.cmd_state, CmdState::Idle) {
                self.motor_on = false;
            }
        }

        if self.command_timer > 0 {
            self.command_timer -= 1;
            if self.command_timer == 0 {
                match self.pending_action.take() {
                    Some(PendingAction::SpinUp { command }) => {
                        if (command >> 4) <= 0x7 {
                            self.type1_spinup_done = true;
                        }
                        self.dispatch_command(command);
                    }
                    Some(PendingAction::TimedResult {
                        status,
                        type1_status,
                    }) => {
                        self.status = status;
                        self.type1_status = type1_status;
                        self.cmd_state = CmdState::Idle;
                        self.assert_intrq();
                        self.trace_result_status();
                    }
                    Some(PendingAction::Type1Move {
                        completion,
                        settle,
                        verify,
                    }) => {
                        if settle {
                            self.pending_action = Some(PendingAction::Type1Settle(completion));
                            self.command_timer = SETTLE_CYCLES;
                        } else if verify {
                            self.pending_action = Some(PendingAction::Type1Verify(completion));
                            self.command_timer = INDEX_PULSE_PERIOD_CYCLES * 5;
                        } else {
                            self.finish_type1(completion);
                        }
                    }
                    Some(PendingAction::Type1Settle(completion)) => {
                        if self.verify_track_id_on_current_track(completion.new_track) {
                            self.finish_type1(completion);
                        } else {
                            self.pending_action = Some(PendingAction::Type1Verify(completion));
                            self.command_timer = INDEX_PULSE_PERIOD_CYCLES * 5;
                        }
                    }
                    Some(PendingAction::Type1Verify(mut completion)) => {
                        if !self.verify_track_id_on_current_track(completion.new_track) {
                            completion.status |= ST_RNF;
                        }
                        self.finish_type1(completion);
                    }
                    None => {}
                }
            }
        }

        if self.byte_timer == 0 {
            return;
        }
        self.byte_timer -= 1;
        if self.byte_timer != 0 {
            return;
        }

        match self.cmd_state {
            CmdState::Type2Read | CmdState::ReadAddress => {
                let read_limit = if matches!(self.cmd_state, CmdState::Type2Read) {
                    self.transfer_len.min(self.buf.len())
                } else {
                    self.buf.len()
                };
                if self.buf_pos >= read_limit {
                    return;
                }
                if self.status & ST_DRQ != 0 {
                    self.status |= ST_LOST_DATA;
                }
                if matches!(self.cmd_state, CmdState::Type2Read) && self.buf_pos == 0 {
                    self.status &= !ST_RECORD_TYPE;
                    if self.current_sector_has_deleted_data_mark() {
                        self.status |= ST_RECORD_TYPE;
                    }
                }
                self.data = self.buf[self.buf_pos];
                self.status |= ST_DRQ;
                self.nmi_pending = true;
                self.byte_timer = self.byte_cycles();
            }
            CmdState::ReadTrack => {
                if self.buf_pos >= self.buf.len() {
                    self.status &= !ST_DRQ;
                    return;
                }
                if self.status & ST_DRQ != 0 {
                    self.status |= ST_LOST_DATA;
                }
                self.track_transfer_started = true;
                self.data = self.buf[self.buf_pos];
                self.status |= ST_DRQ;
                self.nmi_pending = true;
                self.byte_timer = self.byte_cycles();
            }
            CmdState::Type2Write | CmdState::WriteTrack => {
                if self.status & ST_DRQ != 0 {
                    self.status |= ST_LOST_DATA;
                    self.status &= !ST_BUSY;
                    self.cmd_state = CmdState::Idle;
                    self.assert_intrq();
                } else {
                    self.track_transfer_started = true;
                    self.status |= ST_DRQ;
                    self.nmi_pending = true;
                    self.byte_timer = self.byte_cycles();
                }
            }
            CmdState::Idle => {}
        }
    }

    pub fn is_quiescent(&self) -> bool {
        matches!(self.cmd_state, CmdState::Idle)
            && !self.motor_on
            && self.byte_timer == 0
            && self.command_timer == 0
            && self.motor_spin_down == 0
            && matches!(self.index_interrupt_mode, IndexInterruptMode::None)
    }
}

fn crc16_ccitt_add_byte(mut crc: u16, mut byte: u8) -> u16 {
    for _ in 0..8 {
        let bit = byte & 0x80;
        let bit_test = (crc & 0x8000) ^ ((bit as u16) << 8);
        crc = crc.wrapping_shl(1);
        if bit_test != 0 {
            crc ^= 0x1021;
        }
        byte <<= 1;
    }
    crc
}

fn crc16_ccitt_prefixed(prefix: u8, bytes: &[u8]) -> [u8; 2] {
    let mut crc = 0xCDB4;
    crc = crc16_ccitt_add_byte(crc, prefix);
    for &byte in bytes {
        crc = crc16_ccitt_add_byte(crc, byte);
    }
    [(crc >> 8) as u8, crc as u8]
}

fn crc16_ccitt_fm_prefixed(prefix: u8, bytes: &[u8]) -> [u8; 2] {
    let mut crc = 0xFFFF;
    crc = crc16_ccitt_add_byte(crc, prefix);
    for &byte in bytes {
        crc = crc16_ccitt_add_byte(crc, byte);
    }
    [(crc >> 8) as u8, crc as u8]
}

#[cfg(test)]
mod tests {
    use super::{
        CmdState, ST_BUSY, ST_CRC_ERROR, ST_DRQ, ST_LOST_DATA, ST_MOTOR_ON, ST_RECORD_TYPE, ST_RNF,
        ST_WPROT, SectorHeader, Wd1770,
    };
    use crate::disc::DiscImage;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    fn make_temp_path(suffix: &str) -> PathBuf {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("bbc_wd1770_{now}_{seq}{suffix}"))
    }

    fn make_ssd_disc() -> DiscImage {
        let path = make_temp_path(".ssd");
        fs::write(&path, vec![0u8; 204_800]).expect("write temp ssd");
        let disc = DiscImage::load(&path).expect("load temp ssd");
        fs::remove_file(&path).ok();
        disc
    }

    fn make_ssd_disc_with_first_sector_marker(marker: u8) -> DiscImage {
        let path = make_temp_path(".ssd");
        let mut data = vec![0u8; 204_800];
        data[0] = marker;
        fs::write(&path, data).expect("write temp ssd");
        let disc = DiscImage::load(&path).expect("load temp ssd");
        fs::remove_file(&path).ok();
        disc
    }

    fn make_adl_disc() -> DiscImage {
        let path = make_temp_path(".adl");
        fs::write(&path, vec![0u8; 655_360]).expect("write temp adl");
        let disc = DiscImage::load(&path).expect("load temp adl");
        fs::remove_file(&path).ok();
        disc
    }

    fn make_write_protected_ssd_disc() -> DiscImage {
        let path = make_temp_path(".ssd");
        fs::write(&path, vec![0u8; 204_800]).expect("write temp ssd");
        let mut perms = fs::metadata(&path).expect("metadata").permissions();
        perms.set_readonly(true);
        fs::set_permissions(&path, perms).expect("set readonly");
        let disc = DiscImage::load(&path).expect("load temp ssd");
        let mut perms = fs::metadata(&path).expect("metadata").permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        {
            perms.set_readonly(false);
        }
        fs::set_permissions(&path, perms).ok();
        fs::remove_file(&path).ok();
        disc
    }

    fn service_transfer(fdc: &mut Wd1770) {
        let mut guard = 0usize;
        while !matches!(fdc.cmd_state, CmdState::Idle) && guard < 2_000_000 {
            if fdc.status & ST_DRQ != 0 {
                match fdc.cmd_state {
                    CmdState::Type2Read | CmdState::ReadAddress | CmdState::ReadTrack => {
                        let _ = fdc.read(3);
                    }
                    CmdState::Type2Write | CmdState::WriteTrack => {
                        fdc.write(3, fdc.buf_pos as u8);
                    }
                    CmdState::Idle => {}
                }
            } else {
                fdc.tick_cpu_cycle();
            }
            guard += 1;
        }
        assert!(guard < 2_000_000, "transfer did not complete");
    }

    fn wait_for_drq(fdc: &mut Wd1770, limit: usize) {
        let mut guard = 0usize;
        while fdc.status & ST_DRQ == 0 && guard < limit {
            fdc.tick_cpu_cycle();
            guard += 1;
        }
        assert!(fdc.status & ST_DRQ != 0, "DRQ was not raised");
    }

    fn write_track_stream(fdc: &mut Wd1770, stream: &[u8]) {
        let mut written = 0usize;
        let mut guard = 0usize;
        while !matches!(fdc.cmd_state, CmdState::Idle) && guard < 4_000_000 {
            if fdc.status & ST_DRQ != 0 && written < stream.len() {
                fdc.write(3, stream[written]);
                written += 1;
            } else {
                fdc.tick_cpu_cycle();
            }
            guard += 1;
        }
        assert!(guard < 4_000_000, "write track did not complete");
        assert!(written >= stream.len().saturating_sub(1));
    }

    #[test]
    fn acorn_latch_bit5_is_reset_not_nmi_enable() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc());

        fdc.write_latch(0x29);
        assert!(!fdc.reset_asserted);

        fdc.write(1, 12);
        assert_eq!(fdc.track, 12);

        fdc.write_latch(0x01);
        assert!(fdc.reset_asserted);
        assert_eq!(fdc.track, fdc.current_track);
        assert_eq!(fdc.track, 0);
        assert!(!fdc.nmi_pending);
        assert!(!fdc.intrq);
    }

    #[test]
    fn read_sector_raises_nmi_when_controller_running() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc());

        // Drive 0 selected, reset released.
        fdc.write_latch(0x29);
        assert!(!fdc.reset_asserted);

        fdc.write(1, 0);
        fdc.write(2, 0);
        fdc.write(0, 0x88);

        wait_for_drq(&mut fdc, 2_000_000);
        assert_ne!(fdc.read(0) & ST_DRQ, 0);
        assert!(fdc.nmi_pending);
    }

    #[test]
    fn replacing_disc_clears_transfer_state_and_reads_new_media() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc_with_first_sector_marker(0x11));
        fdc.write_latch(0x29);
        fdc.write(1, 0);
        fdc.write(2, 0);
        fdc.write(0, 0x88);

        wait_for_drq(&mut fdc, 2_000_000);
        assert_eq!(fdc.read(3), 0x11);
        assert!(matches!(fdc.cmd_state, CmdState::Type2Read));

        fdc.insert_disc(make_ssd_disc_with_first_sector_marker(0x22));

        assert!(matches!(fdc.cmd_state, CmdState::Idle));
        assert_eq!(fdc.read(0) & ST_BUSY, 0);
        assert!(!fdc.nmi_pending);

        fdc.write(1, 0);
        fdc.write(2, 0);
        fdc.write(0, 0x88);
        wait_for_drq(&mut fdc, 2_000_000);
        assert_eq!(fdc.read(3), 0x22);
    }

    #[test]
    fn status_bit7_tracks_motor_state() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc());
        fdc.write_latch(0x29);
        assert_eq!(fdc.read(0) & ST_MOTOR_ON, 0);

        fdc.write(0, 0x00);

        let status = fdc.read(0);
        assert_ne!(status & ST_MOTOR_ON, 0);
    }

    #[test]
    fn sector_register_resets_to_one() {
        let mut fdc = Wd1770::new();
        assert_eq!(fdc.sector, 1);
        fdc.write_latch(0x29);
        fdc.write(2, 7);
        assert_eq!(fdc.sector, 7);
        fdc.write_latch(0x01);
        assert_eq!(fdc.sector, 1);
    }

    #[test]
    fn latch_decodes_drive_side_and_density_bits() {
        let mut fdc = Wd1770::new();
        fdc.write_latch(0x2D);
        assert_eq!(fdc.drive, 0);
        assert_eq!(fdc.side, 1);
        assert!(fdc.density_single);

        fdc.write_latch(0x22);
        assert_eq!(fdc.drive, 1);
        assert_eq!(fdc.side, 0);
        assert!(!fdc.density_single);
    }

    #[test]
    fn read_address_copies_header_track_to_sector_register() {
        let path = make_temp_path(".ssd");
        let sidecar_path = PathBuf::from(format!("{}.proton.json", path.display()));
        fs::write(&path, vec![0u8; 204_800]).expect("write temp ssd");
        fs::write(
            &sidecar_path,
            r#"{
  "sectors": [
    {
      "track": 0,
      "side": 0,
      "sector": 0,
      "header_track": 7
    }
  ]
}"#,
        )
        .expect("write metadata");
        let disc = DiscImage::load(&path).expect("load temp ssd");
        fs::remove_file(&sidecar_path).ok();
        let mut perms = fs::metadata(&path).expect("metadata").permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        {
            perms.set_readonly(false);
        }
        fs::set_permissions(&path, perms).ok();
        fs::remove_file(&path).ok();

        let mut fdc = Wd1770::new();
        fdc.insert_disc(disc);
        fdc.write_latch(0x29);
        fdc.current_track = 0;
        fdc.track = 0;
        fdc.sector = 5;

        fdc.write(0, 0xC8);
        service_transfer(&mut fdc);

        assert_eq!(fdc.sector, 7);
    }

    #[test]
    fn read_address_rotates_sector_ids_and_reports_size_code() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc());
        fdc.write_latch(0x29);
        fdc.current_track = 3;
        fdc.track = 3;

        fdc.write(0, 0xC8);
        wait_for_drq(&mut fdc, 2_000_000);
        assert_eq!(fdc.read(3), 3);
        for _ in 0..super::BYTE_CYCLES_FM {
            fdc.tick_cpu_cycle();
        }
        assert_eq!(fdc.read(3), 0);
        for _ in 0..super::BYTE_CYCLES_FM {
            fdc.tick_cpu_cycle();
        }
        assert_eq!(fdc.read(3), 0);
        for _ in 0..super::BYTE_CYCLES_FM {
            fdc.tick_cpu_cycle();
        }
        assert_eq!(fdc.read(3), 1);
        service_transfer(&mut fdc);

        for _ in 0..(super::INDEX_PULSE_PERIOD_CYCLES / 10) {
            fdc.tick_cpu_cycle();
        }
        fdc.write(0, 0xC8);
        wait_for_drq(&mut fdc, 2_000_000);
        assert_eq!(fdc.read(3), 3);
        for _ in 0..super::BYTE_CYCLES_FM {
            fdc.tick_cpu_cycle();
        }
        assert_eq!(fdc.read(3), 0);
        for _ in 0..super::BYTE_CYCLES_FM {
            fdc.tick_cpu_cycle();
        }
        assert_eq!(fdc.read(3), 1);
    }

    #[test]
    fn type2_read_completion_is_delayed_after_last_byte() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc());
        fdc.write_latch(0x29);
        fdc.current_track = 0;
        fdc.track = 0;
        fdc.sector = 0;

        fdc.write(0, 0x88);

        wait_for_drq(&mut fdc, 2_000_000);
        for _ in 1..256 {
            assert_eq!(fdc.status & ST_BUSY, ST_BUSY);
            let _ = fdc.read(3);
            wait_for_drq(&mut fdc, 2_000_000);
        }

        assert_eq!(fdc.status & ST_BUSY, ST_BUSY);
        assert_eq!(fdc.intrq, false);
        let _ = fdc.read(3);

        assert_eq!(fdc.status & ST_DRQ, 0);
        assert_eq!(fdc.status & ST_BUSY, ST_BUSY);
        assert_eq!(fdc.intrq, false);

        for _ in 0..(super::TYPE2_COMPLETE_CYCLES - 1) {
            fdc.tick_cpu_cycle();
            assert_eq!(fdc.status & ST_BUSY, ST_BUSY);
            assert_eq!(fdc.intrq, false);
        }
        fdc.tick_cpu_cycle();

        assert_eq!(fdc.status & ST_BUSY, 0);
        assert_eq!(fdc.intrq, true);
    }

    #[test]
    fn read_sector_reports_header_crc_error_as_rnf_and_crc() {
        let mut disc = make_ssd_disc();
        assert!(disc.mark_sector_header_crc_error(0, 0, 0));
        let mut fdc = Wd1770::new();
        fdc.insert_disc(disc);
        fdc.write_latch(0x29);
        fdc.write(1, 0);
        fdc.write(2, 0);

        fdc.write(0, 0x88);

        assert_eq!(fdc.status, ST_BUSY | ST_MOTOR_ON);
        let mut guard = 0usize;
        while (fdc.pending_action.is_some() || !fdc.intrq)
            && guard < (super::INDEX_PULSE_PERIOD_CYCLES as usize * 8)
        {
            fdc.tick_cpu_cycle();
            guard += 1;
        }
        assert!(fdc.pending_action.is_none());
        assert!(fdc.intrq);

        assert_eq!(fdc.status, ST_RNF | ST_CRC_ERROR);
        assert!(fdc.intrq);
        assert!(fdc.nmi_pending);
    }

    #[test]
    fn read_sector_skips_bad_header_crc_if_later_duplicate_id_is_valid() {
        let path = make_temp_path(".ssd");
        let sidecar_path = PathBuf::from(format!("{}.proton.json", path.display()));
        let mut data = vec![0u8; 204_800];
        data[256] = 0x5A;
        fs::write(&path, data).expect("write temp ssd");
        fs::write(
            &sidecar_path,
            r#"{
  "sectors": [
    {
      "track": 0,
      "side": 0,
      "sector": 0,
      "header_track": 0,
      "header_sector": 7,
      "bad_header_crc": true
    },
    {
      "track": 0,
      "side": 0,
      "sector": 1,
      "header_track": 0,
      "header_sector": 7
    }
  ]
}"#,
        )
        .expect("write metadata");
        let disc = DiscImage::load(&path).expect("load temp ssd");
        fs::remove_file(&sidecar_path).ok();
        let mut perms = fs::metadata(&path).expect("metadata").permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        {
            perms.set_readonly(false);
        }
        fs::set_permissions(&path, perms).ok();
        fs::remove_file(&path).ok();

        let mut fdc = Wd1770::new();
        fdc.insert_disc(disc);
        fdc.write_latch(0x29);
        fdc.write(1, 0);
        fdc.write(2, 7);

        fdc.write(0, 0x88);

        wait_for_drq(&mut fdc, 2_000_000);
        assert_eq!(fdc.read(3), 0x5A);
        service_transfer(&mut fdc);
        assert_eq!(fdc.status & (ST_RNF | ST_CRC_ERROR), 0);
    }

    #[test]
    fn read_sector_sets_crc_error_after_data_transfer() {
        let mut disc = make_ssd_disc();
        assert!(disc.mark_sector_data_crc_error(0, 0, 0));
        let mut fdc = Wd1770::new();
        fdc.insert_disc(disc);
        fdc.write_latch(0x29);
        fdc.write(1, 0);
        fdc.write(2, 0);

        fdc.write(0, 0x88);
        service_transfer(&mut fdc);

        assert_ne!(fdc.read(0) & ST_CRC_ERROR, 0);
    }

    #[test]
    fn read_sector_sets_record_type_for_deleted_data_mark() {
        let mut disc = make_ssd_disc();
        assert!(disc.mark_sector_deleted_data_mark(0, 0, 0));
        let mut fdc = Wd1770::new();
        fdc.insert_disc(disc);
        fdc.write_latch(0x29);
        fdc.write(1, 0);
        fdc.write(2, 0);

        fdc.write(0, 0x88);

        wait_for_drq(&mut fdc, 2_000_000);
        assert_ne!(fdc.read(0) & ST_RECORD_TYPE, 0);
    }

    #[test]
    fn read_sector_clears_record_type_for_normal_sector() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc());
        fdc.write_latch(0x29);
        fdc.write(1, 0);
        fdc.write(2, 0);

        fdc.write(0, 0x88);

        assert_eq!(fdc.read(0) & ST_RECORD_TYPE, 0);
    }

    #[test]
    fn read_sector_matches_logical_header_sector_ids() {
        let path = make_temp_path(".ssd");
        let sidecar_path = PathBuf::from(format!("{}.proton.json", path.display()));
        let mut data = vec![0u8; 204_800];
        data[3 * 256] = 0xA7;
        fs::write(&path, data).expect("write temp ssd");
        fs::write(
            &sidecar_path,
            r#"{
  "sectors": [
    {
      "track": 0,
      "side": 0,
      "sector": 3,
      "header_sector": 9
    }
  ]
}"#,
        )
        .expect("write metadata");
        let disc = DiscImage::load(&path).expect("load remapped disc");
        fs::remove_file(&sidecar_path).ok();
        fs::remove_file(&path).ok();

        let mut fdc = Wd1770::new();
        fdc.insert_disc(disc);
        fdc.write_latch(0x29);
        fdc.write(1, 0);
        fdc.write(2, 9);

        fdc.write(0, 0x88);

        wait_for_drq(&mut fdc, 2_000_000);
        assert_eq!(fdc.read(3), 0xA7);
    }

    #[test]
    fn read_sector_matches_id_track_field_on_current_physical_track() {
        let path = make_temp_path(".ssd");
        let sidecar_path = PathBuf::from(format!("{}.proton.json", path.display()));
        let mut data = vec![0u8; 204_800];
        let physical_track = 2usize;
        let physical_sector = 3usize;
        let offset = (physical_track * 10 + physical_sector) * 256;
        data[offset] = 0x42;
        fs::write(&path, data).expect("write temp ssd");
        fs::write(
            &sidecar_path,
            r#"{
  "sectors": [
    {
      "track": 2,
      "side": 0,
      "sector": 3,
      "header_track": 38,
      "header_side": 5,
      "header_sector": 246,
      "header_size_code": 0
    }
  ]
}"#,
        )
        .expect("write metadata");
        let disc = DiscImage::load(&path).expect("load remapped disc");
        fs::remove_file(&sidecar_path).ok();
        fs::remove_file(&path).ok();

        let mut fdc = Wd1770::new();
        fdc.insert_disc(disc);
        fdc.write_latch(0x29);
        fdc.current_track = 2;
        fdc.write(1, 38);
        fdc.write(2, 0xF6);

        fdc.write(0, 0x88);

        wait_for_drq(&mut fdc, 2_000_000);
        assert_eq!(fdc.read(3), 0x42);
    }

    #[test]
    fn missing_sector_read_times_out_after_search_window() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc());
        fdc.write_latch(0x29);
        fdc.current_track = 0;
        fdc.write(1, 0);
        fdc.write(2, 0xF6);

        fdc.write(0, 0x88);

        assert_eq!(fdc.status & ST_BUSY, ST_BUSY);
        for _ in 0..(super::INDEX_PULSE_PERIOD_CYCLES * 5 - 1) {
            assert_eq!(fdc.intrq, false);
            fdc.tick_cpu_cycle();
        }
        assert_eq!(fdc.intrq, false);
        fdc.tick_cpu_cycle();

        assert_eq!(fdc.intrq, true);
        assert_eq!(fdc.status & ST_BUSY, 0);
        assert_eq!(fdc.status & ST_RNF, ST_RNF);
    }

    #[test]
    fn read_sector_uses_header_size_code_for_transfer_length() {
        let path = make_temp_path(".ssd");
        let sidecar_path = PathBuf::from(format!("{}.proton.json", path.display()));
        let mut data = vec![0u8; 204_800];
        let physical_track = 2usize;
        let physical_sector = 3usize;
        let offset = (physical_track * 10 + physical_sector) * 256;
        for index in 0..128usize {
            data[offset + index] = index as u8;
        }
        fs::write(&path, data).expect("write temp ssd");
        fs::write(
            &sidecar_path,
            r#"{
  "sectors": [
    {
      "track": 2,
      "side": 0,
      "sector": 3,
      "header_track": 38,
      "header_side": 5,
      "header_sector": 246,
      "header_size_code": 0,
      "bad_data_crc": true
    }
  ]
}"#,
        )
        .expect("write metadata");
        let disc = DiscImage::load(&path).expect("load remapped disc");
        fs::remove_file(&sidecar_path).ok();
        fs::remove_file(&path).ok();

        let mut fdc = Wd1770::new();
        fdc.insert_disc(disc);
        fdc.write_latch(0x29);
        fdc.current_track = 2;
        fdc.write(1, 38);
        fdc.write(2, 0xF6);

        fdc.write(0, 0x88);
        service_transfer(&mut fdc);

        assert_eq!(fdc.buf_pos, 128);
        assert_ne!(fdc.read(0) & ST_CRC_ERROR, 0);
    }

    #[test]
    fn missing_sector_write_times_out_after_search_window() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc());
        fdc.write_latch(0x29);
        fdc.current_track = 0;
        fdc.write(1, 0);
        fdc.write(2, 0xF6);

        fdc.write(0, 0xA8);

        assert_eq!(fdc.status & ST_BUSY, ST_BUSY);
        for _ in 0..(super::INDEX_PULSE_PERIOD_CYCLES * 5 - 1) {
            assert_eq!(fdc.intrq, false);
            fdc.tick_cpu_cycle();
        }
        assert_eq!(fdc.intrq, false);
        fdc.tick_cpu_cycle();

        assert_eq!(fdc.intrq, true);
        assert_eq!(fdc.status & ST_BUSY, 0);
        assert_eq!(fdc.status & ST_RNF, ST_RNF);
    }

    #[test]
    fn read_address_reports_header_fields_from_metadata() {
        let path = make_temp_path(".ssd");
        let sidecar_path = PathBuf::from(format!("{}.proton.json", path.display()));
        fs::write(&path, vec![0u8; 204_800]).expect("write temp ssd");
        fs::write(
            &sidecar_path,
            r#"{
  "sectors": [
    {
      "track": 0,
      "side": 0,
      "sector": 0,
      "header_track": 5,
      "header_side": 1,
      "header_sector": 7,
      "header_size_code": 2
    }
  ]
}"#,
        )
        .expect("write metadata");
        let disc = DiscImage::load(&path).expect("load remapped disc");
        fs::remove_file(&sidecar_path).ok();
        fs::remove_file(&path).ok();

        let mut fdc = Wd1770::new();
        fdc.insert_disc(disc);
        fdc.write_latch(0x29);
        fdc.write(0, 0xC8);

        wait_for_drq(&mut fdc, 2_000_000);
        assert_eq!(fdc.read(3), 5);
        for _ in 0..super::BYTE_CYCLES_FM {
            fdc.tick_cpu_cycle();
        }
        assert_eq!(fdc.read(3), 1);
        for _ in 0..super::BYTE_CYCLES_FM {
            fdc.tick_cpu_cycle();
        }
        assert_eq!(fdc.read(3), 7);
        for _ in 0..super::BYTE_CYCLES_FM {
            fdc.tick_cpu_cycle();
        }
        assert_eq!(fdc.read(3), 2);
    }

    #[test]
    fn read_address_sets_crc_error_for_bad_header_crc() {
        let mut disc = make_ssd_disc();
        assert!(disc.mark_sector_header_crc_error(0, 0, 0));
        let mut fdc = Wd1770::new();
        fdc.insert_disc(disc);
        fdc.write_latch(0x29);

        fdc.write(0, 0xC8);
        service_transfer(&mut fdc);

        assert_ne!(fdc.read(0) & ST_CRC_ERROR, 0);
    }

    #[test]
    fn read_sector_reports_rnf_on_density_mismatch() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_adl_disc());
        fdc.write_latch(0x29);
        fdc.write(1, 0);
        fdc.write(2, 0);

        fdc.write(0, 0x88);

        assert_eq!(fdc.status, ST_RNF);
        assert!(fdc.intrq);
        assert!(fdc.nmi_pending);
    }

    #[test]
    fn write_sector_reports_write_protect() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_write_protected_ssd_disc());
        fdc.write_latch(0x29);
        fdc.write(1, 0);
        fdc.write(2, 0);

        fdc.write(0, 0xA8);

        assert_eq!(fdc.status, ST_WPROT);
        assert!(fdc.intrq);
        assert!(fdc.nmi_pending);
        assert!(matches!(fdc.cmd_state, CmdState::Idle));
    }

    #[test]
    fn step_command_moves_head_without_updating_track_register() {
        let mut fdc = Wd1770::new();
        fdc.write_latch(0x29);
        fdc.current_track = 10;
        fdc.track = 10;
        fdc.step_direction = -1;

        fdc.write(0, 0x28);
        for _ in 0..super::STEP_RATE_CYCLES[0] {
            fdc.tick_cpu_cycle();
        }

        assert_eq!(fdc.current_track, 9);
        assert_eq!(fdc.track, 10);
    }

    #[test]
    fn step_in_with_update_changes_track_register() {
        let mut fdc = Wd1770::new();
        fdc.write_latch(0x29);
        fdc.current_track = 10;
        fdc.track = 10;

        fdc.write(0, 0x58);
        for _ in 0..super::STEP_RATE_CYCLES[0] {
            fdc.tick_cpu_cycle();
        }

        assert_eq!(fdc.current_track, 11);
        assert_eq!(fdc.track, 11);
    }

    #[test]
    fn type1_verify_sets_seek_error_when_target_track_missing() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc());
        fdc.write_latch(0x29);
        fdc.current_track = 79;
        fdc.track = 79;
        fdc.data = 90;

        fdc.write(0, 0x1C);
        for _ in 0..(super::STEP_RATE_CYCLES[0] * 11
            + super::SETTLE_CYCLES
            + super::INDEX_PULSE_PERIOD_CYCLES * 5)
        {
            fdc.tick_cpu_cycle();
        }

        assert_ne!(fdc.read(0) & ST_RNF, 0);
    }

    #[test]
    fn type1_verify_checks_on_disc_id_after_seek_completes() {
        let path = make_temp_path(".ssd");
        let sidecar_path = PathBuf::from(format!("{}.proton.json", path.display()));
        fs::write(&path, vec![0u8; 204_800]).expect("write temp ssd");
        fs::write(
            &sidecar_path,
            r#"{
  "sectors": [
    {
      "track": 10,
      "side": 0,
      "sector": 0,
      "header_track": 9
    }
  ]
}"#,
        )
        .expect("write metadata");
        let disc = DiscImage::load(&path).expect("load remapped disc");
        fs::remove_file(&sidecar_path).ok();
        fs::remove_file(&path).ok();

        let mut fdc = Wd1770::new();
        fdc.insert_disc(disc);
        fdc.write_latch(0x29);
        fdc.current_track = 0;
        fdc.track = 0;
        fdc.data = 10;

        fdc.write(0, 0x1C);
        assert_eq!(
            fdc.read(0) & ST_RNF,
            0,
            "verify result should not be decided immediately"
        );

        for _ in 0..(super::STEP_RATE_CYCLES[0] * 10
            + super::SETTLE_CYCLES
            + super::INDEX_PULSE_PERIOD_CYCLES * 5)
        {
            fdc.tick_cpu_cycle();
        }

        assert_ne!(fdc.read(0) & ST_RNF, 0);
    }

    #[test]
    fn read_sector_single_does_not_increment_sector_register() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc());
        fdc.write_latch(0x29);
        fdc.write(1, 0);
        fdc.write(2, 0);
        fdc.write(0, 0x88);
        service_transfer(&mut fdc);

        assert_eq!(fdc.sector, 0);
    }

    #[test]
    fn read_sector_multi_increments_sector_register() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc());
        fdc.write_latch(0x29);
        fdc.write(1, 0);
        fdc.write(2, 0);
        fdc.write(0, 0x98);
        wait_for_drq(&mut fdc, 2_000_000);
        for _ in 0..256 {
            let _ = fdc.read(3);
            if fdc.status & ST_DRQ == 0 {
                for _ in 0..super::BYTE_CYCLES_FM {
                    fdc.tick_cpu_cycle();
                }
            }
        }
        assert_eq!(fdc.sector, 1);
        assert!(matches!(fdc.cmd_state, CmdState::Type2Read));
        wait_for_drq(&mut fdc, 2_000_000);
        assert_ne!(fdc.read(0) & ST_DRQ, 0);
        assert_eq!(fdc.intrq, false);
    }

    #[test]
    fn busy_controller_ignores_non_force_interrupt_commands() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc());
        fdc.write_latch(0x29);
        fdc.write(1, 0);
        fdc.write(2, 0);
        fdc.write(0, 0x88);
        let old_cmds = fdc.cmd_log.len();

        fdc.write(0, 0x10);

        assert_eq!(fdc.cmd_log.len(), old_cmds);
        assert!(matches!(fdc.cmd_state, CmdState::Type2Read));
    }

    #[test]
    fn write_sector_updates_disc_data() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc());
        fdc.write_latch(0x29);
        fdc.write(1, 0);
        fdc.write(2, 0);
        fdc.write(0, 0xA8);
        assert!(matches!(fdc.cmd_state, CmdState::Type2Write));

        for i in 0..256u16 {
            fdc.write(3, (i & 0xFF) as u8);
            if i != 255 {
                for _ in 0..super::BYTE_CYCLES_FM {
                    fdc.tick_cpu_cycle();
                }
            }
        }

        let disc = fdc.disc.as_ref().unwrap();
        let sector = disc.read_sector(0, 0, 0).unwrap();
        assert_eq!(sector[0], 0x00);
        assert_eq!(sector[1], 0x01);
        assert_eq!(sector[255], 0xFF);
    }

    #[test]
    fn read_track_streams_track_bytes() {
        let mut fdc = Wd1770::new();
        let mut disc = make_ssd_disc();
        let mut sector = vec![0u8; 256];
        sector[0] = 0x12;
        sector[1] = 0x34;
        assert!(disc.write_sector(0, 0, 0, &sector));
        assert!(disc.mark_sector_deleted_data_mark(0, 0, 0));
        fdc.insert_disc(disc);
        fdc.write_latch(0x29);
        fdc.write(0, 0xE8);
        assert!(matches!(fdc.cmd_state, CmdState::ReadTrack));
        wait_for_drq(&mut fdc, 2_000_000);
        let mut bytes = vec![fdc.read(3)];
        while matches!(fdc.cmd_state, CmdState::ReadTrack) && bytes.len() < 512 {
            wait_for_drq(&mut fdc, 2_000_000);
            bytes.push(fdc.read(3));
        }

        assert!(bytes.contains(&0xFE));
        assert!(bytes.contains(&0xF8));
        let id_pos = bytes.iter().position(|&byte| byte == 0xFE).unwrap();
        let data_pos = bytes.iter().position(|&byte| byte == 0xF8).unwrap();
        assert_eq!(&bytes[id_pos + 1..id_pos + 5], &[0, 0, 0, 1]);
        assert_eq!(bytes[data_pos + 1], 0x12);
        assert_eq!(bytes[data_pos + 2], 0x34);
    }

    #[test]
    fn write_track_updates_disc_track_data() {
        let mut fdc = Wd1770::new();
        fdc.write_latch(0x29);
        let source_disc = make_ssd_disc();
        let mut track = fdc.synthesize_track_bytes(&source_disc).unwrap();
        let id_pos = track.iter().position(|&byte| byte == 0xFE).unwrap();
        track[id_pos + 3] = 9;
        let data_pos = track
            .iter()
            .position(|&byte| byte == 0xFB || byte == 0xF8)
            .unwrap();
        track[data_pos] = 0xF8;
        track[data_pos + 1] = 0xAA;
        track[data_pos + 2] = 0x55;

        let mut disc = make_ssd_disc();
        disc.write_sector(0, 0, 0, &[0u8; 256]);
        fdc.insert_disc(disc);
        fdc.write(0, 0xF8);
        assert!(matches!(fdc.cmd_state, CmdState::WriteTrack));
        write_track_stream(&mut fdc, &track);

        let disc = fdc.disc.as_ref().unwrap();
        let sector = disc.read_sector(0, 0, 0).unwrap();
        assert_eq!(sector[0], 0xAA);
        assert_eq!(sector[1], 0x55);
        assert_eq!(
            disc.sector_header(0, 0, 0),
            Some(SectorHeader {
                track: 0,
                side: 0,
                sector: 9,
                size_code: 1,
            })
        );
        assert!(disc.sector_has_deleted_data_mark(0, 0, 0));
    }

    #[test]
    fn write_track_preserves_formatted_track_bytes_for_later_reads() {
        let mut fdc = Wd1770::new();
        fdc.write_latch(0x29);
        let source_disc = make_ssd_disc();
        let mut track = fdc.synthesize_track_bytes(&source_disc).unwrap();
        let data_pos = track
            .iter()
            .position(|&byte| byte == 0xFB || byte == 0xF8)
            .unwrap();
        track[data_pos + 1] = 0xDE;
        track[data_pos + 2] = 0xAD;

        fdc.insert_disc(make_ssd_disc());
        fdc.write(0, 0xF8);
        assert!(matches!(fdc.cmd_state, CmdState::WriteTrack));
        write_track_stream(&mut fdc, &track);

        let stored_track = fdc
            .disc
            .as_ref()
            .and_then(|disc| disc.formatted_track_data(0, 0))
            .expect("formatted track should be preserved");
        assert!(stored_track.len() >= track.len().saturating_sub(1));
        assert_eq!(stored_track[data_pos + 1], 0xDE);
        assert_eq!(stored_track[data_pos + 2], 0xAD);

        let mut reader = Wd1770::new();
        reader.insert_disc(fdc.disc.take().expect("disc should remain inserted"));
        reader.write_latch(0x29);
        reader.write(0, 0xE8);
        wait_for_drq(&mut reader, 2_000_000);
        let mut bytes = vec![reader.read(3)];
        while matches!(reader.cmd_state, CmdState::ReadTrack) && bytes.len() <= data_pos + 4 {
            wait_for_drq(&mut reader, 2_000_000);
            bytes.push(reader.read(3));
        }

        assert_eq!(bytes[data_pos + 1], 0xDE);
        assert_eq!(bytes[data_pos + 2], 0xAD);
    }

    #[test]
    fn write_track_interprets_format_metabytes() {
        let mut fdc = Wd1770::new();
        fdc.write_latch(0x21);
        let mut stream = vec![0x4E; 512];
        let id_pos = 32;
        stream[id_pos..id_pos + 10]
            .copy_from_slice(&[0xF5, 0xF5, 0xF5, 0xFE, 0x00, 0x00, 0x01, 0x01, 0xF7, 0x4E]);
        let data_pos = 96;
        stream[data_pos..data_pos + 4].copy_from_slice(&[0xF5, 0xF5, 0xF5, 0xFB]);
        stream[data_pos + 4] = 0xDE;
        stream[data_pos + 5] = 0xAD;
        stream[data_pos + 4 + 256] = 0xF7;
        stream[data_pos + 4 + 257] = 0x4E;
        stream[data_pos + 4 + 258] = 0x4E;
        for &byte in &stream {
            assert!(fdc.write_track_append_byte(byte));
        }

        let mut disc = make_adl_disc();
        assert!(disc.ingest_formatted_track_data(0, 0, &fdc.buf));
        let sector = disc
            .read_sector_by_header(0, 0, 1)
            .expect("formatted sector");
        assert_eq!(sector[0], 0xDE);
        assert_eq!(sector[1], 0xAD);
        assert_eq!(
            disc.sector_header(0, 0, 0),
            Some(SectorHeader {
                track: 0,
                side: 0,
                sector: 1,
                size_code: 1,
            })
        );
        assert!(!disc.sector_has_header_crc_error(0, 0, 0));
        assert!(!disc.sector_has_data_crc_error(0, 0, 0));
    }

    #[test]
    fn mixed_density_disc_allows_track_specific_access() {
        let path = make_temp_path(".ssd");
        fs::write(&path, vec![0u8; 204_800]).expect("write temp ssd");
        let mut disc = DiscImage::load(&path).expect("load temp ssd");
        fs::remove_file(&path).ok();

        let mut fm_track = vec![0x00; 6];
        fm_track.extend([0xFE, 0x00, 0x00, 0x00, 0x01]);
        let crc = super::crc16_ccitt_fm_prefixed(0xFE, &[0x00, 0x00, 0x00, 0x01]);
        fm_track.extend(crc);
        fm_track.extend([0x4E; 8]);
        fm_track.extend([0x00; 6]);
        fm_track.push(0xFB);
        fm_track.extend([0x11; 256]);
        let data_crc = super::crc16_ccitt_fm_prefixed(0xFB, &[0x11; 256]);
        fm_track.extend(data_crc);
        assert!(disc.ingest_formatted_track_data(0, 0, &fm_track));

        let mut mfm_track = vec![0x4E; 32];
        mfm_track.extend([0xA1, 0xA1, 0xA1, 0xFE, 0x01, 0x00, 0x00, 0x01]);
        let id_crc = super::crc16_ccitt_prefixed(0xFE, &[0x01, 0x00, 0x00, 0x01]);
        mfm_track.extend(id_crc);
        mfm_track.extend([0x4E; 8]);
        mfm_track.extend([0xA1, 0xA1, 0xA1, 0xFB]);
        mfm_track.extend([0x22; 256]);
        let mfm_crc = super::crc16_ccitt_prefixed(0xFB, &[0x22; 256]);
        mfm_track.extend(mfm_crc);
        assert!(disc.ingest_formatted_track_data(1, 0, &mfm_track));
        assert_eq!(disc.track_is_double_density(0, 0), Some(false));
        assert_eq!(disc.track_is_double_density(1, 0), Some(true));

        let mut fdc = Wd1770::new();
        fdc.insert_disc(disc);

        fdc.write_latch(0x29);
        fdc.current_track = 0;
        fdc.write(1, 0);
        fdc.write(2, 0);
        fdc.write(0, 0x88);
        wait_for_drq(&mut fdc, 2_000_000);
        assert_eq!(fdc.read(3), 0x11);

        fdc.abort_current_command();
        fdc.write_latch(0x21);
        fdc.current_track = 1;
        fdc.write(1, 1);
        fdc.write(2, 0);
        fdc.write(0, 0x88);
        wait_for_drq(&mut fdc, 2_000_000);
        assert_eq!(fdc.read(3), 0x22);
    }

    #[test]
    fn read_transfer_sets_lost_data_if_host_does_not_consume_drq() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc());
        fdc.write_latch(0x29);
        fdc.write(1, 0);
        fdc.write(2, 0);
        fdc.write(0, 0x88);

        for _ in 0..(super::BYTE_CYCLES_FM * 2) {
            fdc.tick_cpu_cycle();
            if fdc.read(0) & ST_LOST_DATA != 0 {
                return;
            }
        }

        panic!("lost-data flag was never raised");
    }

    #[test]
    fn motor_spins_down_after_idle_period() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc());
        fdc.write_latch(0x29);
        fdc.write(0, 0x00);
        assert!(fdc.motor_on);

        for _ in 0..super::MOTOR_SPINDOWN_CYCLES {
            fdc.tick_cpu_cycle();
        }

        assert!(!fdc.motor_on);
    }

    #[test]
    fn force_interrupt_on_next_index_pulse_raises_intrq() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc());
        fdc.write_latch(0x29);
        fdc.write(0, 0xD4);
        assert!(matches!(
            fdc.index_interrupt_mode,
            super::IndexInterruptMode::Once
        ));
        assert!(!fdc.intrq);

        for _ in 0..super::INDEX_PULSE_PERIOD_CYCLES {
            fdc.tick_cpu_cycle();
            if fdc.intrq {
                break;
            }
        }

        assert!(fdc.intrq);
        assert!(matches!(
            fdc.index_interrupt_mode,
            super::IndexInterruptMode::None
        ));
    }

    #[test]
    fn force_interrupt_every_index_keeps_firing() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc());
        fdc.write_latch(0x29);
        fdc.write(0, 0xD1);
        assert!(matches!(
            fdc.index_interrupt_mode,
            super::IndexInterruptMode::Continuous
        ));

        let mut seen = 0;
        for _ in 0..(super::INDEX_PULSE_PERIOD_CYCLES * 3) {
            fdc.tick_cpu_cycle();
            if fdc.intrq {
                seen += 1;
                let _ = fdc.read(0);
            }
        }

        assert!(seen >= 2);
        assert!(matches!(
            fdc.index_interrupt_mode,
            super::IndexInterruptMode::Continuous
        ));
    }

    #[test]
    fn idle_status_reports_index_pulse_on_bit_one() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc());
        fdc.write_latch(0x29);
        fdc.write(0, 0x00);
        fdc.read(0); // clear INTRQ from restore

        fdc.tick_cpu_cycle();
        let status_during_pulse = fdc.read(0);
        assert_ne!(status_during_pulse & ST_DRQ, 0);

        for _ in 0..super::INDEX_PULSE_WIDTH_CYCLES {
            fdc.tick_cpu_cycle();
        }
        let status_outside_pulse = fdc.read(0);
        assert_eq!(status_outside_pulse & ST_DRQ, 0);
    }

    #[test]
    fn seek_uses_track_register_as_controller_position() {
        let mut fdc = Wd1770::new();
        fdc.write_latch(0x29);
        fdc.current_track = 2;
        fdc.track = 38;
        fdc.data = 38;

        fdc.write(0, 0x10);
        for _ in 0..super::STEP_RATE_CYCLES[0] {
            fdc.tick_cpu_cycle();
        }

        assert_eq!(fdc.current_track, 2);
        assert_eq!(fdc.track, 38);
    }

    #[test]
    fn type1_verify_uses_logical_track_id_not_physical_track() {
        let mut disc = make_ssd_disc();
        assert!(disc.set_sector_header(
            2,
            0,
            0,
            SectorHeader {
                track: 38,
                side: 5,
                sector: 0xF6,
                size_code: 0,
            }
        ));

        let mut fdc = Wd1770::new();
        fdc.insert_disc(disc);
        fdc.write_latch(0x29);
        fdc.current_track = 2;
        fdc.track = 38;
        fdc.data = 38;

        fdc.write(0, 0x1C);
        for _ in 0..(super::SETTLE_CYCLES + super::INDEX_PULSE_PERIOD_CYCLES * 5) {
            fdc.tick_cpu_cycle();
        }

        assert_eq!(fdc.read(0) & ST_RNF, 0);
        assert_eq!(fdc.current_track, 2);
        assert_eq!(fdc.track, 38);
    }
}
