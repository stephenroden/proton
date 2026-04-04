use super::disc_image::DiscImage;

// Status register bits (type I and type II share some positions)
const ST_MOTOR_ON: u8 = 0x80;
const ST_WPROT: u8 = 0x40; // type II/III write protect
const ST_SPINUP_DONE: u8 = 0x20; // type I only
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

enum CmdState {
    Idle,
    /// Type II read sector in progress; DRQ fires NMI for each byte.
    Type2Read,
    Type2Write,
    ReadAddress,
    WriteTrack,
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
    Type1Move {
        completion: Type1Completion,
        settle: bool,
    },
    Type1Settle(Type1Completion),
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
    step_direction: i8,
    cmd_state: CmdState,
    multi_sector: bool,

    // Sector transfer buffer
    buf: Vec<u8>,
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
    interrupt_on_index: bool,
    type1_status: bool,
    type1_spinup_done: bool,
    pending_action: Option<PendingAction>,
    read_address_sector: u8,

    pub disc: Option<DiscImage>,

    /// Every command byte written to the command register, in order.
    /// Useful for tests and post-mortem diagnostics.
    pub cmd_log: Vec<u8>,
}

impl Wd1770 {
    pub fn new() -> Self {
        Self {
            status: 0,
            track: 0,
            sector: 1,
            data: 0,
            latch: 0x01, // drive 0 selected at power-on
            current_track: 0,
            step_direction: 1,
            cmd_state: CmdState::Idle,
            multi_sector: false,
            buf: Vec::new(),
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
            interrupt_on_index: false,
            type1_status: true,
            type1_spinup_done: false,
            pending_action: None,
            read_address_sector: 0,
            disc: None,
            cmd_log: Vec::new(),
        }
    }

    pub fn insert_disc(&mut self, disc: DiscImage) {
        self.disc = Some(disc);
    }

