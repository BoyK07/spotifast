//! Plays one short spoken clip through the output device, beside whatever
//! else plays. The DJ's voice comes through here; the songs never do.
//!
//! The device is opened for the clip on a thread of its own and let go when
//! the clip has played, so nothing is held between clips.

use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use fastframe_audio::{Buffer, BufferSize, Output, OutputOptions, Render};
use symphonia::core::{
    audio::SampleBuffer, codecs::DecoderOptions, errors::Error as DecodeError,
    formats::FormatOptions, io::MediaSourceStream, meta::MetadataOptions, probe::Hint,
};

/// A clip longer than this is not narration.
const MAX_FRAMES: usize = 44_100 * 120;
/// How long to keep the device after the last frame, for what it still holds.
const DRAIN: Duration = Duration::from_millis(400);
/// How often the playing thread looks at the device and the cancel flag.
const POLL: Duration = Duration::from_millis(50);

/// Decoded speech: interleaved samples at the clip's own rate.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    samples: Vec<f32>,
    rate: u32,
    channels: u16,
}

impl Clip {
    pub fn new(samples: Vec<f32>, rate: u32, channels: u16) -> Self {
        Self {
            samples,
            rate,
            channels: channels.max(1),
        }
    }

    pub fn decode(mp3: Vec<u8>) -> Result<Self, String> {
        let stream = MediaSourceStream::new(Box::new(Cursor::new(mp3)), Default::default());
        let mut hint = Hint::new();
        hint.with_extension("mp3");
        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                stream,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .map_err(|error| error.to_string())?;
        let mut format = probed.format;
        let track = format
            .default_track()
            .ok_or("the clip has no audio")?
            .clone();
        let mut decoder = symphonia::default::get_codecs()
            .make(&track.codec_params, &DecoderOptions::default())
            .map_err(|error| error.to_string())?;
        let mut samples = Vec::new();
        let mut spec = None;
        loop {
            let packet = match format.next_packet() {
                Ok(packet) => packet,
                Err(DecodeError::IoError(_) | DecodeError::ResetRequired) => break,
                Err(error) => return Err(error.to_string()),
            };
            if packet.track_id() != track.id {
                continue;
            }
            let decoded = match decoder.decode(&packet) {
                Ok(decoded) => decoded,
                Err(DecodeError::DecodeError(_)) => continue,
                Err(error) => return Err(error.to_string()),
            };
            let found = *decoded.spec();
            let mut buffer = SampleBuffer::<f32>::new(decoded.capacity() as u64, found);
            buffer.copy_interleaved_ref(decoded);
            samples.extend_from_slice(buffer.samples());
            spec = Some(found);
            if samples.len() > MAX_FRAMES * 2 {
                return Err("the clip is too long".into());
            }
        }
        let spec = spec.ok_or("the clip has no audio")?;
        Ok(Self::new(
            samples,
            spec.rate,
            spec.channels.count().clamp(1, 2) as u16,
        ))
    }

    fn frames(&self) -> usize {
        self.samples.len() / usize::from(self.channels)
    }
}

/// What one clip needs from the device: where it is in the clip, and how far
/// the device's rate is from the clip's.
struct ClipRender {
    clip: Arc<Clip>,
    gain: f32,
    position: f64,
    step: f64,
    channels: usize,
    played: Arc<AtomicBool>,
}

impl ClipRender {
    fn sample(&self, frame: usize, channel: usize) -> f32 {
        let clip_channels = usize::from(self.clip.channels);
        self.clip
            .samples
            .get(frame * clip_channels + channel % clip_channels)
            .copied()
            .unwrap_or(0.0)
    }
}

impl Render for ClipRender {
    fn configure(&mut self, sample_rate: u32, channels: u16) {
        self.step = f64::from(self.clip.rate) / f64::from(sample_rate.max(1));
        self.channels = usize::from(channels.max(1));
    }

    fn render(&mut self, out: &mut [f32]) {
        let frames = self.clip.frames();
        for frame in out.chunks_mut(self.channels) {
            let index = self.position as usize;
            if index >= frames {
                frame.fill(0.0);
                self.played.store(true, Ordering::Release);
                continue;
            }
            let fraction = (self.position - index as f64) as f32;
            for (channel, slot) in frame.iter_mut().enumerate() {
                let now = self.sample(index, channel);
                let next = if index + 1 < frames {
                    self.sample(index + 1, channel)
                } else {
                    now
                };
                *slot = ((now + (next - now) * fraction) * self.gain).clamp(-1.0, 1.0);
            }
            self.position += self.step;
        }
    }
}

