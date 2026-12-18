use super::{observer::log_event, pe_scan::read_memory, ringtone_audio};
use crate::wallpaper::{self, Protagonist};
use opus_pure::{Application, Bandwidth, OpusEncoder, RateControl};
use std::{
    collections::HashMap,
    ffi::c_void,
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
    PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_READWRITE, VirtualProtect, VirtualQuery,
};

const ARCHIVE_LENGTH: u64 = 28_543_454_672;
const NESTED_OFFSET: u64 = 28_184_424_448;
const BANK_OFFSET: u64 = 28_191_236_096;
const BANK_LENGTH: usize = 555_136;
const BANK_SHA: [u8; 32] = [
    0x5f, 0x35, 0x4c, 0xa0, 0x1f, 0x42, 0xf1, 0x36, 0x26, 0xef, 0x3f, 0x05, 0x89, 0xcf, 0x6a, 0x12,
    0xcc, 0x74, 0xd8, 0x1b, 0x13, 0x2d, 0xc5, 0xd0, 0x39, 0xbe, 0x33, 0xa2, 0x49, 0x85, 0x09, 0xe0,
];
const PACKET_SIZE: usize = 320;
const PACKET_COUNT: usize = 984;
const FRAME: usize = 960;

type Packet = [u8; PACKET_SIZE];
type Audio = Arc<[Packet]>;
pub use ringtone_audio::{Clip, MAX_MS, Waveform};
type Clips = HashMap<String, Clip>;
type SelectionResult = Result<Option<Clip>, SelectionError>;
struct Tone {
    name: String,
    audio: Audio,
    clip: Option<Clip>,
}
static STOCK: OnceLock<HashMap<Packet, usize>> = OnceLock::new();
static TONES: Mutex<[Option<Tone>; 2]> = Mutex::new([None, None]);
static CLIPS: std::sync::LazyLock<Mutex<[Clips; 2]>> =
    std::sync::LazyLock::new(|| Mutex::new(std::array::from_fn(|_| HashMap::new())));
static REVISION: AtomicUsize = AtomicUsize::new(0);
static RINGTONE_CHANGES: Mutex<()> = Mutex::new(());
static WORKER: OnceLock<SyncSender<Selection>> = OnceLock::new();
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionError {
    Unavailable,
    InvalidFile,
    SaveFailed,
}
struct Selection {
    person: Protagonist,
    name: Option<String>,
    clip: Option<Clip>,
    reply: mpsc::Sender<SelectionResult>,
}
static ROOT: OnceLock<PathBuf> = OnceLock::new();
static ENQUEUE: AtomicUsize = AtomicUsize::new(0);
static DEQUEUE: AtomicUsize = AtomicUsize::new(0);
static DISCONNECT: AtomicUsize = AtomicUsize::new(0);
static MATCHES: AtomicUsize = AtomicUsize::new(0);
static RESULTS: AtomicUsize = AtomicUsize::new(0);
static PENDING_COUNT: AtomicUsize = AtomicUsize::new(0);
type CommandKey = (usize, u32, u32, u64);
struct PendingPacket {
    original: usize,
    replacement: usize,
    index: usize,
    audio: Audio,
}
static PENDING: std::sync::LazyLock<Mutex<HashMap<CommandKey, PendingPacket>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));
static TIMED_OUT_AUDIO: Mutex<Vec<Audio>> = Mutex::new(Vec::new());

#[link(name = "bcrypt")]
unsafe extern "system" {
    fn BCryptOpenAlgorithmProvider(
        algorithm: *mut *mut c_void,
        id: *const u16,
        provider: *const u16,
        flags: u32,
    ) -> i32;
    fn BCryptHash(
        algorithm: *mut c_void,
        secret: *const u8,
        secret_len: u32,
        input: *const u8,
        input_len: u32,
        output: *mut u8,
        output_len: u32,
    ) -> i32;
    fn BCryptCloseAlgorithmProvider(algorithm: *mut c_void, flags: u32) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> usize;
    fn GetProcAddress(module: usize, name: *const u8) -> usize;
}

pub fn set_directory(dll: &Path) {
    if let Some(mods) = dll.parent() {
        let _ = ROOT.set(mods.to_owned());
        if let Err(error) = fs::create_dir_all(mods.join("BSVI").join("Ringtones")) {
            log_event(&format!("BSVI: ringtone folder unavailable ({error})"));
        }
    }
}

