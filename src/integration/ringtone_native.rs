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
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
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
type FramedPacket = [u8; PACKET_SIZE + 2];
type Audio = Arc<[Packet]>;
type FramedAudio = Arc<[FramedPacket]>;
pub use ringtone_audio::{Clip, MAX_MS, Waveform};
type Clips = HashMap<String, Clip>;
type SelectionResult = Result<Option<Clip>, SelectionError>;
struct Tone {
    name: String,
    audio: Audio,
    framed: FramedAudio,
    clip: Option<Clip>,
}
struct StockBank {
    packets: HashMap<Packet, usize>,
    // 16,384-bit (2 KB) L1-hot prefix filter over the first 8 bytes of each stock packet.
    prefix_filter: [u64; 256],
}

impl StockBank {
    fn new(packets: HashMap<Packet, usize>) -> Self {
        let mut prefix_filter = [0u64; 256];
        for packet in packets.keys() {
            let first8 = u64::from_le_bytes(packet[0..8].try_into().unwrap());
            let (word, mask) = Self::prefix_slot(first8);
            prefix_filter[word] |= mask;
        }
        Self {
            packets,
            prefix_filter,
        }
    }

    #[inline(always)]
    fn prefix_slot(first8: u64) -> (usize, u64) {
        let h = (first8.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 50) as usize;
        (h >> 6, 1u64 << (h & 63))
    }

    #[inline(always)]
    fn may_contain(&self, first8: u64) -> bool {
        let (word, mask) = Self::prefix_slot(first8);
        (self.prefix_filter[word] & mask) != 0
    }
}

static STOCK: OnceLock<StockBank> = OnceLock::new();
static TONES: Mutex<[Option<Tone>; 2]> = Mutex::new([None, None]);
static HAS_ACTIVE_TONE: AtomicBool = AtomicBool::new(false);
static CLIPS: std::sync::LazyLock<Mutex<[Clips; 2]>> =
    std::sync::LazyLock::new(|| Mutex::new(std::array::from_fn(|_| HashMap::new())));
static REVISION: AtomicUsize = AtomicUsize::new(0);
static RINGTONE_CHANGES: Mutex<()> = Mutex::new(());
static WORKER: OnceLock<SyncSender<WorkerCommand>> = OnceLock::new();
static GAME_IMAGE: AtomicUsize = AtomicUsize::new(0);
static SERVICE_STATE: AtomicU8 = AtomicU8::new(0); // 0=init, 1=armed, 2=missing_game_dir, 3=hook_unavailable, 4=invalid_chosen_dir
static STATUS_REVISION: AtomicUsize = AtomicUsize::new(0);
static PICKER_OPEN: AtomicBool = AtomicBool::new(false);
static RESOLVED_GAME_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceStatus {
    Initializing,
    Picking,
    Armed(Option<String>),
    MissingGameFolder,
    InvalidFolder,
    HookUnavailable,
}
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
enum WorkerCommand {
    Select(Selection),
    ConfigureGameDir(PathBuf),
}
static ROOT: OnceLock<PathBuf> = OnceLock::new();
static ENQUEUE: AtomicUsize = AtomicUsize::new(0);
static DEQUEUE: AtomicUsize = AtomicUsize::new(0);
static DISCONNECT: AtomicUsize = AtomicUsize::new(0);
static MATCHES: AtomicUsize = AtomicUsize::new(0);
static RESULTS: AtomicUsize = AtomicUsize::new(0);
static PENDING_COUNT: AtomicUsize = AtomicUsize::new(0);
static LOGGED_FIRST_ENQUEUE: AtomicBool = AtomicBool::new(false);
static LOGGED_FIRST_SUSPECT: AtomicBool = AtomicBool::new(false);
static LOGGED_NO_TONE: AtomicBool = AtomicBool::new(false);
const RAGE_OPUS_ENQUEUE_RVA: usize = 0x4F20_AD0;
static SUSPECT_OPUS_ENQUEUE: AtomicUsize = AtomicUsize::new(0);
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
static RETAINED_FRAMED: Mutex<Vec<FramedAudio>> = Mutex::new(Vec::new());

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
    fn GetCurrentProcess() -> *mut c_void;
    fn FlushInstructionCache(process: *mut c_void, base: *const c_void, size: usize) -> i32;
}

