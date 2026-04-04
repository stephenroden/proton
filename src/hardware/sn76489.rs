use std::collections::VecDeque;

const CPU_CLOCK_HZ: f64 = 2_000_000.0;
const PSG_CLOCK_HZ: f64 = 4_000_000.0;
const DEFAULT_SAMPLE_RATE: u32 = 48_000;
const NOISE_LFSR_RESET: u16 = 0x8000;
const MAX_BUFFERED_SAMPLES: usize = DEFAULT_SAMPLE_RATE as usize / 4;
const VOLUME_TABLE: [f32; 16] = [
    1.0, 0.7943, 0.6310, 0.5012, 0.3981, 0.3162, 0.2512, 0.1995, 0.1585, 0.1259, 0.1000, 0.0794,
    0.0631, 0.0501, 0.0398, 0.0,
];

pub struct Sn76489 {
    tone_freq: [u16; 3],
    tone_atten: [u8; 3],
    noise_ctrl: u8,
    noise_atten: u8,
    latch: u8,
    tone_counters: [u16; 3],
    tone_outputs: [bool; 3],
    noise_counter: u16,
    noise_output: bool,
    lfsr: u16,
    sample_rate: u32,
    psg_clock_fraction: f64,
    sample_fraction: f64,
    sample_buffer: VecDeque<f32>,
    last_sample: f32,
}

impl Sn76489 {
    pub fn new() -> Self {
        Self {
            tone_freq: [0; 3],
            tone_atten: [15; 3],
            noise_ctrl: 0,
            noise_atten: 15,
            latch: 0,
            tone_counters: [1; 3],
            tone_outputs: [true; 3],
            noise_counter: 16,
            noise_output: true,
            lfsr: NOISE_LFSR_RESET,
            sample_rate: DEFAULT_SAMPLE_RATE,
            psg_clock_fraction: 0.0,
            sample_fraction: 0.0,
            sample_buffer: VecDeque::with_capacity(MAX_BUFFERED_SAMPLES),
            last_sample: 0.0,
        }
    }

