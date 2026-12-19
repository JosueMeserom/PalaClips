use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use wasapi::{
    AudioClient, AudioClock, AudioRenderClient, DeviceEnumerator, DeviceEventCallbacks,
    DeviceEventRegistration, Direction, Handle, Role, SampleType, StreamMode, WaveFormat,
};

use super::voices::{CHANNELS, RATE};
use crate::clock::Hns;
use crate::error::{EngineError, Result};

const BUFFER: Hns = Hns::from_millis(40);
const WAIT_MS: u32 = 200;
const SILENT_PERIOD: Duration = Duration::from_millis(10);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Heard {
    pub secs: f64,
    pub at: Hns,
}

pub trait Output {
    fn wait(&mut self);
    fn available(&mut self) -> Result<usize>;
    fn write(&mut self, samples: &[f32]) -> Result<()>;
    fn start(&mut self) -> Result<()>;
    fn stop(&mut self) -> Result<()>;
    fn reset(&mut self) -> Result<()>;
    fn heard(&mut self) -> Result<Heard>;
}

pub struct Speaker {
    client: AudioClient,
    render: AudioRenderClient,
    clock: AudioClock,
    frequency: u64,
    event: Handle,
    bytes: Vec<u8>,
}

impl Speaker {
    pub fn open() -> Result<Self> {
        let device = DeviceEnumerator::new()
            .and_then(|devices| devices.get_default_device(&Direction::Render))
            .map_err(audio_error)?;
        let mut client = device.get_iaudioclient().map_err(audio_error)?;
        client
            .initialize_client(
                &WaveFormat::new(32, 32, &SampleType::Float, RATE as usize, CHANNELS, None),
                &Direction::Render,
                &StreamMode::EventsShared {
                    autoconvert: true,
                    buffer_duration_hns: BUFFER.0,
                },
            )
            .map_err(audio_error)?;
        let event = client.set_get_eventhandle().map_err(audio_error)?;
        let render = client.get_audiorenderclient().map_err(audio_error)?;
        let clock = client.get_audioclock().map_err(audio_error)?;
        let frequency = clock.get_frequency().map_err(audio_error)?.max(1);
        Ok(Self {
            client,
            render,
            clock,
            frequency,
            event,
            bytes: Vec::new(),
        })
    }
}

impl Output for Speaker {
    fn wait(&mut self) {
        if self.event.wait_for_event(WAIT_MS).is_err() {
            tracing::debug!("la sortie audio ne demande plus de son");
        }
    }

    fn available(&mut self) -> Result<usize> {
        self.client
            .get_available_space_in_frames()
            .map(|frames| frames as usize)
            .map_err(audio_error)
    }

    fn write(&mut self, samples: &[f32]) -> Result<()> {
        self.bytes.clear();
        self.bytes
            .extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
        self.render
            .write_to_device(samples.len() / CHANNELS, &self.bytes, None)
            .map_err(audio_error)
    }

    fn start(&mut self) -> Result<()> {
        self.client.start_stream().map_err(audio_error)
    }

    fn stop(&mut self) -> Result<()> {
        self.client.stop_stream().map_err(audio_error)
    }

    fn reset(&mut self) -> Result<()> {
        self.client.reset_stream().map_err(audio_error)
    }

    fn heard(&mut self) -> Result<Heard> {
        let (position, at) = self.clock.get_position().map_err(audio_error)?;
        Ok(Heard {
            secs: position as f64 / self.frequency as f64,
            at: Hns(at as i64),
        })
    }
}

#[derive(Debug, Default)]
pub struct Silence {
    written: i64,
    played: i64,
    since: Option<Hns>,
}

impl Silence {
    fn position(&self, now: Hns) -> i64 {
        let running = self
            .since
            .map_or(0, |since| (now - since).to_samples(RATE).max(0));
        (self.played + running).min(self.written)
    }
}

impl Output for Silence {
    fn wait(&mut self) {
        std::thread::sleep(SILENT_PERIOD);
    }

    fn available(&mut self) -> Result<usize> {
        let waiting = self.written - self.position(Hns::now());
        Ok((BUFFER.to_samples(RATE) - waiting).max(0) as usize)
    }

    fn write(&mut self, samples: &[f32]) -> Result<()> {
        let now = Hns::now();
        if self.since.is_some() {
            self.played = self.position(now);
            self.since = Some(now);
        }
        self.written += (samples.len() / CHANNELS) as i64;
        Ok(())
    }

    fn start(&mut self) -> Result<()> {
        self.since = Some(Hns::now());
        Ok(())
    }

    fn stop(&mut self) -> Result<()> {
        self.played = self.position(Hns::now());
        self.since = None;
        Ok(())
    }

    fn reset(&mut self) -> Result<()> {
        *self = Self::default();
        Ok(())
    }

    fn heard(&mut self) -> Result<Heard> {
        let at = Hns::now();
        Ok(Heard {
            secs: self.position(at) as f64 / f64::from(RATE),
            at,
        })
    }
}

pub struct DefaultOutputWatch {
    changed: Arc<AtomicBool>,
    _registration: DeviceEventRegistration,
}

impl DefaultOutputWatch {
    pub fn new() -> Result<Self> {
        let changed = Arc::new(AtomicBool::new(false));
        let mut callbacks = DeviceEventCallbacks::new();
        callbacks.set_default_device_callback({
            let changed = changed.clone();
            move |direction, role, _| {
                if matches!((direction, role), (Direction::Render, Role::Console)) {
                    changed.store(true, Ordering::Release);
                }
            }
        });
        let registration = DeviceEnumerator::new()
            .and_then(|devices| devices.register_notification_callback(callbacks))
            .map_err(audio_error)?;
        Ok(Self {
            changed,
            _registration: registration,
        })
    }

    pub fn take_change(&self) -> bool {
        self.changed.swap(false, Ordering::AcqRel)
    }
}

fn audio_error(error: wasapi::WasapiError) -> EngineError {
    EngineError::Audio(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_device_time_passes_only_over_what_was_written() {
        let mut silence = Silence {
            written: 4_800,
            ..Silence::default()
        };
        assert_eq!(silence.position(Hns::now()), 0);
        silence.since = Some(Hns::ZERO);
        assert_eq!(silence.position(Hns::from_millis(50)), 2_400);
        assert_eq!(silence.position(Hns::from_millis(500)), 4_800);
    }

    #[test]
    fn a_pause_without_a_device_keeps_the_position() {
        let mut silence = Silence::default();
        silence.start().expect("start");
        silence.write(&[0.0; 960]).expect("write");
        std::thread::sleep(Duration::from_millis(20));
        silence.stop().expect("stop");
        let paused = silence.heard().expect("heard").secs;
        assert!((paused - 0.01).abs() < 1e-9, "{paused}");
        silence.reset().expect("reset");
        assert_eq!(silence.heard().expect("heard").secs, 0.0);
    }
}