pub fn set_directory(plugin: &Path) {
    if let Some(plugin_dir) = plugin.parent() {
        let _ = ROOT.set(plugin_dir.to_owned());
        let ringtones = plugin_dir.join("BSVI").join("Ringtones");
        if let Err(error) = fs::create_dir_all(&ringtones) {
            log_event(&format!("BSVI: ringtone folder unavailable ({error})"));
            return;
        }
        // Migrate ringtones from legacy standalone mods/BSVI/Ringtones when moving to VISE plugins/.
        for ancestor in plugin_dir.ancestors().skip(1).take(2) {
            let legacy = ancestor.join("mods").join("BSVI").join("Ringtones");
            if legacy != ringtones && legacy.is_dir() {
                if let Ok(entries) = fs::read_dir(&legacy) {
                    for entry in entries.filter_map(Result::ok) {
                        if !entry.file_type().is_ok_and(|ty| ty.is_file()) {
                            continue;
                        }
                        let name = entry.file_name();
                        if name.to_str().is_some_and(is_custom_ringtone) {
                            let dest = ringtones.join(&name);
                            if !dest.exists() {
                                let _ = fs::copy(entry.path(), dest);
                            }
                        }
                    }
                }
                break;
            }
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

fn probe_game_dir(candidate: &Path) -> Option<PathBuf> {
    if candidate.as_os_str().is_empty() {
        return None;
    }
    let base = if candidate.is_file() {
        candidate.parent()?
    } else {
        candidate
    };
    for sub in [
        base.to_path_buf(),
        base.join("game"),
        base.join("GTA6"),
        base.join("content"),
    ] {
        if sub.join("audio.rpf").is_file() {
            return Some(sub);
        }
    }
    if let Some(parent) = base.parent() {
        if parent.join("audio.rpf").is_file() {
            return Some(parent.to_path_buf());
        }
    }
    None
}

fn read_game_dir_txt(path: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(path).ok()?;
    let line = text
        .lines()
        .map(|l| l.trim_start_matches('\u{FEFF}').trim().trim_matches('"'))
        .find(|l| !l.is_empty())?;
    let p = PathBuf::from(line);
    if p.is_absolute() {
        Some(p)
    } else {
        path.parent().map(|dir| dir.join(p))
    }
}

fn read_ini_game_dir(path: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(path).ok()?;
    let value = text.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        if !key.trim().eq_ignore_ascii_case("game_dir") {
            return None;
        }
        let value = value.trim().trim_matches('"');
        (!value.is_empty()).then_some(value)
    })?;
    let p = PathBuf::from(value);
    if p.is_absolute() {
        Some(p)
    } else {
        path.parent().map(|dir| dir.join(p))
    }
}

fn read_json_game_dir(path: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(path).ok()?;
    for key in ["\"game_dir\"", "\"gameDir\"", "\"gamePath\"", "\"game_path\"", "\"gtaPath\""] {
        let Some(pos) = text.find(key) else {
            continue;
        };
        let rest = &text[pos + key.len()..];
        let Some(colon) = rest.find(':') else {
            continue;
        };
        let after_colon = rest[colon + 1..].trim_start();
        let Some(after_quote) = after_colon.strip_prefix('"') else {
            continue;
        };
        let mut raw = String::new();
        let mut chars = after_quote.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                if let Some(escaped) = chars.next() {
                    raw.push(escaped);
                }
            } else if ch == '"' {
                break;
            } else {
                raw.push(ch);
            }
        }
        if !raw.is_empty() {
            if let Some(found) = probe_game_dir(Path::new(&raw)) {
                return Some(found);
            }
        }
    }
    None
}

fn game_folder(root: &Path) -> Option<PathBuf> {
    // 1. User-configured game folder saved by BetterSettings (%LOCALAPPDATA%\BetterSettings\settings.ini)
    if let Some(saved) = crate::config::read(|cfg| cfg.game_dir.clone())
        .map(PathBuf::from)
        .and_then(|dir| probe_game_dir(&dir))
    {
        return Some(saved);
    }
    // 2. Portable override beside plugins\BSVI\game-dir.txt
    if let Some(portable) = read_game_dir_txt(&root.join("BSVI").join("game-dir.txt"))
        .and_then(|dir| probe_game_dir(&dir))
    {
        return Some(portable);
    }
    // 3. Explicit environment variables used by BSVI / VISE / LARP runners
    for var in ["BSVI_GAME_DIR", "VISE_GAME_DIR", "LARP_GAME_DIR", "VICTORY_GAME_EXE"] {
        if let Some(value) = std::env::var_os(var) {
            if let Some(found) = probe_game_dir(Path::new(&value)) {
                return Some(found);
            }
        }
    }
    // 4. Guest executable or folder passed on the runner command line
    for arg in std::env::args_os().skip(1) {
        if let Some(found) = probe_game_dir(Path::new(&arg)) {
            return Some(found);
        }
    }
    // 5. Walk up to 5 ancestor folders to handle <runner>/plugins/, <runner>/vise/plugins/,
    // and nested runner layouts such as Suspect/native/native/plugins/.
    for runner in root.ancestors().skip(1).take(5) {
        if let Some(found) = probe_game_dir(runner) {
            return Some(found);
        }
        if let Some(found) = read_game_dir_txt(&runner.join("game-dir.txt"))
            .and_then(|dir| probe_game_dir(&dir))
        {
            return Some(found);
        }
        for ini_name in ["launcher.ini", "vise.ini"] {
            if let Some(found) = read_ini_game_dir(&runner.join(ini_name))
                .and_then(|dir| probe_game_dir(&dir))
            {
                return Some(found);
            }
        }
        for json_name in ["launcher-config.json", "config.json", "settings.json"] {
            if let Some(found) = read_json_game_dir(&runner.join(json_name)) {
                return Some(found);
            }
        }
    }
    // 6. Standard runner appdata locations (Suspect, Darner, Hustler, VODKA, Tequila)
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        for dir in [
            local.join("Suspect"),
            local.join("Darner"),
            local.join("Hustler"),
            local.join("VODKA"),
            local.join("app.skuza.vodka"),
        ] {
            if let Some(found) = read_game_dir_txt(&dir.join("game-dir.txt"))
                .and_then(|d| probe_game_dir(&d))
            {
                return Some(found);
            }
            for json_name in ["launcher-config.json", "config.json", "settings.json"] {
                if let Some(found) = read_json_game_dir(&dir.join(json_name)) {
                    return Some(found);
                }
            }
        }
    }
    if let Some(roaming) = std::env::var_os("APPDATA").map(PathBuf::from) {
        for dir in [
            roaming.join("Darner"),
            roaming.join("app.tequila.launcher"),
            roaming.join("app.skuza.vodka"),
        ] {
            if let Some(found) = read_game_dir_txt(&dir.join("game-dir.txt"))
                .and_then(|d| probe_game_dir(&d))
            {
                return Some(found);
            }
            if let Some(found) = read_json_game_dir(&dir.join("launcher-config.json")) {
                return Some(found);
            }
        }
    }
    std::env::current_dir()
        .ok()
        .and_then(|folder| probe_game_dir(&folder))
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

