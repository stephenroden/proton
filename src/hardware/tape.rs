use anyhow::{Context, Result, bail};
use flate2::read::GzDecoder;
use std::collections::VecDeque;
use std::io::Read;
use std::path::Path;

const CPU_CLOCK_HZ: f64 = 2_000_000.0;
const DEFAULT_BAUD: f32 = 1_200.0;
const TAPE_AMPLITUDE: f32 = 0.22;
const FSK_ZERO_HZ: f32 = 1_200.0;
const DCD_PULSE_DELAY_S: f32 = 0.200;
const DCD_PULSE_WIDTH_S: f32 = 0.000_2;

#[derive(Clone, Debug)]
pub enum TapeEvent {
    Tone {
        freq_hz: f32,
        duration_s: f32,
    },
    Gap {
        duration_s: f32,
    },
    Bytes {
        data: Vec<u8>,
        bits_per_byte: u8,
        baud: f32,
    },
}

#[derive(Clone, Debug)]
pub struct TapeImage {
    pub events: Vec<TapeEvent>,
}

impl TapeImage {
    pub fn load_uef(path: &Path) -> Result<Self> {
        let data = std::fs::read(path)
            .with_context(|| format!("Failed to read UEF file {}", path.display()))?;
        let bytes = if data.starts_with(&[0x1F, 0x8B]) {
            let mut decoder = GzDecoder::new(&data[..]);
            let mut out = Vec::new();
            decoder.read_to_end(&mut out)?;
            out
        } else {
            data
        };
        parse_uef_bytes(&bytes)
    }
}

fn parse_uef_bytes(bytes: &[u8]) -> Result<TapeImage> {
    if bytes.len() < 12 {
        bail!("UEF header too short");
    }
    if &bytes[0..9] != b"UEF File!" {
        bail!("UEF header magic missing");
    }

    let mut offset = 12usize;
    let mut events = Vec::new();
    let mut current_baud = DEFAULT_BAUD;

    while offset + 6 <= bytes.len() {
        let chunk_id = read_u16_le(bytes, offset);
        let chunk_len = read_u32_le(bytes, offset + 2) as usize;
        offset += 6;
        if offset + chunk_len > bytes.len() {
            bail!("UEF chunk {chunk_id:04X} overruns file");
        }
        let chunk = &bytes[offset..offset + chunk_len];
        match chunk_id {
            0x0000 | 0x0005 => {
                // Origin / target platform: ignore.
            }
            0x0100 => {
                if !chunk.is_empty() {
                    events.push(TapeEvent::Bytes {
                        data: chunk.to_vec(),
                        bits_per_byte: 8,
                        baud: current_baud,
                    });
                }
            }
            0x0104 => {
                if chunk.len() >= 3 {
                    let bits = chunk[0].clamp(7, 8);
                    let data = chunk[3..].to_vec();
                    if !data.is_empty() {
                        events.push(TapeEvent::Bytes {
                            data,
                            bits_per_byte: bits,
                            baud: current_baud,
                        });
                    }
                }
            }
            0x0110 => {
                if chunk.len() >= 2 {
                    let count = read_u16_le(chunk, 0) as f32;
                    let duration = count / FSK_ZERO_HZ.max(1.0);
                    events.push(TapeEvent::Tone {
                        freq_hz: FSK_ZERO_HZ,
                        duration_s: duration,
                    });
                }
            }
            0x0111 => {
                if chunk.len() >= 2 {
                    let count = read_u16_le(chunk, 0) as f32;
                    let duration = count / FSK_ZERO_HZ.max(1.0);
                    events.push(TapeEvent::Tone {
                        freq_hz: FSK_ZERO_HZ,
                        duration_s: duration,
                    });
                    events.push(TapeEvent::Bytes {
                        data: vec![0xAA],
                        bits_per_byte: 8,
                        baud: current_baud,
                    });
                }
            }
            0x0112 => {
                if chunk.len() >= 2 {
                    let count = read_u16_le(chunk, 0) as f32;
                    let duration = count / FSK_ZERO_HZ.max(1.0);
                    events.push(TapeEvent::Gap {
                        duration_s: duration,
                    });
                }
            }
            0x0113 => {
                if chunk.len() >= 4 {
                    let baud = read_f32_le(chunk, 0);
                    if baud.is_finite() && baud > 10.0 {
                        current_baud = baud;
                    }
                }
            }
            0x0116 => {
                if chunk.len() >= 4 {
                    let duration = read_f32_le(chunk, 0);
                    if duration.is_finite() && duration > 0.0 {
                        events.push(TapeEvent::Gap {
                            duration_s: duration,
                        });
                    }
                }
            }
            0x0114 | 0x0115 => {
                // Security/polarity: ignore for now.
            }
            _ => {}
        }
        offset += chunk_len;
    }

    Ok(TapeImage { events })
}

