use std::{os::windows::ffi::OsStrExt, path::Path};
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
    },
    core::PCWSTR,
};

pub(super) const RATE: usize = 48_000;
pub const FRAME_COUNT: usize = 984 * 960;
const SOURCE_FRAME_LIMIT: usize = FRAME_COUNT + RATE * 4;

struct Media;
impl Drop for Media {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

pub const MAX_MS: u64 = (FRAME_COUNT as u64 * 1000) / RATE as u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clip {
    pub start_ms: u64,
    pub end_ms: u64,
}

impl Clip {
    pub fn valid(self) -> bool {
        (1..=MAX_MS).contains(&self.end_ms.saturating_sub(self.start_ms))
    }
}

pub struct Waveform {
    pub duration_ms: u64,
    /// Peak amplitude for each 100 ms interval.
    pub peaks: Vec<u8>,
}

impl Media {
    fn start() -> windows::core::Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            if let Err(error) = MFStartup(MF_VERSION, 0) {
                CoUninitialize();
                return Err(error);
            }
        }
        Ok(Self)
    }
}

pub fn waveform(path: &Path, cancel: &std::sync::atomic::AtomicBool) -> Result<Waveform, String> {
    let mut peaks = Vec::new();
    let mut frames = 0u64;
    let (rate, _) = visit_pcm(path, |pcm, rate, channels| {
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return false;
        }
        for frame in pcm.chunks_exact(channels * 2) {
            let peak = frame
                .chunks_exact(2)
                .map(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs() / 129)
                .max()
                .unwrap_or(0) as u8;
            let bin = (frames / (rate as u64 / 10)) as usize;
            if bin == peaks.len() {
                peaks.push(peak);
            } else {
                peaks[bin] = peaks[bin].max(peak);
            }
            frames += 1;
        }
        true
    })
    .map_err(|error| error.to_string())?;
    let duration_ms = frames * 1000 / rate as u64;
    if duration_ms == 0 {
        return Err("empty audio".into());
    }
    Ok(Waveform { duration_ms, peaks })
}

/// Decode only the samples needed for the bank, skipping earlier samples in
/// the media reader without retaining them. Explicit clips preserve the onset.
pub fn read_audio(path: &Path, clip: Option<Clip>) -> Result<Vec<f32>, String> {
    if clip.is_some_and(|clip| !clip.valid()) {
        return Err("invalid ringtone interval".into());
    }
    let mut input = Vec::new();
    let mut cursor = 0u64;
    let (rate, channels) = visit_pcm(path, |bytes, rate, channels| {
        let to_frames = |ms: u64| ms.saturating_mul(rate as u64) / 1000;
        let (start, end) = clip
            .map_or((0, (SOURCE_FRAME_LIMIT * rate / RATE + 2) as u64), |clip| {
                (to_frames(clip.start_ms), to_frames(clip.end_ms))
            });
        let frames = (bytes.len() / (2 * channels)) as u64;
        let first = start.saturating_sub(cursor).min(frames) as usize * channels * 2;
        let last = end.saturating_sub(cursor).min(frames) as usize * channels * 2;
        input.extend(
            bytes[first..last]
                .chunks_exact(2)
                .map(|s| i16::from_le_bytes([s[0], s[1]])),
        );
        cursor += frames;
        cursor < end
    })
    .map_err(|error| error.to_string())?;
    if clip.is_some_and(|clip| cursor < clip.end_ms.saturating_mul(rate as u64) / 1000) {
        return Err("ringtone interval exceeds the audio file".into());
    }
    let peak = input
        .iter()
        .map(|sample| sample.unsigned_abs())
        .max()
        .unwrap_or(0);
    if peak == 0 {
        return Err("the audio file has no audible samples".into());
    }

    // Skip leading silence so the ringtone is audible during short previews.
    // Leave a few milliseconds before the onset for a click-free fade-in.
    let threshold = (peak / 20).clamp(1, 328);
    let onset = input
        .iter()
        .position(|sample| sample.unsigned_abs() >= threshold)
        .unwrap();
    let start = if clip.is_some() {
        0
    } else {
        (onset / channels).saturating_sub(rate / 200)
    };
    let input = &input[start * channels..];
    let input_frames = input.len() / channels;
    let rendered_frames = (input_frames * RATE / rate).min(FRAME_COUNT);
    // Use the same gain on both channels and leave headroom for Opus.
    let used_frames = ((rendered_frames * rate).div_ceil(RATE) + 1).min(input_frames);
    let used_samples = used_frames * channels;
    let peak = input[..used_samples]
        .iter()
        .map(|sample| sample.unsigned_abs())
        .max()
        .unwrap_or(1)
        .max(1);
    let gain = (0.60 / f32::from(peak)).min(12.0 / 32768.0);
    let mut stereo = vec![0.; FRAME_COUNT * 2];
    let fade_out_frames = if clip.is_some() { RATE / 50 } else { RATE / 2 };
    for index in 0..rendered_frames {
        let scaled = index * rate;
        let src = (scaled / RATE).min(input_frames - 1);
        let follow = (src + 1).min(input_frames - 1);
        let t = (scaled % RATE) as f32 / RATE as f32;
        let fade_in = (index as f32 / (RATE / 250) as f32).min(1.);
        let fade_out = ((rendered_frames - index) as f32 / fade_out_frames as f32).min(1.);
        for channel in 0..2 {
            let source_channel = channel.min(channels - 1);
            let a = f32::from(input[src * channels + source_channel]);
            let b = f32::from(input[follow * channels + source_channel]);
            stereo[index * 2 + channel] = (a + (b - a) * t) * gain * fade_in * fade_out;
        }
    }
    Ok(stereo)
}

fn visit_pcm(
    path: &Path,
    mut visit: impl FnMut(&[u8], usize, usize) -> bool,
) -> windows::core::Result<(usize, usize)> {
    let _media = Media::start()?;
    let name: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let reader = MFCreateSourceReaderFromURL(PCWSTR(name.as_ptr()), None)?;
        let audio = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
        let media = MFCreateMediaType()?;
        media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        media.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        reader.SetCurrentMediaType(audio, None, &media)?;
        let actual = reader.GetCurrentMediaType(audio)?;
        let channels = actual.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)? as usize;
        let rate = actual.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)? as usize;
        let bits = actual.GetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE)?;
        if !matches!(channels, 1 | 2) || !(8_000..=192_000).contains(&rate) || bits != 16 {
            return Err(windows::core::Error::new(
                windows::core::HRESULT(0x80070057u32 as i32),
                "expected a mono or stereo MP3/WAV decoded as PCM16",
            ));
        }
        loop {
            let mut flags = 0;
            let mut sample = None;
            reader.ReadSample(audio, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                return Err(windows::core::Error::new(
                    windows::core::HRESULT(0x80070057u32 as i32),
                    "audio format changed during decoding",
                ));
            }
            if let Some(sample) = sample {
                let buffer = sample.ConvertToContiguousBuffer()?;
                let mut bytes = std::ptr::null_mut();
                let mut length = 0;
                buffer.Lock(&mut bytes, None, Some(&mut length))?;
                let more = bytes.is_null()
                    || visit(
                        std::slice::from_raw_parts(bytes, length as usize),
                        rate,
                        channels,
                    );
                buffer.Unlock()?;
                if !more {
                    break;
                }
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
        }
        Ok((rate, channels))
    }
}