fn set_service_state(state: u8) {
    SERVICE_STATE.store(state, Ordering::Release);
    STATUS_REVISION.fetch_add(1, Ordering::Release);
}

fn try_load_stock_from(game: &Path) -> Result<(), String> {
    if STOCK.get().is_some() {
        return Ok(());
    }
    let stock = StockBank::new(stock_packets(&game.join("audio.rpf"))?);
    let _ = STOCK.set(stock);
    *RESOLVED_GAME_DIR
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(game.to_path_buf());
    STATUS_REVISION.fetch_add(1, Ordering::Release);
    Ok(())
}

enum InitOutcome {
    Armed,
    MissingGameDir,
    PendingAudioHook(String),
    Failed,
}

fn try_initialize_once(
    root: &Path,
    image: usize,
    explicit: Option<&Path>,
    logged_missing: &mut bool,
) -> InitOutcome {
    let found = explicit
        .and_then(probe_game_dir)
        .or_else(|| game_folder(root));
    let Some(game) = found else {
        if !*logged_missing {
            *logged_missing = true;
            log_event(
                "BSVI native ringtone: game folder with audio.rpf not found — select it in BetterSettings Settings or VISE Menu",
            );
        }
        return InitOutcome::MissingGameDir;
    };
    if let Err(error) = try_load_stock_from(&game) {
        log_event(&format!(
            "BSVI native ringtone: stock audio retained ({error}) [folder={}]",
            game.display()
        ));
        return InitOutcome::MissingGameDir;
    }
    if image == 0 {
        return InitOutcome::PendingAudioHook("game image base unavailable".into());
    }
    let imports = match audio_imports(image) {
        Ok(imports) => imports,
        Err(error) => return InitOutcome::PendingAudioHook(error),
    };
    let provider = module_name(imports.targets[0]);
    let target_addrs = imports.targets;
    if let Err(error) = install(image, imports) {
        log_event(&format!(
            "BSVI native ringtone: stock audio retained ({error})"
        ));
        return InitOutcome::Failed;
    }
    restore_choices();
    log_event(&format!(
        "BSVI native ringtone: armed via {provider} (deq=0x{:X} disc=0x{:X} enq=0x{:X})",
        target_addrs[0], target_addrs[1], target_addrs[2]
    ));
    let _ = install_suspect_opus_hook(image);
    set_service_state(1);
    REVISION.fetch_add(1, Ordering::Release);
    InitOutcome::Armed
}

