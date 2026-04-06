use crate::acia::Acia;
use crate::crtc::Crtc;
use crate::disc::Wd1770;
use crate::keyboard::KeyMatrix;
use crate::serial_ula::SerialUla;
use crate::tube::TubeUla;
use crate::via::system_via::SystemVia;
use crate::via::user_via::UserVia;
use crate::video_ula::VideoUla;

/// Sheila — BBC I/O address space 0xFE00–0xFEFF
pub struct Sheila {
    pub crtc: Crtc,
    pub video_ula: VideoUla,
    pub sys_via: SystemVia,
    pub user_via: UserVia,
    pub acia: Acia,
    pub serial_ula: SerialUla,
    pub fdc: Wd1770,
    pub tube: TubeUla,
}

impl Sheila {
    pub fn new() -> Self {
        Self {
            crtc: Crtc::new(),
            video_ula: VideoUla::new(),
            sys_via: SystemVia::new(),
            user_via: UserVia::new(),
            acia: Acia::new(),
            serial_ula: SerialUla::new(),
            fdc: Wd1770::new(),
            tube: TubeUla::new(),
        }
    }

    pub fn read(&mut self, addr: u16, keys: &KeyMatrix) -> u8 {
        let offset = (addr & 0xFF) as u8;
        match offset {
            0x00..=0x07 => {
                if offset == 0x00 {
                    self.crtc.read_data()
                } else {
                    0
                }
            }
            0x08..=0x0F => self.acia.read(offset - 0x08),
            0x10..=0x17 => self.serial_ula.read(),
            0x18..=0x1F => 0xFF,
            0x20..=0x2F => 0xFF,
            0x30..=0x3F => 0xFF,
            0x40..=0x5F => self.sys_via.read(offset - 0x40, keys),
            0x60..=0x7F => self.user_via.read(offset - 0x60),
            // FDC hardware latch at $FE80 (readable — returns last written value)
            0x80 => self.fdc.latch,
            // WD1770 registers at $FE84–$FE87
            0x84..=0x87 => self.fdc.read(offset - 0x84),
            0xE0..=0xFF => self.tube.read_host(offset - 0xE0),
            _ => 0xFF,
        }
    }

    pub fn write(&mut self, addr: u16, val: u8, keys: &KeyMatrix) -> WriteEffect {
        let offset = (addr & 0xFF) as u8;
        match offset {
            0x00 => self.crtc.write_address(val),
            0x01 => self.crtc.write_data(val),
            0x08..=0x0F => self.acia.write(offset - 0x08, val),
            0x10..=0x17 => self.serial_ula.write(val),
            0x20..=0x2F => {
                if (offset & 0x01) == 0 {
                    self.video_ula.write_control(val);
                } else {
                    self.video_ula.write_palette(val);
                }
            }
            0x30..=0x3F => return WriteEffect::RomSelect(val & 0x0F),
            0x40..=0x5F => {
                let old_ic32 = self.sys_via.ic32;
                self.sys_via.write(offset - 0x40, val, keys);
                let sound_write = (offset - 0x40) == 0x00
                    && (old_ic32 & 0x01) != 0
                    && (self.sys_via.ic32 & 0x01) == 0;
                return WriteEffect::SysViaWrite {
                    reg: offset - 0x40,
                    val,
                    sound_write,
                    ic32: self.sys_via.ic32,
                };
            }
            0x60..=0x7F => self.user_via.write(offset - 0x60, val),
            // FDC hardware latch at $FE80
            0x80 => self.fdc.write_latch(val),
            // WD1770 registers at $FE84–$FE87
            0x84..=0x87 => self.fdc.write(offset - 0x84, val),
            0xE0..=0xFF => self.tube.write_host(offset - 0xE0, val),
            _ => {}
        }
        WriteEffect::None
    }
}

#[allow(dead_code)]
#[derive(Debug)]
pub enum WriteEffect {
    None,
    RomSelect(u8),
    SysViaWrite {
        reg: u8,
        val: u8,
        sound_write: bool,
        ic32: u8,
    },
}