fn sha256(bytes: &[u8]) -> Option<[u8; 32]> {
    let mut algorithm = std::ptr::null_mut();
    let name = [83, 72, 65, 50, 53, 54, 0]; // SHA256
    let mut hash = [0; 32];
    unsafe {
        if BCryptOpenAlgorithmProvider(&mut algorithm, name.as_ptr(), std::ptr::null(), 0) < 0 {
            return None;
        }
        let result = BCryptHash(
            algorithm,
            std::ptr::null(),
            0,
            bytes.as_ptr(),
            bytes.len() as u32,
            hash.as_mut_ptr(),
            32,
        );
        BCryptCloseAlgorithmProvider(algorithm, 0);
        (result >= 0).then_some(hash)
    }
}

fn game_folder(root: &Path) -> Option<PathBuf> {
    if let Some(value) = std::env::var_os("BSVI_GAME_DIR") {
        return Some(PathBuf::from(value));
    }
    let runner = root.parent()?;
    // LARP-based runners pass the guest executable to their run command.
    for arg in std::env::args_os().skip(1) {
        let path = Path::new(&arg);
        let folder = if path.is_file()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            path.parent()
        } else if path.is_dir() {
            Some(path)
        } else {
            None
        };
        if let Some(folder) = folder.filter(|folder| folder.join("audio.rpf").is_file()) {
            return Some(folder.to_path_buf());
        }
    }
    let local_game = fs::read_to_string(runner.join("game-dir.txt"))
        .ok()
        .map(|value| runner.join(value.trim().trim_matches('"')))
        .filter(|folder| folder.join("audio.rpf").is_file());
    let launcher_game = fs::read_to_string(runner.join("launcher.ini"))
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                let (key, value) = line.split_once('=')?;
                if key.trim() != "game_dir" {
                    return None;
                }
                let value = value.trim().trim_matches('"');
                (!value.is_empty()).then(|| runner.join(value))
            })
        })
        .filter(|folder| folder.join("audio.rpf").is_file());
    local_game.or(launcher_game).or_else(|| {
        std::env::current_dir()
            .ok()
            .filter(|folder| folder.join("audio.rpf").is_file())
    })
}

pub fn catalog() -> std::io::Result<Vec<String>> {
    let root = ROOT
        .get()
        .ok_or_else(|| std::io::Error::other("mod folder unavailable"))?;
    let mut files: Vec<_> = fs::read_dir(root.join("BSVI").join("Ringtones"))?
        .filter_map(std::io::Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|ty| ty.is_file()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| is_custom_ringtone(name))
        .collect();
    files.sort_by_cached_key(|name| (name.to_lowercase(), name.clone()));
    Ok(files)
}

fn is_custom_ringtone(name: &str) -> bool {
    !name.eq_ignore_ascii_case("test.wav")
        && Path::new(name)
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                extension.eq_ignore_ascii_case("wav") || extension.eq_ignore_ascii_case("mp3")
            })
}

fn audio_path(name: &str) -> Result<PathBuf, String> {
    if !matches!(
        Path::new(name).components().collect::<Vec<_>>().as_slice(),
        [std::path::Component::Normal(_)]
    ) {
        return Err("invalid ringtone name".into());
    }
    let root = ROOT.get().ok_or("mod folder unavailable")?;
    let path = root.join("BSVI").join("Ringtones").join(name);
    if !fs::symlink_metadata(&path).is_ok_and(|info| info.is_file()) {
        return Err("ringtone file unavailable".into());
    }
    Ok(path)
}

pub(super) fn preview_audio(name: &str, clip: Option<Clip>) -> Result<Vec<f32>, String> {
    ringtone_audio::read_audio(&audio_path(name)?, clip)
}

pub fn waveform(name: &str, cancel: &std::sync::atomic::AtomicBool) -> Result<Waveform, String> {
    ringtone_audio::waveform(&audio_path(name)?, cancel)
}

pub fn saved_clip(person: Protagonist, name: &str) -> Option<Clip> {
    CLIPS.lock().unwrap_or_else(|error| error.into_inner())[person.index()]
        .get(name)
        .copied()
}