fn read_u16_le(bytes: &[u8], offset: usize) -> u16 {
    let lo = bytes.get(offset).copied().unwrap_or(0) as u16;
    let hi = bytes.get(offset + 1).copied().unwrap_or(0) as u16;
    lo | (hi << 8)
}

fn read_u32_le(bytes: &[u8], offset: usize) -> u32 {
    let b0 = bytes.get(offset).copied().unwrap_or(0) as u32;
    let b1 = bytes.get(offset + 1).copied().unwrap_or(0) as u32;
    let b2 = bytes.get(offset + 2).copied().unwrap_or(0) as u32;
    let b3 = bytes.get(offset + 3).copied().unwrap_or(0) as u32;
    b0 | (b1 << 8) | (b2 << 16) | (b3 << 24)
}

fn read_f32_le(bytes: &[u8], offset: usize) -> f32 {
    let word = read_u32_le(bytes, offset);
    f32::from_bits(word)
}

pub struct TapePlayer {
    image: Option<TapeImage>,
    event_index: usize,
    active_event: Option<usize>,
    event_time_left: f32,
    byte_index: usize,
    bit_index: i32,
    bits_per_byte: u8,
    baud: f32,
    stop_bits: u8,
    bit_time_left: f32,
    frame_time_left: f32,
    current_byte: u8,
    line_data_bits: u8,
    line_stop_bits: u8,
    phase: f32,
    carrier_active: bool,
    tone_carrier_active: bool,
    dcd_delay_left: f32,
    dcd_pulse_left: f32,
    motor_on: bool,
    sample_rate: u32,
    sample_fraction: f64,
    ready_bytes: VecDeque<u8>,
    audio_buffer: VecDeque<f32>,
    last_sample: f32,
}

impl TapePlayer {
    pub fn new() -> Self {
        Self {
            image: None,
            event_index: 0,
            active_event: None,
            event_time_left: 0.0,
            byte_index: 0,
            bit_index: 0,
            bits_per_byte: 8,
            baud: DEFAULT_BAUD,
            stop_bits: 2,
            bit_time_left: 0.0,
            frame_time_left: 0.0,
            current_byte: 0,
            line_data_bits: 8,
            line_stop_bits: 2,
            phase: 0.0,
            carrier_active: false,
            tone_carrier_active: false,
            dcd_delay_left: 0.0,
            dcd_pulse_left: 0.0,
            motor_on: false,
            sample_rate: 48_000,
            sample_fraction: 0.0,
            ready_bytes: VecDeque::new(),
            audio_buffer: VecDeque::new(),
            last_sample: 0.0,
        }
    }

    pub fn set_sample_rate(&mut self, rate: u32) {
        self.sample_rate = rate.max(1);
        self.sample_fraction = 0.0;
        self.audio_buffer.clear();
        self.last_sample = 0.0;
    }

    pub fn load_image(&mut self, image: TapeImage) {
        self.image = Some(image);
        self.event_index = 0;
        self.active_event = None;
        self.event_time_left = 0.0;
        self.byte_index = 0;
        self.bit_index = 0;
        self.bit_time_left = 0.0;
        self.frame_time_left = 0.0;
        self.phase = 0.0;
        self.carrier_active = false;
        self.tone_carrier_active = false;
        self.dcd_delay_left = 0.0;
        self.dcd_pulse_left = 0.0;
        self.sample_fraction = 0.0;
        self.ready_bytes.clear();
        self.audio_buffer.clear();
    }

    pub fn set_line_framing(&mut self, data_bits: u8, stop_bits: u8) {
        self.line_data_bits = data_bits.clamp(7, 8);
        self.line_stop_bits = stop_bits.max(1);
    }