/// A clip being spoken. Dropping it cuts the clip off.
pub struct Speaker {
    over: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
}

impl Speaker {
    /// Starts `clip` at `gain` on the saved output `device`. It is over once
    /// the clip has played or the device could not be opened.
    pub fn say(clip: Arc<Clip>, gain: f32, device: Option<String>, buffer_ms: u32) -> Self {
        let over = Arc::new(AtomicBool::new(false));
        let cancel = Arc::new(AtomicBool::new(false));
        let speaker = Self {
            over: Arc::clone(&over),
            cancel: Arc::clone(&cancel),
        };
        let spawned = std::thread::Builder::new().name("dj-voice".into()).spawn({
            let over = Arc::clone(&over);
            move || {
                if let Err(error) = play(clip, gain, device, buffer_ms, &cancel) {
                    log::warn!("the DJ's voice could not play: {error}");
                }
                over.store(true, Ordering::Release);
            }
        });
        if spawned.is_err() {
            speaker.over.store(true, Ordering::Release);
        }
        speaker
    }

    /// Whether the clip has played, or could not.
    pub fn is_over(&self) -> bool {
        self.over.load(Ordering::Acquire)
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

fn play(
    clip: Arc<Clip>,
    gain: f32,
    device: Option<String>,
    buffer_ms: u32,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let device = crate::sink::Saved::now(device.as_deref()).device();
    let options = OutputOptions {
        device,
        channels: 2,
        sample_rate: Some(clip.rate),
        buffer: Buffer::FixedOnWindows(BufferSize::Duration(Duration::from_millis(u64::from(
            buffer_ms.clamp(20, 500),
        )))),
        follow_default: false,
        release_after: None,
        media_name: Some("Spotify DJ".to_owned()),
        ..OutputOptions::default()
    };
    let played = Arc::new(AtomicBool::new(false));
    let render = ClipRender {
        clip,
        gain,
        position: 0.0,
        step: 1.0,
        channels: 2,
        played: Arc::clone(&played),
    };
    let mut output = Output::open(options, render).map_err(|error| error.to_string())?;
    while !played.load(Ordering::Acquire) && !cancel.load(Ordering::Acquire) {
        std::thread::sleep(POLL);
        output.maintain();
        if output.failed() {
            return Err("the output failed".into());
        }
    }
    if !cancel.load(Ordering::Acquire) {
        std::thread::sleep(DRAIN);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(clip: Clip, rate: u32, channels: u16, frames: usize) -> Vec<f32> {
        let mut render = ClipRender {
            clip: Arc::new(clip),
            gain: 1.0,
            position: 0.0,
            step: 1.0,
            channels: 2,
            played: Arc::default(),
        };
        render.configure(rate, channels);
        let mut out = vec![0.0; frames * usize::from(channels)];
        render.render(&mut out);
        out
    }

    #[test]
    fn a_mono_clip_plays_on_both_channels_and_then_falls_silent() {
        let out = render(Clip::new(vec![0.5, -0.5], 44_100, 1), 44_100, 2, 4);
        assert_eq!(out, [0.5, 0.5, -0.5, -0.5, 0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn a_device_at_twice_the_rate_plays_every_clip_frame_twice_over() {
        let out = render(Clip::new(vec![0.0, 1.0], 44_100, 1), 88_200, 1, 4);
        assert_eq!(out, [0.0, 0.5, 1.0, 1.0]);
    }

    #[test]
    fn the_clip_is_over_once_the_device_asked_for_more_than_it_has() {
        let mut render = ClipRender {
            clip: Arc::new(Clip::new(vec![0.1; 4], 44_100, 1)),
            gain: 1.0,
            position: 0.0,
            step: 1.0,
            channels: 1,
            played: Arc::default(),
        };
        let mut out = [0.0; 4];
        render.render(&mut out);
        assert!(!render.played.load(Ordering::Acquire));
        render.render(&mut out);
        assert!(render.played.load(Ordering::Acquire));
    }

    #[test]
    fn something_that_is_not_an_mp3_does_not_decode() {
        assert!(Clip::decode(b"not audio at all".to_vec()).is_err());
    }
}