fn stock_packets(path: &Path) -> Result<HashMap<Packet, usize>, String> {
    let mut archive = File::open(path).map_err(|error| error.to_string())?;
    let invalid = || String::from("unsupported original ringtone bank");
    if archive.metadata().map_err(|error| error.to_string())?.len() != ARCHIVE_LENGTH {
        return Err(invalid());
    }
    let mut magic = [0; 4];
    archive
        .seek(SeekFrom::Start(NESTED_OFFSET))
        .and_then(|_| archive.read_exact(&mut magic))
        .map_err(|error| error.to_string())?;
    if &magic != b"9FPR" {
        return Err(invalid());
    }
    let mut bank = vec![0; BANK_LENGTH];
    archive
        .seek(SeekFrom::Start(BANK_OFFSET))
        .and_then(|_| archive.read_exact(&mut bank))
        .map_err(|error| error.to_string())?;
    if sha256(&bank) != Some(BANK_SHA) {
        return Err(invalid());
    }

    let mut packets = HashMap::with_capacity(PACKET_COUNT);
    for (base, end, expected) in [(128, 524_416, 155), (524_416, BANK_LENGTH, 9)] {
        let pages =
            |offset| u32::from_le_bytes(bank[offset..offset + 4].try_into().unwrap()) as usize;
        let sibling = pages(base + 4);
        let count = pages(base + 28);
        if count != expected {
            return Err(invalid());
        }
        let first = base + (48 + (sibling + count) * 4).div_ceil(2048) * 2048 + sibling * 2048;
        if first + count * 2048 > end {
            return Err(invalid());
        }
        for page in 0..count {
            for packet in 0..6 {
                let offset = first + page * 2048 + packet * (PACKET_SIZE + 2);
                if bank[offset..offset + 2] != [0x40, 1] {
                    return Err(invalid());
                }
                let data: Packet = bank[offset + 2..offset + 2 + PACKET_SIZE]
                    .try_into()
                    .unwrap();
                let index = packets.len();
                if packets.insert(data, index).is_some() {
                    return Err(invalid());
                }
            }
        }
    }
    if packets.len() != PACKET_COUNT {
        return Err(invalid());
    }
    Ok(packets)
}

fn encode(pcm: &[f32]) -> Result<Vec<Packet>, String> {
    let mut opus = OpusEncoder::new(48_000, 2, Application::RestrictedLowDelay)
        .map_err(|error| format!("{error:?}"))?;
    opus.bitrate_bps = 128_000;
    opus.rate_control = RateControl::Cbr;
    opus.force_bandwidth = Some(Bandwidth::Fullband);
    let mut packets = Vec::with_capacity(PACKET_COUNT);
    for block in pcm.chunks_exact(FRAME * 2) {
        let mut packet = [0u8; PACKET_SIZE];
        let length = opus
            .encode(block, FRAME, &mut packet)
            .map_err(|error| format!("{error:?}"))?;
        if length != PACKET_SIZE || packet[0] != 0xfc {
            return Err(format!(
                "unexpected Opus format: {length} bytes, TOC 0x{:02x}",
                packet[0]
            ));
        }
        packets.push(packet);
    }
    if packets.len() != PACKET_COUNT {
        return Err("incorrect encoded duration".into());
    }
    Ok(packets)
}

pub fn prepare(image: usize) {
    let Some(root) = ROOT.get() else {
        return;
    };
    let (sender, receiver) = mpsc::sync_channel::<Selection>(1);
    let started = std::thread::Builder::new()
        .name("BSVI native ringtone".into())
        .spawn(move || {
            let result = game_folder(root)
                .ok_or_else(|| "game folder with audio.rpf not found".to_owned())
                .and_then(|game| stock_packets(&game.join("audio.rpf")))
                .and_then(|stock| {
                    STOCK
                        .set(stock)
                        .map_err(|_| "ringtone already initialized".to_owned())
                });
            if let Err(error) = result {
                log_event(&format!(
                    "BSVI native ringtone: stock audio retained ({error})"
                ));
                return;
            }
            let mut armed = arm_audio(image, Duration::from_secs(3));
            for selection in receiver {
                if !armed {
                    armed = arm_audio(image, Duration::from_millis(750));
                }
                let result = if armed {
                    save_selection(selection.person, selection.name.as_deref(), selection.clip)
                } else {
                    Err(SelectionError::Unavailable)
                };
                let _ = selection.reply.send(result);
            }
        });
    if started.is_ok() {
        let _ = WORKER.set(sender);
    }
}

pub fn active_name(person: Protagonist) -> Option<String> {
    TONES.lock().unwrap_or_else(|error| error.into_inner())[person.index()]
        .as_ref()
        .map(|tone| tone.name.clone())
}

pub fn revision() -> usize {
    REVISION.load(Ordering::Acquire)
}