    pub fn tick_cpu_cycle(&mut self, motor_on: bool) {
        self.advance_cpu_cycles(1, motor_on);
    }

    pub fn take_samples(&mut self) -> Vec<f32> {
        self.audio_buffer.drain(..).collect()
    }

    pub fn pop_ready_byte(&mut self) -> Option<u8> {
        self.ready_bytes.pop_front()
    }

    pub fn advance_cpu_cycles(&mut self, cpu_cycles: u32, motor_on: bool) {
        self.motor_on = motor_on;
        if !self.motor_on || self.image.is_none() {
            self.carrier_active = false;
            self.tone_carrier_active = false;
            self.dcd_delay_left = 0.0;
            self.dcd_pulse_left = 0.0;
            return;
        }

        self.advance_signal_time(cpu_cycles as f32 / CPU_CLOCK_HZ as f32);

        self.sample_fraction += cpu_cycles as f64 * self.sample_rate as f64 / CPU_CLOCK_HZ;
        let sample_count = self.sample_fraction.floor() as usize;
        self.sample_fraction -= sample_count as f64;

        let dt = 1.0 / self.sample_rate as f32;
        for _ in 0..sample_count {
            let sample = self.current_sample(dt);
            if self.audio_buffer.len() >= self.sample_rate as usize {
                self.audio_buffer.pop_front();
            }
            self.audio_buffer.push_back(sample);
            self.last_sample = sample;
        }
    }

    pub fn is_quiescent(&self, motor_on: bool) -> bool {
        (!motor_on || self.image.is_none())
            && !self.carrier_active
            && !self.tone_carrier_active
            && self.dcd_delay_left <= 0.0
            && self.dcd_pulse_left <= 0.0
    }

    pub fn advance_quiescent_cpu_cycles(&mut self, motor_on: bool) {
        self.motor_on = motor_on;
        if !self.motor_on || self.image.is_none() {
            self.carrier_active = false;
            self.tone_carrier_active = false;
            self.dcd_delay_left = 0.0;
            self.dcd_pulse_left = 0.0;
        }
    }

    fn advance_signal_time(&mut self, mut dt: f32) {
        while dt > 0.0 {
            let Some(image) = self.image.as_ref() else {
                self.carrier_active = false;
                return;
            };
            if self.event_index >= image.events.len() {
                self.carrier_active = false;
                return;
            }
            let event = image.events[self.event_index].clone();
            if self.active_event != Some(self.event_index) {
                self.enter_event(&event);
                self.active_event = Some(self.event_index);
            }

            match event {
                TapeEvent::Tone { .. } | TapeEvent::Gap { .. } => {
                    let tone_active = matches!(event, TapeEvent::Tone { .. });
                    self.carrier_active = tone_active;
                    let step = self.event_time_left.min(dt);
                    self.update_dcd(step, tone_active);
                    self.event_time_left -= step;
                    dt -= step;
                    if self.event_time_left <= 0.0 {
                        self.event_index += 1;
                        self.active_event = None;
                    }
                }
                TapeEvent::Bytes { data, .. } => {
                    if data.is_empty() {
                        self.event_index += 1;
                        self.active_event = None;
                        continue;
                    }
                    if self.byte_index >= data.len() {
                        self.event_index += 1;
                        self.active_event = None;
                        self.byte_index = 0;
                        continue;
                    }
                    self.carrier_active = true;
                    let step = self.frame_time_left.min(dt);
                    self.update_dcd(step, false);
                    self.frame_time_left -= step;
                    dt -= step;
                    if self.frame_time_left <= 0.0 {
                        let mask = ((1u16 << self.bits_per_byte) - 1) as u8;
                        self.ready_bytes.push_back(self.current_byte & mask);
                        self.advance_byte(&data);
                    }
                }
            }
        }
    }

