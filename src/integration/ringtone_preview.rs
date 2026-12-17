use super::{observer::log_event, ringtone_audio, ringtone_native};
use std::{
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    time::Duration,
};

const PREVIEW: Duration = Duration::from_secs(3);
static WORKER: OnceLock<Mutex<Option<Sender<Request>>>> = OnceLock::new();
static PLAYING: AtomicBool = AtomicBool::new(false);
const DEFAULT_VOLUME: u8 = 40;
const VOLUME_FILE: &str = "ringtone-preview-volume.txt";
static VOLUME: AtomicU8 = AtomicU8::new(DEFAULT_VOLUME);

pub fn load_volume() {
    let saved = crate::wallpaper::preference_path(VOLUME_FILE)
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|value| value.trim().parse::<u8>().ok())
        .filter(|&value| value <= 100);
    VOLUME.store(saved.unwrap_or(DEFAULT_VOLUME), Ordering::Release);
}

pub fn volume() -> u8 {
    VOLUME.load(Ordering::Acquire)
}

pub fn set_volume(value: u8) -> std::io::Result<()> {
    let path = crate::wallpaper::preference_path(VOLUME_FILE)
        .ok_or_else(|| std::io::Error::other("preferences unavailable"))?;
    crate::wallpaper::write_preference(&path, &value.to_string())?;
    VOLUME.store(value, Ordering::Release);
    Ok(())
}

pub fn playing() -> bool {
    PLAYING.load(Ordering::Acquire)
}

enum Request {
    Play(String, Option<ringtone_native::Clip>, bool),
    Stop,
}

#[link(name = "winmm")]
unsafe extern "system" {
    fn PlaySoundW(sound: *const u16, module: usize, flags: u32) -> i32;
}

pub fn play(name: &str, clip: Option<ringtone_native::Clip>, full: bool) {
    let mut worker = WORKER
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if worker.is_none() {
        let (sender, receiver) = mpsc::channel();
        if std::thread::Builder::new()
            .name("BSVI ringtone preview".into())
            .spawn(move || run(receiver))
            .is_err()
        {
            log_event("BSVI ringtone preview: could not start audio worker");
            return;
        }
        *worker = Some(sender);
    }
    if let Some(sender) = &*worker {
        let _ = sender.send(Request::Play(name.to_owned(), clip, full));
    }
}

pub fn stop() {
    if let Some(worker) = WORKER.get() {
        let worker = worker.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(sender) = &*worker {
            let _ = sender.send(Request::Stop);
        }
    }
}

fn run(receiver: Receiver<Request>) {
    let mut request = receiver.recv();
    while let Ok(next) = request {
        let Request::Play(name, clip, full) = next else {
            request = receiver.recv();
            continue;
        };
        let pcm = ringtone_native::preview_audio(&name, clip);
        if let Ok(newer) = receiver.try_recv() {
            request = Ok(newer);
            continue;
        }
        let pcm = match pcm {
            Ok(pcm) => pcm,
            Err(error) => {
                log_event(&format!(
                    "BSVI ringtone preview: could not read {name:?} ({error})"
                ));
                request = receiver.recv();
                continue;
            }
        };
        let duration = clip.map_or(PREVIEW, |clip| {
            Duration::from_millis(clip.end_ms - clip.start_ms)
        });
        let duration = if full {
            duration
        } else {
            duration.min(PREVIEW)
        };
        let wave = wave_bytes(&pcm, duration, volume());
        // The wave buffer must stay alive until asynchronous playback has stopped.
        const ASYNC_MEMORY: u32 = 0x0001 | 0x0002 | 0x0004 | 0x0010; // async, no fallback, memory, no stop
        if unsafe { PlaySoundW(wave.as_ptr().cast(), 0, ASYNC_MEMORY) } == 0 {
            log_event("BSVI ringtone preview: Windows could not play the clip");
            request = receiver.recv();
            continue;
        }
        PLAYING.store(true, Ordering::Release);
        log_event(&format!("BSVI ringtone preview: playing {name:?}"));
        let next = receiver.recv_timeout(duration);
        unsafe { PlaySoundW(std::ptr::null(), 0, 0) };
        PLAYING.store(false, Ordering::Release);
        request = match next {
            Ok(next) => Ok(next),
            Err(RecvTimeoutError::Timeout) => receiver.recv(),
            Err(RecvTimeoutError::Disconnected) => return,
        };
    }
}

fn wave_bytes(pcm: &[f32], duration: Duration, volume: u8) -> Vec<u8> {
    let gain = f32::from(volume) / 100.0;
    const CHANNELS: usize = 2;
    let rate = ringtone_audio::RATE;
    let frames = (pcm.len() / CHANNELS).min(rate * duration.as_millis() as usize / 1000);
    let size = (frames * CHANNELS * size_of::<i16>()) as u32;
    let mut wave = Vec::with_capacity(44 + size as usize);
    wave.extend_from_slice(b"RIFF");
    wave.extend_from_slice(&(36 + size).to_le_bytes());
    wave.extend_from_slice(b"WAVEfmt ");
    wave.extend_from_slice(&16u32.to_le_bytes());
    wave.extend_from_slice(&1u16.to_le_bytes());
    wave.extend_from_slice(&(CHANNELS as u16).to_le_bytes());
    wave.extend_from_slice(&(rate as u32).to_le_bytes());
    wave.extend_from_slice(&(rate as u32 * 4).to_le_bytes());
    wave.extend_from_slice(&4u16.to_le_bytes());
    wave.extend_from_slice(&16u16.to_le_bytes());
    wave.extend_from_slice(b"data");
    wave.extend_from_slice(&size.to_le_bytes());
    for (index, stereo) in pcm.chunks_exact(CHANNELS).take(frames).enumerate() {
        let fade = (frames.saturating_sub(index + 1) as f32 / (rate / 10) as f32).min(1.0);
        for &sample in stereo {
            wave.extend_from_slice(&((sample * fade * gain * 32767.0) as i16).to_le_bytes());
        }
    }
    wave
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_volume_scales_pcm_without_changing_its_length() {
        let pcm = vec![0.5; ringtone_audio::RATE * 2];
        let full = wave_bytes(&pcm, Duration::from_secs(1), 100);
        let reduced = wave_bytes(&pcm, Duration::from_secs(1), 40);
        let muted = wave_bytes(&pcm, Duration::from_secs(1), 0);
        assert_eq!(&full[..44], &muted[..44]);
        assert_eq!(full.len(), reduced.len());
        assert_eq!(i16::from_le_bytes(full[44..46].try_into().unwrap()), 16_383);
        assert_eq!(
            i16::from_le_bytes(reduced[44..46].try_into().unwrap()),
            6_553
        );
        assert!(muted[44..].iter().all(|&byte| byte == 0));
    }
}