pub fn select(
    person: Protagonist,
    name: Option<String>,
    clip: Option<Clip>,
) -> Result<Receiver<SelectionResult>, SelectionError> {
    let (reply, receiver) = mpsc::channel();
    WORKER
        .get()
        .ok_or(SelectionError::Unavailable)?
        .try_send(Selection {
            person,
            name,
            clip,
            reply,
        })
        .map_err(|_| SelectionError::Unavailable)?;
    Ok(receiver)
}

fn preference(person: Protagonist) -> Option<PathBuf> {
    wallpaper::preference_path(match person {
        Protagonist::Jason => "ringtone-jason.txt",
        Protagonist::Lucia => "ringtone-lucia.txt",
    })
}

fn load_tone(name: &str, clip: Option<Clip>) -> Result<Tone, String> {
    let audio = preview_audio(name, clip)?;
    Ok(Tone {
        name: name.to_owned(),
        audio: encode(&audio)?.into(),
        clip,
    })
}

fn restore_choices() {
    let files = catalog().unwrap_or_default();
    let legacy = ["ringtone.mp3", "ringtone.wav"]
        .into_iter()
        .find_map(|name| files.iter().find(|file| file.eq_ignore_ascii_case(name)))
        .or_else(|| files.first());
    let mut restored: [Option<Tone>; 2] = [None, None];
    let mut restored_clips: [Clips; 2] = std::array::from_fn(|_| Clips::new());
    for person in [Protagonist::Jason, Protagonist::Lucia] {
        let data = preference(person).map(|path| fs::read_to_string(path));
        let mut clips = Clips::new();
        let name = match data {
            Some(Ok(ref data)) => {
                for line in data.lines().skip(1) {
                    let Some(record) = line.strip_prefix("clip=") else {
                        continue;
                    };
                    let mut fields = record.splitn(3, ',');
                    let (Some(start), Some(end), Some(name)) =
                        (fields.next(), fields.next(), fields.next())
                    else {
                        continue;
                    };
                    if let (Ok(start_ms), Ok(end_ms)) = (start.parse(), end.parse()) {
                        let clip = Clip { start_ms, end_ms };
                        if clip.valid() && files.iter().any(|file| file == name) {
                            clips.insert(name.to_owned(), clip);
                        }
                    }
                }
                data.lines()
                    .next()
                    .and_then(|line| line.strip_prefix("file="))
                    .and_then(|name| files.iter().find(|file| file.as_str() == name))
            }
            Some(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => legacy,
            _ => None,
        };
        let clip = name.and_then(|name| clips.get(name).copied());
        restored_clips[person.index()] = clips;
        if let Some(name) = name {
            let result = restored
                .iter()
                .flatten()
                .find(|tone| &tone.name == name && tone.clip == clip)
                .map_or_else(
                    || load_tone(name, clip),
                    |tone| {
                        Ok(Tone {
                            name: name.clone(),
                            audio: tone.audio.clone(),
                            clip,
                        })
                    },
                );
            match result {
                Ok(tone) => restored[person.index()] = Some(tone),
                Err(error) => log_event(&format!(
                    "BSVI ringtone: could not restore {} ({error})",
                    person.name()
                )),
            }
        }
    }
    let _change = RINGTONE_CHANGES
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    for tone in &mut restored {
        if tone
            .as_ref()
            .is_some_and(|tone| audio_path(&tone.name).is_err())
        {
            *tone = None;
        }
    }
    for clips in &mut restored_clips {
        clips.retain(|name, _| audio_path(name).is_ok());
    }
    *CLIPS.lock().unwrap_or_else(|error| error.into_inner()) = restored_clips;
    *TONES.lock().unwrap_or_else(|error| error.into_inner()) = restored;
    REVISION.fetch_add(1, Ordering::Release);
}

fn save_selection(
    person: Protagonist,
    name: Option<&str>,
    requested: Option<Clip>,
) -> SelectionResult {
    let clip = requested.or_else(|| name.and_then(|name| saved_clip(person, name)));
    let tone = if let Some(name) = name {
        if !catalog().is_ok_and(|files| files.iter().any(|file| file == name)) {
            return Err(SelectionError::InvalidFile);
        }
        Some(load_tone(name, clip).map_err(|error| {
            log_event(&format!("BSVI ringtone: could not load {name:?} ({error})"));
            SelectionError::InvalidFile
        })?)
    } else {
        None
    };
    let _change = RINGTONE_CHANGES
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if name.is_some_and(|name| audio_path(name).is_err()) {
        return Err(SelectionError::InvalidFile);
    }
    let mut all = CLIPS.lock().unwrap_or_else(|error| error.into_inner());
    let mut clips = all[person.index()].clone();
    if let (Some(name), Some(clip)) = (name, requested) {
        clips.insert(name.to_owned(), clip);
    }
    write_selection(person, name, &clips).map_err(|error| {
        log_event(&format!(
            "BSVI ringtone: could not save selection ({error})"
        ));
        SelectionError::SaveFailed
    })?;
    all[person.index()] = clips;
    TONES.lock().unwrap_or_else(|error| error.into_inner())[person.index()] = tone;
    REVISION.fetch_add(1, Ordering::Release);
    log_event(&format!(
        "BSVI ringtone: {} selected {name:?}",
        person.name()
    ));
    Ok(clip)
}

pub fn delete(name: &str) -> Result<(), String> {
    if !is_custom_ringtone(name) {
        return Err("invalid ringtone file".into());
    }
    let _change = RINGTONE_CHANGES
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    fs::remove_file(audio_path(name)?).map_err(|error| error.to_string())?;

    for person in [Protagonist::Jason, Protagonist::Lucia] {
        let index = person.index();
        let mut all = CLIPS.lock().unwrap_or_else(|error| error.into_inner());
        let mut tones = TONES.lock().unwrap_or_else(|error| error.into_inner());
        let active = tones[index]
            .as_ref()
            .is_some_and(|tone| tone.name.eq_ignore_ascii_case(name));
        if active {
            tones[index] = None;
        }
        let clips = &mut all[index];
        let count = clips.len();
        clips.retain(|file, _| !file.eq_ignore_ascii_case(name));
        if !active && clips.len() == count {
            continue;
        }
        let current = tones[index].as_ref().map(|tone| tone.name.clone());
        let clips = clips.clone();
        drop(tones);
        drop(all);
        if let Err(error) = write_selection(person, current.as_deref(), &clips) {
            log_event(&format!(
                "BSVI ringtone: could not update {} after deletion ({error})",
                person.name()
            ));
        }
    }
    REVISION.fetch_add(1, Ordering::Release);
    Ok(())
}

fn write_selection(person: Protagonist, name: Option<&str>, clips: &Clips) -> std::io::Result<()> {
    let path = preference(person)
        .ok_or_else(|| std::io::Error::other("ringtone preferences unavailable"))?;
    let mut value = name.map_or_else(|| "original".to_owned(), |name| format!("file={name}"));
    let mut ordered: Vec<_> = clips.iter().collect();
    ordered.sort_unstable_by_key(|(name, _)| *name);
    for (name, clip) in ordered {
        use std::fmt::Write;
        let _ = write!(value, "\nclip={},{},{}", clip.start_ms, clip.end_ms, name);
    }
    wallpaper::write_preference(&path, &value)
}

fn slot_has_import(image: usize, lookup: usize, expected: &[u8]) -> bool {
    let mut raw = [0; 8];
    if !read_memory(image + lookup, &mut raw) {
        return false;
    }
    let rva = u64::from_le_bytes(raw) as usize;
    if !(1..185_000_000).contains(&rva) {
        return false;
    }
    let mut name = vec![0; expected.len()];
    read_memory(image + rva + 2, &mut name) && name == expected
}

// The checked Xbox import layout is independent of where a loader binds its functions.
const IMPORTS: [(usize, usize, &[u8]); 3] = [
    (0x679_4148, 0x679_2CD0, b"XApuDequeueResult\0"),
    (0x679_4150, 0x679_2CD8, b"XApuDisconnect\0"),
    (0x679_4158, 0x679_2CE0, b"XApuEnqueueCommand\0"),
];

fn arm_audio(image: usize, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let imports = loop {
        match audio_imports(image) {
            Ok(imports) => break imports,
            Err(error) if Instant::now() >= deadline => {
                log_event(&format!(
                    "BSVI native ringtone: stock audio retained ({error})"
                ));
                return false;
            }
            Err(_) => std::thread::sleep(Duration::from_millis(125)),
        }
    };
    if let Err(error) = install(image, imports) {
        log_event(&format!(
            "BSVI native ringtone: stock audio retained ({error})"
        ));
        return false;
    }
    restore_choices();
    log_event("BSVI native ringtone: armed (the Dreamy ringtone slot)");
    true
}

fn executable(address: usize) -> bool {
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    (unsafe {
        VirtualQuery(
            address as *const _,
            &mut info,
            size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    }) != 0
        && info.State == MEM_COMMIT
        && info.Protect & PAGE_GUARD == 0
        && matches!(
            info.Protect & 0xff,
            PAGE_EXECUTE | PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY
        )
}

fn branch_target(address: usize, bytes: &[u8; 16]) -> Option<usize> {
    let (address, bytes) = if bytes.starts_with(&[0xf3, 0x0f, 0x1e, 0xfa]) {
        (address.checked_add(4)?, &bytes[4..])
    } else {
        (address, bytes.as_slice())
    };
    match bytes {
        [0xe9, relative @ ..] => address
            .checked_add(5)?
            .checked_add_signed(i32::from_le_bytes(relative[..4].try_into().ok()?) as isize),
        [0xff, 0x25, relative @ ..] => {
            let indirect = address
                .checked_add(6)?
                .checked_add_signed(i32::from_le_bytes(relative[..4].try_into().ok()?) as isize)?;
            let mut pointer = [0; 8];
            read_memory(indirect, &mut pointer).then(|| usize::from_le_bytes(pointer))
        }
        [0x48, 0xb8, address @ .., 0xff, 0xe0, _, _, _, _]
        | [0x48, 0xb8, address @ .., 0xff, 0xe0] => {
            Some(usize::from_le_bytes(address.try_into().ok()?))
        }
        [0x49, 0xbb, address @ .., 0x41, 0xff, 0xe3, _, _, _] => {
            Some(usize::from_le_bytes(address.try_into().ok()?))
        }
        _ => None,
    }
}

fn audio_target(mut address: usize, host: usize, size: usize, export: usize) -> Option<usize> {
    for _ in 0..4 {
        if !executable(address) {
            return None;
        }
        if address == export || matches!(address.checked_sub(host), Some(rva) if rva < size) {
            return Some(address);
        }
        let mut bytes = [0; 16];
        if !read_memory(address, &mut bytes) {
            return None;
        }
        address = branch_target(address, &bytes)?;
    }
    None
}

fn module_name(address: usize) -> String {
    let mut module = std::ptr::null_mut();
    const FROM_ADDRESS_UNCHANGED: u32 = 4 | 2;
    if unsafe {
        crate::GetModuleHandleExW(FROM_ADDRESS_UNCHANGED, address as *const u16, &mut module)
    } == 0
    {
        return if executable(address) {
            "executable memory outside a loaded module"
        } else {
            "not executable"
        }
        .to_owned();
    }
    let mut buffer = [0u16; 1024];
    let length =
        unsafe { crate::GetModuleFileNameW(module, buffer.as_mut_ptr(), buffer.len() as u32) }
            as usize;
    let path = String::from_utf16_lossy(&buffer[..length.min(buffer.len())]);
    Path::new(&path).file_name().map_or_else(
        || "unknown module".into(),
        |name| name.to_string_lossy().into_owned(),
    )
}

struct AudioImports {
    slots: [usize; 3],
    targets: [usize; 3],
}

fn audio_imports(image: usize) -> Result<AudioImports, String> {
    let host = unsafe { GetModuleHandleW(std::ptr::null()) };
    if host == 0 {
        return Err("host module unavailable".into());
    }
    let mut offset = [0; 4];
    if !read_memory(host + 0x3c, &mut offset) {
        return Err("host PE unavailable".into());
    }
    let header = u32::from_le_bytes(offset) as usize;
    if header > 0x10000 || !read_memory(host + header + 24 + 56, &mut offset) {
        return Err("host PE size unavailable".into());
    }
    let size = u32::from_le_bytes(offset) as usize;
    let library = unsafe { GetModuleHandleW(windows::core::w!("xapu.dll").as_ptr()) };
    let mut imports = AudioImports {
        slots: [0; 3],
        targets: [0; 3],
    };
    for (index, &(slot, lookup, name)) in IMPORTS.iter().enumerate() {
        if !slot_has_import(image, lookup, name) {
            return Err("unrecognized console audio imports".into());
        }
        let mut pointer = [0; 8];
        if !read_memory(image + slot, &mut pointer) {
            return Err("audio import slot unavailable".into());
        }
        let address = usize::from_le_bytes(pointer);
        let export = if library == 0 {
            0
        } else {
            unsafe { GetProcAddress(library, name.as_ptr()) }
        };
        let Some(target) = audio_target(address, host, size, export) else {
            return Err(format!(
                "{} points to {}",
                String::from_utf8_lossy(&name[..name.len() - 1]),
                module_name(address)
            ));
        };
        imports.slots[index] = address;
        imports.targets[index] = target;
    }
    Ok(imports)
}

fn replace_audio_slot(address: usize, expected: usize, replacement: usize) -> bool {
    let mut protection = 0;
    unsafe {
        if VirtualProtect(
            address as *const _,
            size_of::<usize>(),
            PAGE_READWRITE,
            &mut protection,
        ) == 0
        {
            return false;
        }
        let changed = AtomicUsize::from_ptr(address as *mut usize)
            .compare_exchange(expected, replacement, Ordering::AcqRel, Ordering::Acquire)
            .is_ok();
        VirtualProtect(
            address as *const _,
            size_of::<usize>(),
            protection,
            &mut protection,
        );
        changed
    }
}

fn install(image: usize, imports: AudioImports) -> Result<(), String> {
    DEQUEUE.store(imports.targets[0], Ordering::Release);
    DISCONNECT.store(imports.targets[1], Ordering::Release);
    ENQUEUE.store(imports.targets[2], Ordering::Release);
    let replacements = [
        dequeue as *const () as usize,
        disconnect as *const () as usize,
        enqueue as *const () as usize,
    ];
    for (index, &replacement) in replacements.iter().enumerate() {
        let address = image + IMPORTS[index].0;
        if !replace_audio_slot(address, imports.slots[index], replacement) {
            for prior in (0..index).rev() {
                replace_audio_slot(
                    image + IMPORTS[prior].0,
                    replacements[prior],
                    imports.slots[prior],
                );
            }
            return Err("audio imports changed before the hooks could be installed".into());
        }
    }
    Ok(())
}

fn key(connection: usize, data: &[u8]) -> CommandKey {
    (
        connection,
        u32::from_le_bytes(data[4..8].try_into().unwrap()),
        u32::from_le_bytes(data[8..12].try_into().unwrap()),
        u64::from_le_bytes(data[16..24].try_into().unwrap()),
    )
}

unsafe extern "system" fn enqueue(connection: usize, command: *const u8, total: *mut u32) -> i32 {
    let forward: unsafe extern "system" fn(usize, *const u8, *mut u32) -> i32 =
        unsafe { std::mem::transmute(ENQUEUE.load(Ordering::Acquire)) };
    let Some(stock) = STOCK.get() else {
        return unsafe { forward(connection, command, total) };
    };
    if command.is_null() || connection == 0 {
        return unsafe { forward(connection, command, total) };
    }
    // This is the same packed command whose header the original HLE
    // entry point immediately reads. Filter common commands before copying.
    let kind = unsafe { command.cast::<u32>().read_unaligned() };
    if kind != 3 || unsafe { command.add(40).cast::<u32>().read_unaligned() } != 320 {
        return unsafe { forward(connection, command, total) };
    }
    let mut request = [0u8; 64];
    if !read_memory(command as usize, &mut request) {
        return unsafe { forward(connection, command, total) };
    }
    let input = usize::from_le_bytes(request[44..52].try_into().unwrap());
    let mut packet = [0; 320];
    if !read_memory(input, &mut packet) {
        return unsafe { forward(connection, command, total) };
    }
    let Some(&index) = stock.get(&packet) else {
        return unsafe { forward(connection, command, total) };
    };
    let audio = wallpaper::protagonist().and_then(|person| {
        TONES.lock().unwrap_or_else(|error| error.into_inner())[person.index()]
            .as_ref()
            .map(|tone| tone.audio.clone())
    });
    let Some(audio) = audio else {
        return unsafe { forward(connection, command, total) };
    };
    let replacement = audio[index].as_ptr() as usize;
    let command_key = key(connection, &request);
    let recorded = {
        let mut pending = PENDING.lock().unwrap_or_else(|error| error.into_inner());
        if pending.len() >= 512 || pending.contains_key(&command_key) {
            false
        } else {
            pending.insert(
                command_key,
                PendingPacket {
                    original: input,
                    replacement,
                    index,
                    audio: audio.clone(),
                },
            );
            PENDING_COUNT.store(pending.len(), Ordering::Release);
            true
        }
    };
    if !recorded {
        return unsafe { forward(connection, command, total) };
    }
    request[44..52].copy_from_slice(&replacement.to_le_bytes());
    // The pending result retains its audio even if the player changes selection.
    let result = unsafe { forward(connection, request.as_ptr(), total) };
    if result < 0 {
        let mut pending = PENDING.lock().unwrap_or_else(|error| error.into_inner());
        pending.remove(&command_key);
        PENDING_COUNT.store(pending.len(), Ordering::Release);
    } else if MATCHES.fetch_add(1, Ordering::Relaxed) == 0 {
        log_event("BSVI native ringtone: first stock packet replaced");
    }
    result
}

unsafe extern "system" fn dequeue(connection: usize, result: *mut u8) -> i32 {
    let forward: unsafe extern "system" fn(usize, *mut u8) -> i32 =
        unsafe { std::mem::transmute(DEQUEUE.load(Ordering::Acquire)) };
    let status = unsafe { forward(connection, result) };
    if status != 0 || result.is_null() || PENDING_COUNT.load(Ordering::Acquire) == 0 {
        return status;
    }
    let mut prefix = [0u8; 24];
    if !read_memory(result as usize, &mut prefix) {
        return status;
    }
    let addresses = {
        let mut pending = PENDING.lock().unwrap_or_else(|error| error.into_inner());
        let addresses = pending.remove(&key(connection, &prefix));
        PENDING_COUNT.store(pending.len(), Ordering::Release);
        addresses
    };
    if let Some(packet) = addresses {
        // The game still owns the original request buffer. Never return a
        // pointer into the mod's packet table to the game's resource manager.
        let input = unsafe { result.add(72).cast::<usize>() };
        let restored = unsafe { input.read_unaligned() } == packet.replacement;
        if restored {
            unsafe { input.write_unaligned(packet.original) };
        }
        let number = RESULTS.fetch_add(1, Ordering::Relaxed) + 1;
        if matches!(number, 1 | 10 | 50 | 100) {
            // This buffer now holds a complete ApuResult written by Clancy.
            let error = unsafe { result.add(44).cast::<u32>().read_unaligned() };
            let frames = unsafe { result.add(48).cast::<u32>().read_unaligned() };
            let bytes = unsafe { result.add(52).cast::<u32>().read_unaligned() };
            let output = unsafe { result.add(56).cast::<usize>().read_unaligned() };
            let mut pcm = [0; 8192];
            let samples = &mut pcm[..(bytes as usize).min(8192)];
            let peak = if bytes > 0 && read_memory(output, samples) {
                samples
                    .chunks_exact(4)
                    .map(|sample| f32::from_le_bytes(sample.try_into().unwrap()).abs())
                    .fold(0.0, f32::max)
            } else {
                0.0
            };
            log_event(&format!(
                "BSVI native ringtone: result #{number} packet={} error=0x{error:08X} frames={frames} bytes={bytes} pcm_peak={peak:.4} input_restored={restored}",
                packet.index
            ));
        }
    }
    status
}

unsafe extern "system" fn disconnect(connection: usize) -> i32 {
    let forward: unsafe extern "system" fn(usize) -> i32 =
        unsafe { std::mem::transmute(DISCONNECT.load(Ordering::Acquire)) };
    let start = std::time::Instant::now();
    let status = unsafe { forward(connection) };
    let mut pending = PENDING.lock().unwrap_or_else(|error| error.into_inner());
    if start.elapsed() >= std::time::Duration::from_secs(5) {
        // Clancy can return from a timed-out disconnect with workers still alive.
        let mut retained = TIMED_OUT_AUDIO
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        for (key, packet) in pending.iter() {
            if key.0 == connection
                && !retained
                    .iter()
                    .any(|audio| Arc::ptr_eq(audio, &packet.audio))
            {
                retained.push(packet.audio.clone());
            }
        }
    }
    pending.retain(|key, _| key.0 != connection);
    PENDING_COUNT.store(pending.len(), Ordering::Release);
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_only_recognized_audio_jump_stubs() {
        let mut code = [0x90; 16];
        code[..5].copy_from_slice(&[0xe9, 0xfb, 0, 0, 0]);
        assert_eq!(branch_target(0x1000, &code), Some(0x1100));
        code[..9].copy_from_slice(&[0xf3, 0x0f, 0x1e, 0xfa, 0xe9, 0xf7, 0, 0, 0]);
        assert_eq!(branch_target(0x1000, &code), Some(0x1100));
        code[..2].copy_from_slice(&[0x48, 0xb8]);
        code[2..10].copy_from_slice(&0x12345usize.to_le_bytes());
        code[10..12].copy_from_slice(&[0xff, 0xe0]);
        assert_eq!(branch_target(0x1000, &code), Some(0x12345));
        code[11] = 0xd0;
        assert_eq!(branch_target(0x1000, &code), None);
        assert_eq!(audio_target(0, 0, 1000, 0), None);
    }
}