    fn current_sample(&mut self, dt: f32) -> f32 {
        loop {
            let Some(image) = self.image.as_ref() else {
                self.carrier_active = false;
                return 0.0;
            };
            if self.event_index >= image.events.len() {
                self.carrier_active = false;
                return 0.0;
            }
            let event = image.events[self.event_index].clone();
            if self.active_event != Some(self.event_index) {
                self.enter_event(&event);
                self.active_event = Some(self.event_index);
            }

            match event {
                TapeEvent::Tone { freq_hz, .. } => {
                    self.carrier_active = true;
                    return self.square_wave(freq_hz, dt);
                }
                TapeEvent::Gap { .. } => {
                    self.carrier_active = false;
                    return 0.0;
                }
                TapeEvent::Bytes { data, .. } => {
                    if data.is_empty() {
                        self.event_index += 1;
                        self.active_event = None;
                        continue;
                    }
                    if self.byte_index >= data.len() {
                        self.event_index += 1;
                        self.active_event = None;
                        self.byte_index = 0;
                        continue;
                    }
                    self.carrier_active = true;
                    return self.square_wave(FSK_ZERO_HZ, dt);
                }
            }
        }
    }

    fn enter_event(&mut self, event: &TapeEvent) {
        match event {
            TapeEvent::Tone { duration_s, .. } | TapeEvent::Gap { duration_s } => {
                self.event_time_left = *duration_s;
            }
            TapeEvent::Bytes {
                data,
                bits_per_byte,
                baud,
            } => {
                self.byte_index = self.byte_index.min(data.len());
                self.bits_per_byte = (*bits_per_byte).clamp(7, 8).min(self.line_data_bits);
                self.baud = (*baud).max(10.0);
                self.stop_bits = self.line_stop_bits;
                self.bit_index = -1;
                self.bit_time_left = 1.0 / self.baud;
                self.frame_time_left =
                    (1.0 + self.bits_per_byte as f32 + self.stop_bits as f32) / self.baud;
                self.current_byte = data.get(self.byte_index).copied().unwrap_or(0);
            }
        }
    }

    #[allow(dead_code)]
    fn current_bit_value(&self) -> u8 {
        if self.bit_index < 0 {
            0
        } else if self.bit_index >= self.bits_per_byte as i32 {
            1
        } else {
            (self.current_byte >> self.bit_index) & 0x01
        }
    }

    #[allow(dead_code)]
    fn advance_bit(&mut self, data: &[u8]) {
        self.bit_index += 1;
        let frame_bits = self.bits_per_byte as i32 + self.stop_bits as i32 - 1;
        if self.bit_index > frame_bits {
            self.byte_index += 1;
            if self.byte_index >= data.len() {
                self.event_index += 1;
                self.active_event = None;
                self.byte_index = 0;
                self.bit_index = 0;
                self.bit_time_left = 0.0;
                return;
            }
            self.current_byte = data[self.byte_index];
            self.bit_index = -1;
        }
        self.bit_time_left += 1.0 / self.baud;
    }

    fn advance_byte(&mut self, data: &[u8]) {
        self.byte_index += 1;
        if self.byte_index >= data.len() {
            self.event_index += 1;
            self.active_event = None;
            self.byte_index = 0;
            self.frame_time_left = 0.0;
            return;
        }
        self.current_byte = data[self.byte_index];
        self.frame_time_left =
            (1.0 + self.bits_per_byte as f32 + self.stop_bits as f32) / self.baud;
    }

    fn square_wave(&mut self, freq_hz: f32, dt: f32) -> f32 {
        let phase_inc = freq_hz * dt;
        self.phase = (self.phase + phase_inc) % 1.0;
        let raw = if self.phase < 0.5 { 1.0 } else { -1.0 };
        raw * TAPE_AMPLITUDE
    }

    fn update_dcd(&mut self, dt: f32, tone_active: bool) {
        if !tone_active {
            self.tone_carrier_active = false;
            self.dcd_delay_left = 0.0;
            self.dcd_pulse_left = 0.0;
            return;
        }

        if !self.tone_carrier_active {
            self.tone_carrier_active = true;
            self.dcd_delay_left = DCD_PULSE_DELAY_S;
            self.dcd_pulse_left = 0.0;
        }

        if self.dcd_pulse_left > 0.0 {
            self.dcd_pulse_left = (self.dcd_pulse_left - dt).max(0.0);
            return;
        }

        if self.dcd_delay_left > 0.0 {
            self.dcd_delay_left -= dt;
            if self.dcd_delay_left <= 0.0 {
                self.dcd_pulse_left = DCD_PULSE_WIDTH_S;
            }
        }
    }

    pub fn rxd_level(&self) -> bool {
        true
    }

    #[allow(dead_code)]
    pub fn carrier_present(&self) -> bool {
        self.carrier_active
    }

