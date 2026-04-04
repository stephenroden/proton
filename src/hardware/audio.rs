use anyhow::{Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rodio;
use std::collections::VecDeque;
use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, Mutex};

pub struct AudioOutput {
    _stream: cpal::Stream,
}

#[derive(Clone)]
pub struct AudioBuffer {
    inner: Arc<Mutex<AudioBufferState>>,
}

struct AudioBufferState {
    samples: VecDeque<f32>,
    last_sample: f32,
    capacity: usize,
}

pub struct AudioDump {
    writer: hound::WavWriter<std::io::BufWriter<std::fs::File>>,
}

impl AudioOutput {
    pub fn new(buffer: AudioBuffer) -> Result<(Self, u32)> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .context("No default audio output device available")?;
        let supported = device
            .default_output_config()
            .context("Failed to query default audio output config")?;
        let sample_format = supported.sample_format();
        let config: cpal::StreamConfig = supported.clone().into();
        let channels = config.channels as usize;

        let err_fn = |err| eprintln!("audio stream error: {err}");

        let stream = match sample_format {
            cpal::SampleFormat::F32 => {
                build_stream::<f32>(&device, &config, channels, buffer, err_fn)?
            }
            cpal::SampleFormat::I16 => {
                build_stream::<i16>(&device, &config, channels, buffer, err_fn)?
            }
            cpal::SampleFormat::U16 => {
                build_stream::<u16>(&device, &config, channels, buffer, err_fn)?
            }
            other => anyhow::bail!("Unsupported audio sample format: {other:?}"),
        };

        stream.play().context("Failed to start audio stream")?;
        Ok((Self { _stream: stream }, config.sample_rate.0))
    }
}

impl AudioBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            inner: Arc::new(Mutex::new(AudioBufferState {
                samples: VecDeque::with_capacity(capacity),
                last_sample: 0.0,
                capacity,
            })),
        }
    }

    pub fn push_samples(&self, samples: &[f32]) {
        let mut state = self.inner.lock().expect("audio buffer lock poisoned");
        for &sample in samples {
            if state.samples.len() == state.capacity {
                state.samples.pop_front();
            }
            state.samples.push_back(sample);
            state.last_sample = sample;
        }
    }

    pub fn len(&self) -> usize {
        let state = self.inner.lock().expect("audio buffer lock poisoned");
        state.samples.len()
    }

    fn pop_sample(&self) -> f32 {
        let mut state = self.inner.lock().expect("audio buffer lock poisoned");
        state.samples.pop_front().unwrap_or(state.last_sample)
    }
}

impl AudioDump {
    pub fn create(path: &Path, sample_rate: u32) -> Result<Self> {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let writer =
            hound::WavWriter::create(path, spec).context("Failed to create WAV dump file")?;
        Ok(Self { writer })
    }

    pub fn append_samples(&mut self, samples: &[f32]) -> Result<()> {
        for &sample in samples {
            let pcm = (sample.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16;
            self.writer
                .write_sample(pcm)
                .context("Failed to write WAV sample")?;
        }
        Ok(())
    }

    pub fn finalize(self) -> Result<()> {
        self.writer
            .finalize()
            .context("Failed to finalize WAV dump")
    }
}

// Floppy disc sound effects embedded at compile time.
static FLOPPY_SOUND_2: &[u8] = include_bytes!("../assets/sounds/floppy_disc_2.mp3");
static FLOPPY_SOUND_3: &[u8] = include_bytes!("../assets/sounds/floppy_disc_3.mp3");

/// Plays a looping floppy disc sound effect while the FDC is busy.
pub struct FloppyPlayer {
    _stream: rodio::OutputStream,
    stream_handle: rodio::OutputStreamHandle,
    sink: Option<rodio::Sink>,
    use_sound_2: bool,
}

impl FloppyPlayer {
    pub fn new() -> Option<Self> {
        match rodio::OutputStream::try_default() {
            Ok((_stream, stream_handle)) => Some(Self {
                _stream,
                stream_handle,
                sink: None,
                use_sound_2: true,
            }),
            Err(err) => {
                eprintln!("Warning: floppy sound disabled: {err}");
                None
            }
        }
    }

    /// Start looping the floppy sound. `alt` alternates between the two files.
    pub fn start(&mut self, alt: bool) {
        if self.sink.is_some() {
            return;
        }
        let data: &'static [u8] = if alt { FLOPPY_SOUND_2 } else { FLOPPY_SOUND_3 };
        let Ok(sink) = rodio::Sink::try_new(&self.stream_handle) else {
            return;
        };
        if let Ok(source) = rodio::Decoder::new(Cursor::new(data)) {
            sink.append(rodio::source::Source::repeat_infinite(source));
            sink.play();
            self.sink = Some(sink);
            self.use_sound_2 = alt;
        }
    }

    pub fn stop(&mut self) {
        if let Some(sink) = self.sink.take() {
            sink.stop();
        }
    }

    pub fn is_playing(&self) -> bool {
        self.sink.is_some()
    }
}

fn build_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    channels: usize,
    buffer: AudioBuffer,
    err_fn: impl FnMut(cpal::StreamError) + Send + 'static,
) -> Result<cpal::Stream>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [T], _| {
                for frame in data.chunks_exact_mut(channels) {
                    let sample = buffer.pop_sample();
                    let converted = T::from_sample(sample);
                    for out in frame {
                        *out = converted;
                    }
                }
            },
            err_fn,
            None,
        )
        .context("Failed to build audio output stream")?;
    Ok(stream)
}