    pub fn eject_disc(&mut self) {
        self.disc = None;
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
        self.interrupt_on_index = false;
        self.type1_status = true;
        self.type1_spinup_done = false;
        self.pending_action = None;
        self.read_address_sector = 0;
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
                }
            }
            2 => {
                if self.status & ST_BUSY == 0 {
                    self.sector = val;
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
        self.intrq = true;
        self.nmi_pending = true;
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
        if matches!(self.cmd_state, CmdState::Type2Read | CmdState::ReadAddress) {
            self.status &= !ST_DRQ;
            self.buf_pos += 1;
            if self.buf_pos >= self.buf.len() {
                // All bytes transferred — sector read complete
                let was_read_address = matches!(self.cmd_state, CmdState::ReadAddress);
                if was_read_address {
                    self.cmd_state = CmdState::Idle;
                    self.status &= !ST_BUSY;
                    self.status &= !ST_DRQ;
                    if self.sector_id_has_header_crc_error(self.read_address_sector) {
                        self.status |= ST_CRC_ERROR;
                    }
                    if let Some(disc) = self.disc.as_ref() {
                        let sectors_per_track = disc.sectors_per_track().max(1);
                        self.read_address_sector =
                            self.read_address_sector.wrapping_add(1) % sectors_per_track;
                    }
                    self.sector = self.current_track;
                } else {
                    if self.current_sector_has_data_crc_error() {
                        self.status &= !ST_DRQ;
                        self.status &= !ST_BUSY;
                        self.status |= ST_CRC_ERROR;
                        self.cmd_state = CmdState::Idle;
                        self.multi_sector = false;
                        self.intrq = true;
                        self.nmi_pending = true;
                        self.byte_timer = 0;
                        return byte;
                    }
                    if self.multi_sector {
                        let next_sector = self.sector.wrapping_add(1);
                        let next_data = self
                            .disc
                            .as_ref()
                            .and_then(|d| d.read_sector(self.current_track, self.side, next_sector))
                            .map(|s| s.to_vec());
                        if let Some(data) = next_data {
                            self.sector = next_sector;
                            self.buf = data;
                            self.buf_pos = 0;
                            self.data = self.buf[0];
                            self.status |= ST_BUSY | ST_DRQ;
                            self.status &= !ST_LOST_DATA;
                            self.cmd_state = CmdState::Type2Read;
                            self.nmi_pending = true;
                            self.byte_timer = self.byte_cycles();
                            return byte;
                        }
                        self.sector = next_sector;
                        self.status = ST_RNF;
                    } else {
                        self.multi_sector = false;
                        self.status &= !ST_BUSY;
                        self.status &= !ST_DRQ;
                    }
                    self.cmd_state = CmdState::Idle;
                }
                self.intrq = true;
                self.nmi_pending = true;
                self.byte_timer = 0;
            }
        }
        byte
    }

    fn write_data(&mut self, val: u8) {
        self.data = val;
        if !matches!(self.cmd_state, CmdState::Type2Write | CmdState::WriteTrack) {
            return;
        }
        if self.buf_pos >= self.buf.len() {
            return;
        }
        self.buf[self.buf_pos] = val;
        self.status &= !ST_DRQ;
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
                    return;
                };
                if !disc.write_sector(self.current_track, self.side, self.sector, &self.buf) {
                    self.status = ST_RNF;
                    self.cmd_state = CmdState::Idle;
                    self.intrq = true;
                    self.nmi_pending = true;
                    return;
                }

                if self.multi_sector {
                    self.sector = self.sector.wrapping_add(1);
                    self.buf_pos = 0;
                    self.buf.fill(0);
                    self.status = ST_BUSY | ST_DRQ;
                    self.nmi_pending = true;
                    self.byte_timer = self.byte_cycles();
                } else {
                    self.cmd_state = CmdState::Idle;
                    self.status &= !ST_BUSY;
                    self.status &= !ST_DRQ;
                    self.intrq = true;
                    self.nmi_pending = true;
                    self.byte_timer = 0;
                }
            }
            CmdState::WriteTrack => {
                let Some(disc) = self.disc.as_mut() else {
                    self.status = ST_RNF;
                    self.cmd_state = CmdState::Idle;
                    self.intrq = true;
                    self.nmi_pending = true;
                    return;
                };
                if !disc.write_track_data(self.current_track, self.side, &self.buf) {
                    self.status = ST_RNF;
                    self.cmd_state = CmdState::Idle;
                    self.intrq = true;
                    self.nmi_pending = true;
                    return;
                }
                self.cmd_state = CmdState::Idle;
                self.status &= !ST_BUSY;
                self.status &= !ST_DRQ;
                self.intrq = true;
                self.nmi_pending = true;
                self.byte_timer = 0;
            }
            _ => {}
        }
    }

    fn execute_command(&mut self, cmd: u8) {
        if self.status & ST_BUSY != 0 && (cmd >> 4) != 0xD {
            return;
        }
        self.cmd_log.push(cmd);
        self.intrq = false;
        self.nmi_pending = false;
        let was_motor_on = self.motor_on;
        self.motor_on = true;
        self.motor_spin_down = MOTOR_SPINDOWN_CYCLES;
        self.command_timer = 0;
        self.pending_action = None;
        self.type1_spinup_done = was_motor_on;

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
                let mut status = ST_TRACK0;
                if (cmd & 0x04) != 0 && !self.verify_track(0) {
                    status |= ST_RNF;
                }
                let completion = Type1Completion {
                    new_current_track: 0,
                    new_track: 0,
                    new_step_direction: -1,
                    status,
                };
                self.begin_type1(completion, self.current_track.max(1), cmd);
            }
            // Type I: Seek (seek to track in data register)
            0x1 => {
                let new_step_direction = if self.data >= self.current_track {
                    1
                } else {
                    -1
                };
                let mut status = 0;
                if self.data == 0 {
                    status |= ST_TRACK0;
                }
                if (cmd & 0x04) != 0 && !self.verify_track(self.data) {
                    status |= ST_RNF;
                }
                let completion = Type1Completion {
                    new_current_track: self.data,
                    new_track: self.data,
                    new_step_direction,
                    status,
                };
                let distance = self.data.abs_diff(self.current_track).max(1);
                self.begin_type1(completion, distance, cmd);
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
                if (cmd & 0x04) != 0 && !self.verify_track(new_current_track) {
                    status |= ST_RNF;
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
                    status: if (cmd & 0x04) != 0 && !self.verify_track(new_current_track) {
                        ST_RNF
                    } else {
                        0
                    },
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
                if (cmd & 0x04) != 0 && !self.verify_track(new_current_track) {
                    status |= ST_RNF;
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
                    return;
                }
                let Some(disc) = self.disc.as_ref() else {
                    self.type1_status = false;
                    self.status = ST_RNF;
                    self.intrq = true;
                    self.nmi_pending = true;
                    self.byte_timer = 0;
                    return;
                };
                let sectors_per_track = disc.sectors_per_track();
                if sectors_per_track == 0
                    || disc.track_data(self.current_track, self.side).is_none()
                {
                    self.type1_status = false;
                    self.status = ST_RNF;
                    self.intrq = true;
                    self.nmi_pending = true;
                    self.byte_timer = 0;
                    return;
                }
                let sector_id = self.read_address_sector % sectors_per_track;
                let size_code = disc.sector_size_code();
                let mut crc =
                    self.id_crc_bytes(self.current_track, self.side, sector_id, size_code);
                if self.sector_id_has_header_crc_error(sector_id) {
                    crc[1] ^= 0xFF;
                }
                let id = [
                    self.current_track,
                    self.side,
                    sector_id,
                    size_code,
                    crc[0],
                    crc[1],
                ];
                self.buf = id.to_vec();
                self.buf_pos = 0;
                self.data = self.buf[0];
                self.status = ST_BUSY | ST_DRQ;
                self.cmd_state = CmdState::ReadAddress;
                self.nmi_pending = true;
                self.byte_timer = self.byte_cycles();
            }
            // Type IV: Force Interrupt
            0xD => {
                self.cmd_state = CmdState::Idle;
                self.multi_sector = false;
                self.buf.clear();
                self.byte_timer = 0;
                self.command_timer = 0;
                self.status = 0;
                self.interrupt_on_index = false;
                self.pending_action = None;
                self.type1_status = true;
                self.type1_spinup_done = self.motor_on;
                let flags = cmd & 0x0F;
                if flags == 0x04 {
                    self.interrupt_on_index = true;
                } else if flags != 0 {
                    self.intrq = true;
                    self.nmi_pending = true;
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
        self.buf_pos = 0;
        self.byte_timer = 0;
        self.status = ST_BUSY | ST_MOTOR_ON;
        self.type1_status = true;
        self.pending_action = Some(PendingAction::Type1Move {
            completion,
            settle: (cmd & 0x04) != 0,
        });
        self.command_timer = self.step_rate_cycles(cmd) * u32::from(distance.max(1));
    }

    fn verify_track(&self, track: u8) -> bool {
        self.disc
            .as_ref()
            .and_then(|d| d.track_data(track, self.side))
            .is_some()
    }

    fn media_density_matches(&self) -> bool {
        self.disc
            .as_ref()
            .map(|disc| disc.is_double_density() != self.density_single)
            .unwrap_or(false)
    }

    fn media_write_protected(&self) -> bool {
        self.disc
            .as_ref()
            .map(|disc| disc.is_write_protected())
            .unwrap_or(false)
    }

    fn current_sector_has_header_crc_error(&self) -> bool {
        self.disc
            .as_ref()
            .map(|disc| {
                disc.sector_has_header_crc_error(self.current_track, self.side, self.sector)
            })
            .unwrap_or(false)
    }

    fn current_sector_has_data_crc_error(&self) -> bool {
        self.disc
            .as_ref()
            .map(|disc| disc.sector_has_data_crc_error(self.current_track, self.side, self.sector))
            .unwrap_or(false)
    }

    fn sector_id_has_header_crc_error(&self, sector_id: u8) -> bool {
        self.disc
            .as_ref()
            .map(|disc| disc.sector_has_header_crc_error(self.current_track, self.side, sector_id))
            .unwrap_or(false)
    }

    fn id_crc_bytes(&self, track: u8, side: u8, sector: u8, size_code: u8) -> [u8; 2] {
        let mut crc = if self.density_single { 0xFFFF } else { 0xCDB4 };
        for byte in [0xFE, track, side, sector, size_code] {
            crc = crc16_ccitt_add_byte(crc, byte);
        }
        [(crc >> 8) as u8, (crc & 0xFF) as u8]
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
        if self.current_sector_has_header_crc_error() {
            self.type1_status = false;
            self.multi_sector = false;
            self.status = ST_RNF | ST_CRC_ERROR;
            self.intrq = true;
            self.nmi_pending = true;
            self.byte_timer = 0;
            return;
        }

        // Extract sector data before mutating self
        let sector_data = self
            .disc
            .as_ref()
            .and_then(|d| d.read_sector(self.current_track, self.side, self.sector))
            .map(|s| s.to_vec());

        match sector_data {
            Some(data) => {
                self.type1_status = false;
                self.multi_sector = multi_sector;
                self.buf = data;
                self.buf_pos = 0;
                self.data = self.buf[0];
                self.status = ST_BUSY | ST_DRQ;
                self.cmd_state = CmdState::Type2Read;
                self.nmi_pending = true;
                self.byte_timer = self.byte_cycles();
            }
            None => {
                self.type1_status = false;
                self.multi_sector = false;
                self.status = ST_RNF;
                self.intrq = true;
                self.nmi_pending = true;
                self.byte_timer = 0;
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
        self.type1_status = false;
        let sector_len = disc.sector_size();
        self.multi_sector = multi_sector;
        self.buf = vec![0u8; sector_len];
        self.buf_pos = 0;
        self.status = ST_BUSY | ST_DRQ;
        self.cmd_state = CmdState::Type2Write;
        self.nmi_pending = true;
        self.byte_timer = self.byte_cycles();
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

        let track_data = self
            .disc
            .as_ref()
            .and_then(|d| d.track_data(self.current_track, self.side));

        match track_data {
            Some(data) => {
                self.type1_status = false;
                self.multi_sector = false;
                self.buf = data;
                self.buf_pos = 0;
                self.data = self.buf[0];
                self.status = ST_BUSY | ST_DRQ;
                self.cmd_state = CmdState::Type2Read;
                self.nmi_pending = true;
                self.byte_timer = self.byte_cycles();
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
        let Some(disc) = self.disc.as_ref() else {
            self.type1_status = false;
            self.status = ST_RNF;
            self.intrq = true;
            self.nmi_pending = true;
            return;
        };
        if !self.media_density_matches() {
            self.type1_status = false;
            self.status = ST_RNF;
            self.intrq = true;
            self.nmi_pending = true;
            return;
        }
        if self.media_write_protected() {
            self.type1_status = false;
            self.status = ST_WPROT;
            self.intrq = true;
            self.nmi_pending = true;
            return;
        }
        self.type1_status = false;
        self.multi_sector = false;
        self.buf = vec![0u8; disc.sector_size() * disc.sectors_per_track() as usize];
        self.buf_pos = 0;
        self.status = ST_BUSY | ST_DRQ;
        self.cmd_state = CmdState::WriteTrack;
        self.nmi_pending = true;
        self.byte_timer = self.byte_cycles();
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
            if !was_index && self.index_pulse && self.interrupt_on_index {
                self.interrupt_on_index = false;
                self.intrq = true;
                self.nmi_pending = true;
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
                    Some(PendingAction::Type1Move { completion, settle }) => {
                        if settle {
                            self.pending_action = Some(PendingAction::Type1Settle(completion));
                            self.command_timer = SETTLE_CYCLES;
                        } else {
                            self.finish_type1(completion);
                        }
                    }
                    Some(PendingAction::Type1Settle(completion)) => {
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
                if self.buf_pos >= self.buf.len() {
                    return;
                }
                if self.status & ST_DRQ != 0 {
                    self.status |= ST_LOST_DATA;
                }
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
                    self.intrq = true;
                    self.nmi_pending = true;
                } else if self.buf_pos < self.buf.len() {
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
            && !self.interrupt_on_index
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

#[cfg(test)]
mod tests {
    use super::{
        CmdState, ST_CRC_ERROR, ST_DRQ, ST_LOST_DATA, ST_MOTOR_ON, ST_RNF, ST_WPROT, Wd1770,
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
                    CmdState::Type2Read | CmdState::ReadAddress => {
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

        assert_ne!(fdc.read(0) & ST_DRQ, 0);
        assert!(fdc.nmi_pending);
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
    fn read_address_copies_current_track_to_sector_register() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc());
        fdc.write_latch(0x29);
        fdc.current_track = 12;
        fdc.track = 12;
        fdc.sector = 5;

        fdc.write(0, 0xC8);
        service_transfer(&mut fdc);

        assert_eq!(fdc.sector, 12);
    }

    #[test]
    fn read_address_rotates_sector_ids_and_reports_size_code() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc());
        fdc.write_latch(0x29);
        fdc.current_track = 3;
        fdc.track = 3;

        fdc.write(0, 0xC8);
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

        fdc.write(0, 0xC8);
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
    fn read_sector_reports_header_crc_error_as_rnf_and_crc() {
        let mut disc = make_ssd_disc();
        assert!(disc.mark_sector_header_crc_error(0, 0, 0));
        let mut fdc = Wd1770::new();
        fdc.insert_disc(disc);
        fdc.write_latch(0x29);
        fdc.write(1, 0);
        fdc.write(2, 0);

        fdc.write(0, 0x88);

        assert_eq!(fdc.status, ST_RNF | ST_CRC_ERROR);
        assert!(fdc.intrq);
        assert!(fdc.nmi_pending);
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
        for _ in 0..(super::STEP_RATE_CYCLES[0] * 11 + super::SETTLE_CYCLES) {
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
        let mut track = vec![0u8; 2560];
        for (i, byte) in track.iter_mut().enumerate() {
            *byte = (i & 0xFF) as u8;
        }
        assert!(disc.write_track_data(0, 0, &track));
        fdc.insert_disc(disc);
        fdc.write_latch(0x29);
        fdc.write(0, 0xE8);
        assert!(matches!(fdc.cmd_state, CmdState::Type2Read));
        assert_eq!(fdc.read(3), 0x00);
        for _ in 0..super::BYTE_CYCLES_FM {
            fdc.tick_cpu_cycle();
        }
        assert_eq!(fdc.read(3), 0x01);
    }

    #[test]
    fn write_track_updates_disc_track_data() {
        let mut fdc = Wd1770::new();
        fdc.insert_disc(make_ssd_disc());
        fdc.write_latch(0x29);
        fdc.write(0, 0xF8);
        assert!(matches!(fdc.cmd_state, CmdState::WriteTrack));

        for i in 0..2560u16 {
            fdc.write(3, (i & 0xFF) as u8);
            if i != 2559 {
                for _ in 0..super::BYTE_CYCLES_FM {
                    fdc.tick_cpu_cycle();
                }
            }
        }

        let disc = fdc.disc.as_ref().unwrap();
        let track = disc.track_data(0, 0).unwrap();
        assert_eq!(track[0], 0x00);
        assert_eq!(track[1], 0x01);
        assert_eq!(track[2559], 0xFF);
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
        assert!(fdc.interrupt_on_index);
        assert!(!fdc.intrq);

        for _ in 0..super::INDEX_PULSE_PERIOD_CYCLES {
            fdc.tick_cpu_cycle();
            if fdc.intrq {
                break;
            }
        }

        assert!(fdc.intrq);
        assert!(!fdc.interrupt_on_index);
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
}