pub fn prepare(image: usize) {
    GAME_IMAGE.store(image, Ordering::Release);
    let Some(root) = ROOT.get() else {
        return;
    };
    let (sender, receiver) = mpsc::sync_channel::<WorkerCommand>(4);
    let started = std::thread::Builder::new()
        .name("BSVI native ringtone".into())
        .spawn(move || {
            let mut armed = false;
            let mut logged_missing = false;
            let mut last_hook_error: Option<String> = None;
            let mut retry_until: Option<Instant> =
                Some(Instant::now() + Duration::from_secs(45));
            let mut verify_at: Option<Instant> = None;

            match try_initialize_once(root, image, None, &mut logged_missing) {
                InitOutcome::Armed => {
                    armed = true;
                    retry_until = None;
                    verify_at = Some(Instant::now() + Duration::from_secs(6));
                }
                InitOutcome::MissingGameDir => {
                    set_service_state(2);
                    retry_until = None;
                }
                InitOutcome::PendingAudioHook(err) => {
                    last_hook_error = Some(err);
                }
                InitOutcome::Failed => {
                    set_service_state(3);
                    retry_until = None;
                }
            }

            loop {
                let command = if !armed && retry_until.is_some() {
                    match receiver.recv_timeout(Duration::from_millis(500)) {
                        Ok(command) => command,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            let img = GAME_IMAGE.load(Ordering::Acquire);
                            match try_initialize_once(root, img, None, &mut logged_missing) {
                                InitOutcome::Armed => {
                                    armed = true;
                                    retry_until = None;
                                    last_hook_error = None;
                                    verify_at = Some(Instant::now() + Duration::from_secs(6));
                                }
                                InitOutcome::MissingGameDir => {
                                    set_service_state(2);
                                    retry_until = None;
                                }
                                InitOutcome::PendingAudioHook(err) => {
                                    last_hook_error = Some(err);
                                    if retry_until
                                        .is_some_and(|deadline| Instant::now() >= deadline)
                                    {
                                        if let Some(reason) = last_hook_error.take() {
                                            log_event(&format!(
                                                "BSVI native ringtone: stock audio retained ({reason})"
                                            ));
                                        }
                                        set_service_state(3);
                                        retry_until = None;
                                    }
                                }
                                InitOutcome::Failed => {
                                    set_service_state(3);
                                    retry_until = None;
                                }
                            }
                            continue;
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                } else if armed && verify_at.is_some() {
                    let wait = verify_at
                        .unwrap()
                        .saturating_duration_since(Instant::now())
                        .max(Duration::from_millis(50));
                    match receiver.recv_timeout(wait) {
                        Ok(command) => command,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            let img = GAME_IMAGE.load(Ordering::Acquire);
                            let _ = verify_or_rehook_iat(img);
                            verify_at = None;
                            continue;
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                } else {
                    match receiver.recv() {
                        Ok(command) => command,
                        Err(_) => break,
                    }
                };

                match command {
                    WorkerCommand::ConfigureGameDir(chosen) => {
                        let Some(game) = probe_game_dir(&chosen) else {
                            if SERVICE_STATE.load(Ordering::Acquire) != 1 {
                                set_service_state(4);
                            }
                            log_event(&format!(
                                "BSVI native ringtone: '{}' does not contain audio.rpf",
                                chosen.display()
                            ));
                            continue;
                        };
                        if let Err(err) = crate::config::update(|cfg| {
                            cfg.game_dir = Some(game.to_string_lossy().into_owned());
                        }) {
                            log_event(&format!(
                                "BSVI native ringtone: could not save game folder ({err})"
                            ));
                        } else {
                            log_event(&format!(
                                "BSVI native ringtone: saved game folder '{}'",
                                game.display()
                            ));
                        }
                        if !armed {
                            logged_missing = false;
                            let img = GAME_IMAGE.load(Ordering::Acquire);
                            match try_initialize_once(root, img, Some(&game), &mut logged_missing)
                            {
                                InitOutcome::Armed => {
                                    armed = true;
                                    retry_until = None;
                                    last_hook_error = None;
                                    verify_at = Some(Instant::now() + Duration::from_secs(6));
                                }
                                InitOutcome::MissingGameDir => {
                                    set_service_state(2);
                                    retry_until = None;
                                }
                                InitOutcome::PendingAudioHook(err) => {
                                    last_hook_error = Some(err);
                                    set_service_state(0);
                                    retry_until =
                                        Some(Instant::now() + Duration::from_secs(15));
                                }
                                InitOutcome::Failed => {
                                    set_service_state(3);
                                    retry_until = None;
                                }
                            }
                        } else {
                            *RESOLVED_GAME_DIR
                                .lock()
                                .unwrap_or_else(|e| e.into_inner()) = Some(game);
                            STATUS_REVISION.fetch_add(1, Ordering::Release);
                            REVISION.fetch_add(1, Ordering::Release);
                        }
                    }
                    WorkerCommand::Select(selection) => {
                        let img = GAME_IMAGE.load(Ordering::Acquire);
                        if !armed {
                            match try_initialize_once(root, img, None, &mut logged_missing) {
                                InitOutcome::Armed => {
                                    armed = true;
                                    retry_until = None;
                                    last_hook_error = None;
                                }
                                InitOutcome::MissingGameDir => {
                                    set_service_state(2);
                                }
                                InitOutcome::PendingAudioHook(err) => {
                                    if retry_until.is_none() {
                                        log_event(&format!(
                                            "BSVI native ringtone: stock audio retained ({err})"
                                        ));
                                        set_service_state(3);
                                    } else {
                                        last_hook_error = Some(err);
                                    }
                                }
                                InitOutcome::Failed => {
                                    set_service_state(3);
                                    retry_until = None;
                                }
                            }
                        } else {
                            let _ = verify_or_rehook_iat(img);
                        }
                        let result = if armed {
                            save_selection(
                                selection.person,
                                selection.name.as_deref(),
                                selection.clip,
                            )
                        } else {
                            Err(SelectionError::Unavailable)
                        };
                        let _ = selection.reply.send(result);
                        if armed {
                            log_diagnostics();
                        }
                    }
                }
            }
        });
    if started.is_ok() {
        let _ = WORKER.set(sender);
    }
}

pub fn needs_game_folder() -> bool {
    matches!(SERVICE_STATE.load(Ordering::Acquire), 2 | 4)
}

pub fn status_revision() -> usize {
    STATUS_REVISION.load(Ordering::Acquire)
}

pub fn service_status() -> ServiceStatus {
    if PICKER_OPEN.load(Ordering::Acquire) {
        return ServiceStatus::Picking;
    }
    match SERVICE_STATE.load(Ordering::Acquire) {
        1 => {
            let folder = RESOLVED_GAME_DIR
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
            ServiceStatus::Armed(folder)
        }
        2 => ServiceStatus::MissingGameFolder,
        3 => ServiceStatus::HookUnavailable,
        4 => ServiceStatus::InvalidFolder,
        _ => ServiceStatus::Initializing,
    }
}

pub fn status_label() -> String {
    match service_status() {
        ServiceStatus::Picking => "Selecting folder...".to_string(),
        ServiceStatus::Armed(Some(name)) => format!("Armed ({name})"),
        ServiceStatus::Armed(None) => "Armed".to_string(),
        ServiceStatus::MissingGameFolder => "Select game folder (audio.rpf)".to_string(),
        ServiceStatus::HookUnavailable => "Audio hook unavailable".to_string(),
        ServiceStatus::InvalidFolder => "No audio.rpf in chosen folder".to_string(),
        ServiceStatus::Initializing => "Initializing...".to_string(),
    }
}

pub fn pick_game_folder_async() {
    if PICKER_OPEN
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    STATUS_REVISION.fetch_add(1, Ordering::Release);
    let _ = std::thread::Builder::new()
        .name("BSVI game folder picker".into())
        .spawn(|| {
            if let Some(chosen) = folder_picker::pick_folder(
                "Select GTA VI game folder (the folder containing audio.rpf)",
            ) {
                if let Some(game) = probe_game_dir(&chosen) {
                    if let Some(worker) = WORKER.get() {
                        let _ = worker.send(WorkerCommand::ConfigureGameDir(game));
                    } else {
                        let _ = crate::config::update(|cfg| {
                            cfg.game_dir = Some(game.to_string_lossy().into_owned());
                        });
                        log_event(&format!(
                            "BSVI native ringtone: saved game folder '{}' (restart to arm)",
                            game.display()
                        ));
                    }
                } else {
                    if SERVICE_STATE.load(Ordering::Acquire) != 1 {
                        set_service_state(4);
                    }
                    log_event(&format!(
                        "BSVI native ringtone: selected folder '{}' does not contain audio.rpf",
                        chosen.display()
                    ));
                }
            }
            PICKER_OPEN.store(false, Ordering::Release);
            STATUS_REVISION.fetch_add(1, Ordering::Release);
        });
}

#[cfg(windows)]
mod folder_picker {
    use std::ffi::c_void;
    use std::path::PathBuf;

    const BIF_RETURNONLYFSDIRS: u32 = 0x0001;
    const BIF_EDITBOX: u32 = 0x0010;
    const BIF_NEWDIALOGSTYLE: u32 = 0x0040;
    const COINIT_APARTMENTTHREADED: u32 = 0x2;

    #[repr(C)]
    struct BrowseInfoW {
        hwnd_owner: *mut c_void,
        pidl_root: *const c_void,
        psz_display_name: *mut u16,
        lpsz_title: *const u16,
        ul_flags: u32,
        lpfn: *const c_void,
        lparam: isize,
        i_image: i32,
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHBrowseForFolderW(lpbi: *mut BrowseInfoW) -> *mut c_void;
        fn SHGetPathFromIDListW(pidl: *const c_void, psz_path: *mut u16) -> i32;
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(reserved: *mut c_void, coinit: u32) -> i32;
        fn CoUninitialize();
        fn CoTaskMemFree(pv: *mut c_void);
    }

    pub fn pick_folder(title: &str) -> Option<PathBuf> {
        let mut title_wide: Vec<u16> = title.encode_utf16().collect();
        title_wide.push(0);
        let mut display_name = vec![0u16; 260];
        let mut path_buf = vec![0u16; 1024];

        // SAFETY: STA COM initialization on dedicated background picker thread.
        let hr = unsafe { CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED) };
        let com_inited = hr >= 0;

        let mut bi = BrowseInfoW {
            hwnd_owner: std::ptr::null_mut(),
            pidl_root: std::ptr::null(),
            psz_display_name: display_name.as_mut_ptr(),
            lpsz_title: title_wide.as_ptr(),
            ul_flags: BIF_RETURNONLYFSDIRS | BIF_EDITBOX | BIF_NEWDIALOGSTYLE,
            lpfn: std::ptr::null(),
            lparam: 0,
            i_image: 0,
        };

        // SAFETY: `bi` references valid buffers for the lifetime of the modal dialog.
        let pidl = unsafe { SHBrowseForFolderW(&mut bi) };
        let chosen = if !pidl.is_null() {
            // SAFETY: `pidl` was returned by `SHBrowseForFolderW`; `path_buf` holds >= MAX_PATH u16s.
            let ok = unsafe { SHGetPathFromIDListW(pidl, path_buf.as_mut_ptr()) } != 0;
            // SAFETY: PIDLs returned by `SHBrowseForFolderW` must be freed via `CoTaskMemFree`.
            unsafe { CoTaskMemFree(pidl) };
            if ok {
                let len = path_buf.iter().position(|&c| c == 0).unwrap_or(path_buf.len());
                (len > 0).then(|| PathBuf::from(String::from_utf16_lossy(&path_buf[..len])))
            } else {
                None
            }
        } else {
            None
        };

        if com_inited {
            // SAFETY: Balanced with successful `CoInitializeEx` above.
            unsafe { CoUninitialize() };
        }
        chosen
    }
}

#[cfg(not(windows))]
mod folder_picker {
    use std::path::PathBuf;
    pub fn pick_folder(_title: &str) -> Option<PathBuf> {
        None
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
        .try_send(WorkerCommand::Select(Selection {
            person,
            name,
            clip,
            reply,
        }))
        .map_err(|_| SelectionError::Unavailable)?;
    Ok(receiver)
}

fn frame_audio(packets: &[Packet]) -> FramedAudio {
    let framed: Vec<FramedPacket> = packets
        .iter()
        .map(|packet| {
            let mut out = [0u8; PACKET_SIZE + 2];
            out[0] = 0x40;
            out[1] = 0x01;
            out[2..].copy_from_slice(packet);
            out
        })
        .collect();
    framed.into()
}

fn retain_old_framed(old: Option<Tone>) {
    if SUSPECT_OPUS_ENQUEUE.load(Ordering::Acquire) == 0 {
        return;
    }
    let Some(tone) = old else {
        return;
    };
    let mut retained = RETAINED_FRAMED
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if !retained.iter().any(|a| Arc::ptr_eq(a, &tone.framed)) {
        if retained.len() >= 8 {
            retained.remove(0);
        }
        retained.push(tone.framed);
    }
}

fn load_tone(name: &str, clip: Option<Clip>) -> Result<Tone, String> {
    let pcm = preview_audio(name, clip)?;
    let encoded = encode(&pcm)?;
    let framed = frame_audio(&encoded);
    Ok(Tone {
        name: name.to_owned(),
        audio: encoded.into(),
        framed,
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
        let (pref, saved_clips) = crate::config::read(|cfg| {
            let profile = &cfg.profiles[person.index()];
            (profile.ringtone.clone(), profile.ringtone_clips.clone())
        });
        let mut clips = Clips::new();
        for (clip_name, (start_ms, end_ms)) in saved_clips {
            let clip = Clip { start_ms, end_ms };
            if clip.valid() && files.iter().any(|file| file == &clip_name) {
                clips.insert(clip_name, clip);
            }
        }
        let name = match pref {
            crate::config::RingtonePreference::File(ref saved_name) => {
                files.iter().find(|file| file.as_str() == saved_name.as_str())
            }
            crate::config::RingtonePreference::Unset => legacy,
            crate::config::RingtonePreference::Original => None,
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
                            framed: tone.framed.clone(),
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
    let previous = {
        let mut tones = TONES.lock().unwrap_or_else(|error| error.into_inner());
        let previous = std::mem::replace(&mut *tones, restored);
        HAS_ACTIVE_TONE.store(tones[0].is_some() || tones[1].is_some(), Ordering::Release);
        previous
    };
    for old in previous {
        retain_old_framed(old);
    }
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
    let previous = {
        let mut tones = TONES.lock().unwrap_or_else(|error| error.into_inner());
        let previous = std::mem::replace(&mut tones[person.index()], tone);
        HAS_ACTIVE_TONE.store(tones[0].is_some() || tones[1].is_some(), Ordering::Release);
        previous
    };
    retain_old_framed(previous);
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
        let previous = if active {
            let taken = tones[index].take();
            HAS_ACTIVE_TONE.store(tones[0].is_some() || tones[1].is_some(), Ordering::Release);
            taken
        } else {
            None
        };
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
        retain_old_framed(previous);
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
    let pref = match name {
        Some(name) => crate::config::RingtonePreference::File(name.to_owned()),
        None => crate::config::RingtonePreference::Original,
    };
    let saved_clips: std::collections::BTreeMap<String, (u64, u64)> = clips
        .iter()
        .map(|(name, clip)| (name.clone(), (clip.start_ms, clip.end_ms)))
        .collect();
    crate::config::update(|cfg| {
        let profile = &mut cfg.profiles[person.index()];
        profile.ringtone = pref;
        profile.ringtone_clips = saved_clips;
    })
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

fn module_handle(address: usize) -> Option<*mut c_void> {
    let mut module = std::ptr::null_mut();
    const FROM_ADDRESS_UNCHANGED: u32 = 4 | 2;
    let ok = unsafe {
        crate::GetModuleHandleExW(FROM_ADDRESS_UNCHANGED, address as *const u16, &mut module)
    };
    (ok != 0 && !module.is_null()).then_some(module)
}

fn self_module() -> Option<*mut c_void> {
    module_handle(self_module as *const () as usize)
}

fn audio_target(
    mut address: usize,
    host: usize,
    size: usize,
    export: usize,
    image: usize,
    self_mod: Option<*mut c_void>,
) -> Option<usize> {
    for _ in 0..4 {
        if !executable(address) {
            return None;
        }
        if address == export || matches!(address.checked_sub(host), Some(rva) if rva < size) {
            return Some(address);
        }
        if let Some(module) = module_handle(address) {
            // Accept Xbox HLE runtime DLLs (e.g. suspect_native.dll) while refusing
            // our own plugin module or the guest image itself.
            if Some(module) != self_mod && (module as usize) != image {
                return Some(address);
            }
            return None;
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
    let Some(module) = module_handle(address) else {
        return if executable(address) {
            "executable memory outside a loaded module"
        } else {
            "not executable"
        }
        .to_owned();
    };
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
    let self_mod = self_module();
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
        let Some(target) = audio_target(address, host, size, export, image, self_mod) else {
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

fn our_replacements() -> [usize; 3] {
    [
        dequeue as *const () as usize,
        disconnect as *const () as usize,
        enqueue as *const () as usize,
    ]
}

fn verify_or_rehook_iat(image: usize) -> bool {
    if image == 0 || SERVICE_STATE.load(Ordering::Acquire) != 1 {
        return false;
    }
    let expected = our_replacements();
    let targets = [&DEQUEUE, &DISCONNECT, &ENQUEUE];
    let self_mod = self_module();
    let mut all_ok = true;
    for (index, &(slot, _, name)) in IMPORTS.iter().enumerate() {
        let mut raw = [0u8; 8];
        if !read_memory(image + slot, &mut raw) {
            all_ok = false;
            continue;
        }
        let current = usize::from_le_bytes(raw);
        if current == expected[index] {
            continue;
        }
        let label = String::from_utf8_lossy(&name[..name.len() - 1]);
        log_event(&format!(
            "BSVI native ringtone: IAT slot {label} changed to 0x{current:X} ({}), re-hooking",
            module_name(current)
        ));
        if executable(current) && module_handle(current) != self_mod {
            targets[index].store(current, Ordering::Release);
            if replace_audio_slot(image + slot, current, expected[index]) {
                log_event(&format!("BSVI native ringtone: re-hooked {label} successfully"));
                continue;
            }
        }
        all_ok = false;
    }
    let _ = install_suspect_opus_hook(image);
    all_ok
}

pub fn log_diagnostics() {
    if SERVICE_STATE.load(Ordering::Acquire) != 1 {
        return;
    }
    let img = GAME_IMAGE.load(Ordering::Acquire);
    let iat_ok = verify_or_rehook_iat(img);
    let matches = MATCHES.load(Ordering::Relaxed);
    if matches == 0 {
        log_event(&format!(
            "BSVI native ringtone: diag iat_ok={iat_ok} seen_iat={} seen_direct={} has_tone={} matches={matches}",
            LOGGED_FIRST_ENQUEUE.load(Ordering::Relaxed),
            LOGGED_FIRST_SUSPECT.load(Ordering::Relaxed),
            HAS_ACTIVE_TONE.load(Ordering::Relaxed),
        ));
    }
}

fn replace_relay_target(ptr_addr: usize, expected: usize, replacement: usize) -> bool {
    let mut protection = 0;
    unsafe {
        if VirtualProtect(
            ptr_addr as *const _,
            size_of::<usize>(),
            PAGE_READWRITE,
            &mut protection,
        ) == 0
        {
            return false;
        }
        let ptr = ptr_addr as *mut usize;
        let ok = if ptr.read_unaligned() == expected {
            ptr.write_unaligned(replacement);
            true
        } else {
            false
        };
        VirtualProtect(
            ptr_addr as *const _,
            size_of::<usize>(),
            protection,
            &mut protection,
        );
        if ok {
            let _ = FlushInstructionCache(
                GetCurrentProcess(),
                ptr_addr as *const c_void,
                size_of::<usize>(),
            );
        }
        ok
    }
}

/// When running under Suspect (or any runner that MinHook-detours GTA VI's RAGE
/// Opus enqueue function `0x4F20AD0` before it reaches the `XApuEnqueueCommand` IAT),
/// chain cleanly through the runner's `FF 25 00 00 00 00 <u64>` relay slot.
/// Untouched on Clancy/Vodka/Tequila where `0x4F20AD0` is not detoured.
fn install_suspect_opus_hook(image: usize) -> bool {
    if image == 0 {
        return false;
    }
    let fn_addr = image + RAGE_OPUS_ENQUEUE_RVA;
    let mut head = [0u8; 16];
    if !read_memory(fn_addr, &mut head) || head[0] != 0xE9 {
        return false;
    }
    let Some(relay) = branch_target(fn_addr, &head) else {
        return false;
    };
    let mut relay_bytes = [0u8; 16];
    if !read_memory(relay, &mut relay_bytes)
        || relay_bytes[..6] != [0xFF, 0x25, 0x00, 0x00, 0x00, 0x00]
    {
        return false;
    }
    let target = usize::from_le_bytes(relay_bytes[6..14].try_into().unwrap());
    let replacement = suspect_opus_enqueue as *const () as usize;
    if target == replacement {
        return true;
    }
    let self_mod = self_module();
    if !executable(target) || module_handle(target) == self_mod {
        return false;
    }
    SUSPECT_OPUS_ENQUEUE.store(target, Ordering::Release);
    if replace_relay_target(relay + 6, target, replacement) {
        log_event(&format!(
            "BSVI native ringtone: chained Opus decode hook at 0x{:X} (relay=0x{relay:X} -> {}@0x{target:X})",
            RAGE_OPUS_ENQUEUE_RVA,
            module_name(target)
        ));
        true
    } else {
        SUSPECT_OPUS_ENQUEUE.store(0, Ordering::Release);
        false
    }
}

unsafe extern "system" fn suspect_opus_enqueue(
    req: *const u8,
    a2: usize,
    a3: usize,
    a4: usize,
) -> usize {
    let forward: unsafe extern "system" fn(*const u8, usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(SUSPECT_OPUS_ENQUEUE.load(Ordering::Relaxed)) };
    if req.is_null() {
        return unsafe { forward(req, a2, a3, a4) };
    }
    // Hot path: read `req->size` directly (no kernel VirtualQuery/ReadProcessMemory syscalls
    // and no shared atomic RMWs). `suspect_native.dll+0xD21730` reads these exact fields immediately.
    let size = unsafe { req.add(8).cast::<usize>().read_unaligned() };
    if !LOGGED_FIRST_SUSPECT.load(Ordering::Relaxed)
        && !LOGGED_FIRST_SUSPECT.swap(true, Ordering::AcqRel)
    {
        let data_ptr = unsafe { req.cast::<usize>().read_unaligned() };
        log_event(&format!(
            "BSVI native ringtone: first direct Opus enqueue (data=0x{data_ptr:X} size={size})"
        ));
    }
    if size != PACKET_SIZE + 2 || !HAS_ACTIVE_TONE.load(Ordering::Relaxed) {
        return unsafe { forward(req, a2, a3, a4) };
    }
    let data_ptr = unsafe { req.cast::<usize>().read_unaligned() } as *const u8;
    if data_ptr.is_null() {
        return unsafe { forward(req, a2, a3, a4) };
    }
    let hdr = unsafe { data_ptr.cast::<[u8; 2]>().read_unaligned() };
    if hdr != [0x40, 0x01] {
        return unsafe { forward(req, a2, a3, a4) };
    }
    let Some(stock) = STOCK.get() else {
        return unsafe { forward(req, a2, a3, a4) };
    };
    let payload_ptr = unsafe { data_ptr.add(2) };
    let first8 = u64::from_le_bytes(unsafe { payload_ptr.cast::<[u8; 8]>().read_unaligned() });
    if !stock.may_contain(first8) {
        return unsafe { forward(req, a2, a3, a4) };
    }
    // SAFETY: `[u8; 320]` has alignment 1 and `data_ptr` holds `size == 322` valid bytes.
    let packet: &Packet = unsafe { &*(payload_ptr as *const Packet) };
    let Some(&index) = stock.packets.get(packet) else {
        return unsafe { forward(req, a2, a3, a4) };
    };
    let person = wallpaper::protagonist();
    let framed = person.and_then(|person| {
        TONES.lock().unwrap_or_else(|error| error.into_inner())[person.index()]
            .as_ref()
            .map(|tone| tone.framed.clone())
    });
    let Some(framed) = framed else {
        if !LOGGED_NO_TONE.load(Ordering::Relaxed) && !LOGGED_NO_TONE.swap(true, Ordering::AcqRel)
        {
            log_event(&format!(
                "BSVI native ringtone: matched Dreamy packet #{index} (direct) but no custom tone active for {person:?}"
            ));
        }
        return unsafe { forward(req, a2, a3, a4) };
    };
    let mut req_copy = unsafe { req.cast::<[u8; 64]>().read_unaligned() };
    let replacement_ptr = framed[index].as_ptr() as usize;
    req_copy[0..8].copy_from_slice(&replacement_ptr.to_le_bytes());
    if MATCHES.fetch_add(1, Ordering::Relaxed) == 0 {
        log_event(&format!(
            "BSVI native ringtone: first stock packet replaced via direct Opus hook (packet=#{index}, {person:?})"
        ));
    }
    unsafe { forward(req_copy.as_ptr(), a2, a3, a4) }
}

fn install(image: usize, imports: AudioImports) -> Result<(), String> {
    DEQUEUE.store(imports.targets[0], Ordering::Release);
    DISCONNECT.store(imports.targets[1], Ordering::Release);
    ENQUEUE.store(imports.targets[2], Ordering::Release);
    let replacements = our_replacements();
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
        unsafe { std::mem::transmute(ENQUEUE.load(Ordering::Relaxed)) };
    if command.is_null() {
        return unsafe { forward(connection, command, total) };
    }
    // This is the same packed command whose header the original HLE
    // entry point immediately reads. Filter common commands before copying.
    let kind = unsafe { command.cast::<u32>().read_unaligned() };
    if !LOGGED_FIRST_ENQUEUE.load(Ordering::Relaxed)
        && !LOGGED_FIRST_ENQUEUE.swap(true, Ordering::AcqRel)
    {
        let size = unsafe { command.add(40).cast::<u32>().read_unaligned() };
        let input = unsafe { command.add(44).cast::<usize>().read_unaligned() };
        log_event(&format!(
            "BSVI native ringtone: first XApuEnqueueCommand (conn=0x{connection:X} kind={kind} size={size} input=0x{input:X})"
        ));
    }
    if kind != 3 || !HAS_ACTIVE_TONE.load(Ordering::Relaxed) {
        return unsafe { forward(connection, command, total) };
    }
    let size = unsafe { command.add(40).cast::<u32>().read_unaligned() };
    if size != 320 {
        return unsafe { forward(connection, command, total) };
    }
    let input = unsafe { command.add(44).cast::<usize>().read_unaligned() };
    if input == 0 {
        return unsafe { forward(connection, command, total) };
    }
    let Some(stock) = STOCK.get() else {
        return unsafe { forward(connection, command, total) };
    };
    let input_ptr = input as *const u8;
    let first8 = u64::from_le_bytes(unsafe { input_ptr.cast::<[u8; 8]>().read_unaligned() });
    if !stock.may_contain(first8) {
        return unsafe { forward(connection, command, total) };
    }
    // SAFETY: `[u8; 320]` has alignment 1 and `input_ptr` holds `size == 320` valid bytes.
    let packet: &Packet = unsafe { &*(input_ptr as *const Packet) };
    let Some(&index) = stock.packets.get(packet) else {
        return unsafe { forward(connection, command, total) };
    };
    let person = wallpaper::protagonist();
    let audio = person.and_then(|person| {
        TONES.lock().unwrap_or_else(|error| error.into_inner())[person.index()]
            .as_ref()
            .map(|tone| tone.audio.clone())
    });
    let Some(audio) = audio else {
        if !LOGGED_NO_TONE.load(Ordering::Relaxed) && !LOGGED_NO_TONE.swap(true, Ordering::AcqRel)
        {
            log_event(&format!(
                "BSVI native ringtone: matched Dreamy packet #{index} but no custom tone active for {person:?}"
            ));
        }
        return unsafe { forward(connection, command, total) };
    };
    let mut request = unsafe { command.cast::<[u8; 64]>().read_unaligned() };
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
        assert_eq!(audio_target(0, 0, 1000, 0, 0, None), None);
    }
}