    pub fn write(&mut self, val: u8) {
        if val & 0x80 != 0 {
            self.latch = (val >> 5) & 0x03;
            let is_volume = (val & 0x10) != 0;
            if is_volume {
                self.set_attenuation(self.latch, val & 0x0F);
            } else if self.latch < 3 {
                let ch = self.latch as usize;
                self.tone_freq[ch] = (self.tone_freq[ch] & 0x03F0) | (val & 0x0F) as u16;
                self.reset_tone_counter(ch);
            } else {
                self.noise_ctrl = val & 0x07;
                self.reset_noise();
            }
        } else if self.latch < 3 {
            let ch = self.latch as usize;
            self.tone_freq[ch] = (self.tone_freq[ch] & 0x000F) | (((val & 0x3F) as u16) << 4);
            self.reset_tone_counter(ch);
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sample_rate = sample_rate.max(1);
        self.psg_clock_fraction = 0.0;
        self.sample_fraction = 0.0;
        self.sample_buffer.clear();
        self.last_sample = 0.0;
    }

    #[cfg(test)]
    pub fn tone_attenuation(&self, ch: usize) -> u8 {
        self.tone_atten[ch]
    }

    pub fn advance_cpu_cycles(&mut self, cpu_cycles: u32) {
        if cpu_cycles == 0 {
            return;
        }
        self.sample_fraction += cpu_cycles as f64 * self.sample_rate as f64 / CPU_CLOCK_HZ;
        let sample_count = self.sample_fraction.floor() as usize;
        self.sample_fraction -= sample_count as f64;

        for _ in 0..sample_count {
            let sample = self.next_sample();
            if self.sample_buffer.len() == MAX_BUFFERED_SAMPLES {
                self.sample_buffer.pop_front();
            }
            self.sample_buffer.push_back(sample);
            self.last_sample = sample;
        }
    }

    #[cfg(test)]
    pub fn render_interleaved<T>(&mut self, data: &mut [T], channels: usize)
    where
        T: cpal::Sample + cpal::FromSample<f32>,
    {
        if channels == 0 {
            return;
        }
        for frame in data.chunks_exact_mut(channels) {
            let sample = self.pop_sample();
            let converted = T::from_sample(sample);
            for out in frame {
                *out = converted;
            }
        }
    }

    pub fn take_samples(&mut self) -> Vec<f32> {
        self.sample_buffer.drain(..).collect()
    }

    fn next_sample(&mut self) -> f32 {
        let clocks_per_sample = PSG_CLOCK_HZ / self.sample_rate as f64;
        self.psg_clock_fraction += clocks_per_sample;
        let whole_clocks = self.psg_clock_fraction.floor() as u32;
        self.psg_clock_fraction -= whole_clocks as f64;

        if whole_clocks == 0 {
            return self.mix();
        }

        let mut accum = 0.0f32;
        for _ in 0..whole_clocks {
            self.step_clock();
            accum += self.mix();
        }

        accum / whole_clocks as f32
    }

    #[cfg(test)]
    fn pop_sample(&mut self) -> f32 {
        self.sample_buffer.pop_front().unwrap_or(self.last_sample)
    }

    fn step_clock(&mut self) {
        let mut tone3_toggled = false;

        for ch in 0..3 {
            if self.tone_counters[ch] > 0 {
                self.tone_counters[ch] -= 1;
            }
            if self.tone_counters[ch] == 0 {
                self.tone_outputs[ch] = !self.tone_outputs[ch];
                self.reset_tone_counter(ch);
                if ch == 2 {
                    tone3_toggled = true;
                }
            }
        }

        if (self.noise_ctrl & 0x03) == 0x03 {
            if tone3_toggled {
                self.shift_noise();
            }
            return;
        }

        if self.noise_counter > 0 {
            self.noise_counter -= 1;
        }
        if self.noise_counter == 0 {
            self.shift_noise();
            self.noise_counter = self.noise_period();
        }
    }

    fn shift_noise(&mut self) {
        let feedback = if self.noise_ctrl & 0x04 != 0 {
            ((self.lfsr ^ (self.lfsr >> 3)) & 0x0001) != 0
        } else {
            (self.lfsr & 0x0001) != 0
        };
        self.lfsr >>= 1;
        if feedback {
            self.lfsr |= 0x8000;
        }
        self.noise_output = (self.lfsr & 0x0001) != 0;
    }

    fn mix(&self) -> f32 {
        let mut sample = 0.0f32;

        for ch in 0..3 {
            let volume = VOLUME_TABLE[self.tone_atten[ch] as usize];
            if volume == 0.0 {
                continue;
            }
            let polarity = if self.tone_outputs[ch] { 1.0 } else { -1.0 };
            sample += polarity * volume;
        }

        let noise_volume = VOLUME_TABLE[self.noise_atten as usize];
        if noise_volume != 0.0 {
            let polarity = if self.noise_output { 1.0 } else { -1.0 };
            sample += polarity * noise_volume;
        }

        (sample / 4.0).clamp(-1.0, 1.0)
    }

    fn set_attenuation(&mut self, latch: u8, atten: u8) {
        match latch {
            0..=2 => self.tone_atten[latch as usize] = atten.min(15),
            3 => self.noise_atten = atten.min(15),
            _ => {}
        }
    }

    fn reset_tone_counter(&mut self, ch: usize) {
        self.tone_counters[ch] = self.tone_period(ch);
    }

    fn tone_period(&self, ch: usize) -> u16 {
        // On the SN76489, a tone register value of 0 is treated as 0x400.
        // Treating it as 1 produces an unrealistically high chirp while the
        // CPU is still writing the split low/high frequency bytes.
        let register = match self.tone_freq[ch] & 0x03FF {
            0 => 0x0400,
            value => value,
        };
        register.saturating_mul(16)
    }

    fn noise_period(&self) -> u16 {
        match self.noise_ctrl & 0x03 {
            0 => 16,
            1 => 32,
            2 => 64,
            3 => self.tone_period(2),
            _ => 16,
        }
    }

    fn reset_noise(&mut self) {
        self.lfsr = NOISE_LFSR_RESET;
        self.noise_output = true;
        self.noise_counter = self.noise_period();
    }
}

#[cfg(test)]
mod tests {
    use super::Sn76489;

    #[test]
    fn latched_tone_frequency_and_volume_are_applied() {
        let mut psg = Sn76489::new();
        psg.write(0x80 | 0x05);
        psg.write(0x10);
        psg.write(0x90 | 0x00);
        psg.advance_cpu_cycles(20_000);

        let mut samples = [0.0f32; 64];
        psg.render_interleaved(&mut samples, 1);

        assert!(samples.iter().any(|s| s.abs() > 0.01));
    }

    #[test]
    fn silent_channels_produce_silence() {
        let mut psg = Sn76489::new();
        psg.advance_cpu_cycles(5_000);
        let mut samples = [0.0f32; 32];
        psg.render_interleaved(&mut samples, 1);

        assert!(samples.iter().all(|s| s.abs() < 0.0001));
    }

    #[test]
    fn zero_tone_period_does_not_become_ultrasonic() {
        let mut psg = Sn76489::new();
        psg.write(0x80);
        psg.write(0x90);
        psg.advance_cpu_cycles(40_000);

        let mut samples = [0.0f32; 256];
        psg.render_interleaved(&mut samples, 1);

        let transitions = samples
            .windows(2)
            .filter(|pair| pair[0].signum() != pair[1].signum())
            .count();
        assert!(
            transitions < 8,
            "zero divider should not generate a high-pitched chirp"
        );
    }
}