    pub fn dcd_active(&self) -> bool {
        self.dcd_pulse_left > 0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture_path(name: &str) -> Option<PathBuf> {
        let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let parent_root = repo_root.parent().map(PathBuf::from);
        let documents_root = std::env::var_os("HOME").map(|home| {
            let mut path = PathBuf::from(home);
            path.push("Documents");
            path.push("Acorn Proton");
            path
        });
        [
            documents_root.map(|root| root.join("tapes").join(name)),
            Some(repo_root.join("tapes").join(name)),
            parent_root.map(|root| root.join("tapes").join(name)),
        ]
        .into_iter()
        .flatten()
        .find(|path| path.is_file())
    }

    #[test]
    fn parse_minimal_uef() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"UEF File!");
        bytes.extend_from_slice(&[0x00, 0x00, 0x00]);
        bytes.extend_from_slice(&0x0100u16.to_le_bytes());
        bytes.extend_from_slice(&2u32.to_le_bytes());
        bytes.extend_from_slice(&[0x2A, 0x00]);

        let image = parse_uef_bytes(&bytes).expect("parse uef");
        assert_eq!(image.events.len(), 1);
        match &image.events[0] {
            TapeEvent::Bytes { data, .. } => assert_eq!(data, &vec![0x2A, 0x00]),
            _ => panic!("expected bytes event"),
        }
    }

    #[test]
    fn line_framing_can_switch_back_to_eight_bits() {
        let mut player = TapePlayer::new();
        player.load_image(TapeImage {
            events: vec![TapeEvent::Bytes {
                data: vec![0x80],
                bits_per_byte: 8,
                baud: DEFAULT_BAUD,
            }],
        });

        player.set_line_framing(7, 2);
        player.set_line_framing(8, 1);
        player.enter_event(&player.image.as_ref().unwrap().events[0].clone());

        assert_eq!(player.bits_per_byte, 8);
        assert_eq!(player.stop_bits, 1);
    }

    #[test]
    fn rocket_raid_fixture_emits_first_header_bytes_in_timed_mode() {
        let Some(path) = fixture_path("RocketRaid-v2.1_B.uef") else {
            eprintln!("Rocket Raid fixture missing — skipping");
            return;
        };
        let image = TapeImage::load_uef(&path).expect("load Rocket Raid fixture");
        let mut player = TapePlayer::new();
        player.load_image(image);
        player.set_line_framing(8, 1);

        let mut bytes = Vec::new();
        for _ in 0..8_000_000u32 {
            player.tick_cpu_cycle(true);
            while let Some(byte) = player.pop_ready_byte() {
                bytes.push(byte);
                if bytes.len() >= 6 {
                    break;
                }
            }
            if bytes.len() >= 6 {
                break;
            }
        }

        assert_eq!(&bytes, &[0xDC, 0x2A, 0x52, 0x41, 0x49, 0x44]);
    }

    #[test]
    fn rocket_raid_timed_mode_preserves_adjacent_header_bytes() {
        let Some(path) = fixture_path("RocketRaid-v2.1_B.uef") else {
            eprintln!("Rocket Raid fixture missing — skipping");
            return;
        };
        let image = TapeImage::load_uef(&path).expect("load Rocket Raid fixture");
        let mut player = TapePlayer::new();
        player.load_image(image);
        player.set_line_framing(8, 1);

        let mut seen = Vec::new();
        for cycle in 0..10_000_000u32 {
            player.tick_cpu_cycle(true);
            while let Some(byte) = player.pop_ready_byte() {
                seen.push((cycle, byte));
                if seen.len() >= 6 {
                    break;
                }
            }
            if seen.len() >= 6 {
                break;
            }
        }

        assert_eq!(
            seen.iter().map(|(_, byte)| *byte).collect::<Vec<_>>(),
            vec![0xDC, 0x2A, 0x52, 0x41, 0x49, 0x44]
        );
        let deltas: Vec<u32> = seen.windows(2).map(|pair| pair[1].0 - pair[0].0).collect();
        assert!(
            deltas[1..]
                .iter()
                .all(|&delta| (16_500..=16_850).contains(&delta)),
            "expected adjacent header bytes at ~1200 baud, got deltas {deltas:?}"
        );
    }
}
