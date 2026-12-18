use crate::import_image::{Crop, Image};
use crate::integration::observer::log_event;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::SystemTime,
};

const THUMBNAILS: usize = 32;
const CACHED_ANIMATIONS: usize = 3;
type Animation = Arc<[crate::import_image::GifFrame]>;
type GalleryItems = Arc<[Arc<Wallpaper>]>;
type GalleryCache<T> = Mutex<std::collections::VecDeque<(usize, Option<Arc<T>>)>>;
static ANIMATION_CACHE: GalleryCache<[crate::import_image::GifFrame]> =
    Mutex::new(std::collections::VecDeque::new());
static THUMBNAIL_CACHE: GalleryCache<Thumbnail> = Mutex::new(std::collections::VecDeque::new());
static NEXT_ID: AtomicUsize = AtomicUsize::new(4);
static DIRECTORY: OnceLock<PathBuf> = OnceLock::new();
static PATH: OnceLock<PathBuf> = OnceLock::new();
static STATE: Mutex<State> = Mutex::new(State {
    files: Vec::new(),
    gallery_views: [None, None, None],
    favorites: Vec::new(),
    profiles: [None, None],
    rotated: [None, None],
    rotation_request: [0; 2],
    rotation_ready: [false; 2],
    protagonist: None,
    settings: [Settings::DEFAULT; 2],
});
static SCAN: AtomicBool = AtomicBool::new(false);

struct State {
    files: Vec<Arc<Wallpaper>>,
    gallery_views: [Option<GalleryItems>; 3],
    favorites: Vec<String>,
    profiles: [Option<Arc<Wallpaper>>; 2],
    rotated: [Option<Arc<Wallpaper>>; 2],
    rotation_request: [usize; 2],
    rotation_ready: [bool; 2],
    protagonist: Option<Protagonist>,
    settings: [Settings; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub enabled: bool,
    pub blur: u8,
    pub rotation: Rotation,
    pub animation_fps: AnimationFps,
    pub quality: ImageQuality,
}
impl Settings {
    const DEFAULT: Self = Self {
        enabled: true,
        blur: 0,
        rotation: Rotation::Off,
        animation_fps: AnimationFps::Fps15,
        quality: ImageQuality::Standard,
    };
    fn parse(data: &str, fallback: Self) -> Self {
        let mut settings = fallback;
        let mut saved_fps = None;
        for line in data.lines() {
            match line.trim() {
                "wallpapers=on" => settings.enabled = true,
                "wallpapers=off" => settings.enabled = false,
                "blur=on" => settings.blur = 100,
                "blur=off" => settings.blur = 0,
                "rotation=on" => settings.rotation = Rotation::All,
                "rotation=off" => settings.rotation = Rotation::Off,
                "rotation=favorites" => settings.rotation = Rotation::Favorites,
                "rotation=animated" => settings.rotation = Rotation::Animated,
                "animate_gifs=on" => settings.animation_fps = AnimationFps::Fps15,
                "animate_gifs=off" => settings.animation_fps = AnimationFps::Off,
                "quality=standard" => settings.quality = ImageQuality::Standard,
                "quality=high" => settings.quality = ImageQuality::High,
                line => {
                    if let Some(value) = line
                        .strip_prefix("animation_fps=")
                        .and_then(|value| value.parse::<u8>().ok())
                        .and_then(|fps| {
                            AnimationFps::OPTIONS
                                .into_iter()
                                .find(|mode| *mode as u8 == fps)
                        })
                    {
                        saved_fps = Some(value);
                    }
                    if let Some(value) = line
                        .strip_prefix("blur=")
                        .and_then(|value| value.parse::<u8>().ok())
                    {
                        settings.blur = normalize_blur(value);
                    }
                }
            }
        }
        settings.animation_fps = saved_fps.unwrap_or(settings.animation_fps);
        settings
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AnimationFps {
    Off = 0,
    Fps10 = 10,
    #[default]
    Fps15 = 15,
    Fps20 = 20,
    Fps25 = 25,
}

impl AnimationFps {
    pub const OPTIONS: [Self; 5] = [
        Self::Off,
        Self::Fps10,
        Self::Fps15,
        Self::Fps20,
        Self::Fps25,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Disabled",
            Self::Fps10 => "10 FPS",
            Self::Fps15 => "15 FPS",
            Self::Fps20 => "20 FPS",
            Self::Fps25 => "25 FPS",
        }
    }

    pub fn interval(self) -> Option<std::time::Duration> {
        (self != Self::Off)
            .then(|| std::time::Duration::from_nanos(1_000_000_000u64.div_ceil(self as u64)))
    }
}

#[derive(Clone, Copy, Default, Debug, Hash, PartialEq, Eq)]
pub enum ImageQuality {
    #[default]
    Standard,
    High,
}

impl ImageQuality {
    pub const OPTIONS: [Self; 2] = [Self::Standard, Self::High];

    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::High => "High",
        }
    }

    pub fn still_size(self) -> [u16; 2] {
        match self {
            Self::Standard => [256, 512],
            Self::High => [512, 1024],
        }
    }

    pub fn gif_size(self) -> [u16; 2] {
        let [width, height] = self.still_size();
        [width / 2, height / 2]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation {
    Off,
    All,
    Favorites,
    Animated,
}
impl Rotation {
    pub const OPTIONS: [Self; 4] = [Self::Off, Self::All, Self::Favorites, Self::Animated];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Disabled",
            Self::All => "All wallpapers",
            Self::Favorites => "Favorites only",
            Self::Animated => "Live only",
        }
    }

    fn includes(self, item: &Wallpaper, favorites: &[String]) -> bool {
        match self {
            Self::Off => false,
            Self::All => true,
            Self::Favorites => favorites.contains(&item.preference),
            Self::Animated => item.is_animated(),
        }
    }
}

#[derive(Clone, Copy)]
pub enum Setting {
    Wallpapers,
    Blur(u8),
    Rotation(Rotation),
    AnimationFps(AnimationFps),
    Quality(ImageQuality),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Protagonist {
    Jason,
    Lucia,
}
impl Protagonist {
    pub fn from_hash(hash: u32) -> Option<Self> {
        match hash {
            0x072B_3FF4 => Some(Self::Jason),
            0xD058_819F => Some(Self::Lucia),
            _ => None,
        }
    }
    pub(crate) fn index(self) -> usize {
        match self {
            Self::Jason => 0,
            Self::Lucia => 1,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Jason => "Jason",
            Self::Lucia => "Lucia",
        }
    }
    fn filename(self) -> &'static str {
        match self {
            Self::Jason => "wallpaper-jason.txt",
            Self::Lucia => "wallpaper-lucia.txt",
        }
    }
}
pub fn protagonist() -> Option<Protagonist> {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).protagonist
}
pub fn detect(protagonist: Option<Protagonist>) -> bool {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let changed = state.protagonist != protagonist;
    state.protagonist = protagonist;
    changed
}
fn settings_name(person: Protagonist) -> &'static str {
    match person {
        Protagonist::Jason => "settings-jason.txt",
        Protagonist::Lucia => "settings-lucia.txt",
    }
}
pub fn settings() -> Settings {
    let state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    state
        .protagonist
        .map(|person| state.settings[person.index()])
        .unwrap_or(Settings::DEFAULT)
}
pub fn enabled() -> bool {
    settings().enabled
}
pub fn change_setting(setting: Setting) -> std::io::Result<()> {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let person = state
        .protagonist
        .ok_or_else(|| std::io::Error::other("character unavailable"))?;
    let previous = state.settings[person.index()];
    let mut next = previous;
    match setting {
        Setting::Wallpapers => next.enabled = !next.enabled,
        Setting::Blur(value) => next.blur = normalize_blur(value),
        Setting::Rotation(mode) => next.rotation = mode,
        Setting::AnimationFps(value) => next.animation_fps = value,
        Setting::Quality(value) => next.quality = value,
    }
    if let Some(path) = PATH.get() {
        write_preference(
            &path.with_file_name(settings_name(person)),
            &format!(
                "wallpapers={}\nblur={}\nrotation={}\nanimate_gifs={}\nanimation_fps={}\nquality={}\n",
                if next.enabled { "on" } else { "off" },
                next.blur,
                match next.rotation {
                    Rotation::Off => "off",
                    Rotation::All => "on",
                    Rotation::Favorites => "favorites",
                    Rotation::Animated => "animated",
                },
                if next.animation_fps == AnimationFps::Off {
                    "off"
                } else {
                    "on"
                },
                next.animation_fps as u8,
                match next.quality {
                    ImageQuality::Standard => "standard",
                    ImageQuality::High => "high",
                },
            ),
        )?;
    }
    if state.rotated[person.index()]
        .as_ref()
        .is_some_and(|item| !next.rotation.includes(item, &state.favorites))
    {
        state.rotated[person.index()] = None;
    }
    if previous.rotation != next.rotation || previous.enabled != next.enabled {
        state.rotation_request[person.index()] += 1;
        state.rotation_ready[person.index()] = false;
    }
    state.settings[person.index()] = next;
    Ok(())
}
pub(crate) fn preference_path(name: &str) -> Option<PathBuf> {
    PATH.get().map(|path| path.with_file_name(name))
}

pub(crate) fn write_preference(path: &Path, value: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, value)?;
    std::fs::rename(temp, path)
}
pub const BLUR_STEP: u8 = 5;
pub const BLUR_LEVELS: usize = (100 / BLUR_STEP) as usize;

fn normalize_blur(value: u8) -> u8 {
    ((value.min(100) + BLUR_STEP / 2) / BLUR_STEP) * BLUR_STEP
}

#[derive(Default)]
pub struct BlurredTexture {
    pixels: OnceLock<Box<[u8]>>,
    pub ready: AtomicBool,
    pub attempted: AtomicBool,
}

#[derive(Default)]
pub struct WallpaperTextures {
    pixels: OnceLock<Result<Box<[u8]>, String>>,
    pub ready: AtomicBool,
    pub attempted: AtomicBool,
    pub blurred: [BlurredTexture; BLUR_LEVELS],
}

pub struct Wallpaper {
    pub id: usize,
    pub name: String,
    textures: [WallpaperTextures; ImageQuality::OPTIONS.len()],
    pub(crate) preference: String,
    stamp: Option<(u64, SystemTime)>,
    source: PathBuf,
    animation_frames: u32,
    pub crop: Option<Crop>,
}

pub struct Thumbnail {
    pub pixels: Box<[u8]>,
    pub warning: bool,
}

pub const THUMB_WIDTH: usize = 112;
pub const THUMB_HEIGHT: usize = 224;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Favorites,
    Animated,
}

impl Filter {
    pub const OPTIONS: [Self; 3] = [Self::All, Self::Favorites, Self::Animated];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Favorites => "Favorites",
            Self::Animated => "Live",
        }
    }

    fn matches(self, file: &Wallpaper, favorites: &[String]) -> bool {
        match self {
            Self::All => true,
            Self::Favorites => favorites.contains(&file.preference),
            Self::Animated => file.is_animated(),
        }
    }

    pub fn load() -> Self {
        match preference_path("gallery-filter.txt")
            .and_then(|path| std::fs::read_to_string(path).ok())
            .as_deref()
        {
            Some("favorites") => Self::Favorites,
            Some("gifs" | "animated") => Self::Animated,
            _ => Self::All,
        }
    }

    pub fn save(self) {
        let value = match self {
            Self::All => "all",
            Self::Favorites => "favorites",
            Self::Animated => "animated",
        };
        if let Some(path) = preference_path("gallery-filter.txt")
            && let Err(error) = write_preference(&path, value)
        {
            log_event(&format!("BSVI: could not save gallery filter ({error})"));
        }
    }
}

pub fn open_folder() {
    let Some(folder) = DIRECTORY.get().cloned().filter(|path| path.is_absolute()) else {
        return;
    };
    if std::thread::Builder::new()
        .name("BSVI wallpaper folder".into())
        .spawn(move || {
            let result = std::fs::create_dir_all(&folder).and_then(|()| {
                let windows = std::env::var_os("SystemRoot")
                    .ok_or_else(|| std::io::Error::other("Windows directory unavailable"))?;
                std::process::Command::new(PathBuf::from(windows).join("explorer.exe"))
                    .arg(&folder)
                    .spawn()
            });
            if let Err(error) = result {
                log_event(&format!("BSVI: could not open wallpaper folder ({error})"));
            }
        })
        .is_err()
    {
        log_event("BSVI: could not start wallpaper folder worker");
    }
}

pub fn gallery(filter: Filter) -> (GalleryItems, Option<String>) {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let slot = filter as usize;
    let files = match &state.gallery_views[slot] {
        Some(files) => files.clone(),
        None => {
            let files: GalleryItems = state
                .files
                .iter()
                .filter(|file| filter.matches(file, &state.favorites))
                .cloned()
                .collect();
            state.gallery_views[slot] = Some(files.clone());
            files
        }
    };
    let active = state
        .protagonist
        .and_then(|person| active_wallpaper(&state, person.index()))
        .map(|image| image.preference.clone());
    (files, active)
}

fn copy_missing(source: &Path, destination: &Path) -> std::io::Result<()> {
    if destination.exists() {
        return Ok(());
    }
    let mut source = std::fs::File::open(source)?;
    let mut target = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => return Ok(()),
        Err(error) => return Err(error),
    };
    let result = std::io::copy(&mut source, &mut target).map(|_| ());
    drop(target);
    if result.is_err() {
        let _ = std::fs::remove_file(destination);
    }
    result
}

fn migrate(old: &Path, new: &Path, wallpapers: bool) -> std::io::Result<()> {
    let marker = new.join(".bsvi-migrated");
    if !old.is_dir() || marker.exists() {
        return Ok(());
    }
    std::fs::create_dir_all(new)?;
    for entry in std::fs::read_dir(old)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        let Some(text) = name.to_str() else { continue };
        let path = entry.path();
        let ext = path
            .extension()
            .and_then(|v| v.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let output = if wallpapers {
            match ext.as_str() {
                "jpg" | "jpeg" | "png" => new.join(&name),
                "cwvi-crop" => {
                    new.join(text.trim_end_matches(".cwvi-crop").to_owned() + ".bsvi-crop")
                }
                _ => continue,
            }
        } else {
            if !matches!(
                text,
                "wallpaper.txt"
                    | "wallpaper-jason.txt"
                    | "wallpaper-lucia.txt"
                    | "wallpapers-enabled.txt"
            ) {
                continue;
            }
            new.join(&name)
        };
        copy_missing(&path, &output)?;
    }
    std::fs::write(marker, b"1")
}

pub fn set_directory(dll: &Path) {
    if let Some(parent) = dll.parent() {
        let root = parent.join("BSVI");
        let folder = root.join("Wallpapers");
        if let Err(error) = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(&folder)?;
            migrate(&parent.join("CWVI").join("Wallpapers"), &folder, true)?;
            let icon = root.join("bsvi.png");
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(icon)
            {
                Ok(mut file) => {
                    use std::io::Write;
                    file.write_all(include_bytes!("../assets/icons/bsvi.png"))?;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
            Ok(())
        })() {
            crate::append_log(
                &crate::log_path(dll),
                &format!("BSVI: wallpaper migration or asset setup failed ({error})"),
            );
        }
        let _ = DIRECTORY.set(folder);
    }
}

pub fn load(default_log_path: &Path) {
    let path = if let Some(parent) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        let new = parent.join("BetterSettings");
        if let Err(error) = migrate(&parent.join("Custom Wallpapers VI"), &new, false) {
            log_event(&format!("BSVI: preference migration failed ({error})"));
        }
        new.join("wallpaper.txt")
    } else {
        let path = default_log_path.with_file_name("bsvi-wallpaper.txt");
        let old = default_log_path.with_file_name("cwvi-wallpaper.txt");
        if old.is_file() {
            let _ = copy_missing(&old, &path);
        }
        path
    };
    let enabled = std::fs::read_to_string(path.with_file_name("wallpapers-enabled.txt"))
        .map(|s| s.trim() != "off")
        .unwrap_or(true);
    let _ = PATH.set(path.clone());
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = State {
        profiles: [None, None],
        rotated: [None, None],
        rotation_request: [0; 2],
        rotation_ready: [false; 2],
        protagonist: None,
        settings: [Protagonist::Jason, Protagonist::Lucia].map(|person| {
            let fallback = Settings {
                enabled,
                blur: 0,
                rotation: Rotation::Off,
                ..Settings::DEFAULT
            };
            std::fs::read_to_string(path.with_file_name(settings_name(person)))
                .map(|data| Settings::parse(&data, fallback))
                .unwrap_or(fallback)
        }),
        files: Vec::new(),
        gallery_views: [None, None, None],
        favorites: std::fs::read_to_string(path.with_file_name("wallpaper-favorites.txt"))
            .map(|data| data.lines().map(str::to_owned).collect())
            .unwrap_or_default(),
    };
    refresh();
    let (files, _) = snapshot();
    let legacy = std::fs::read_to_string(&path).unwrap_or_default();
    let mut profiles: [Option<Arc<Wallpaper>>; 2] = [None, None];
    for person in [Protagonist::Jason, Protagonist::Lucia] {
        let saved = std::fs::read_to_string(path.with_file_name(person.filename()))
            .unwrap_or_else(|_| legacy.clone());
        let mut lines = saved.lines();
        let Some(preference) = lines.next() else {
            continue;
        };
        let crop = lines.next().and_then(parse_crop).unwrap_or_default();
        if let Some(item) = files.iter().find(|item| item.preference == preference) {
            let prior = profiles.iter().flatten().find(|previous| {
                previous.preference == preference && previous.crop.unwrap_or_default() == crop
            });
            profiles[person.index()] = if let Some(prior) = prior {
                Some(prior.clone())
            } else if item.crop.unwrap_or_default() == crop {
                Some(item.clone())
            } else {
                Some(cropped_item(item, crop))
            };
        }
    }
    for profile in profiles.iter().flatten() {
        if let Err(error) = profile.base_pixels(ImageQuality::Standard) {
            log_event(&format!(
                "BSVI: saved wallpaper could not be loaded ({error})"
            ));
        }
    }
    STATE.lock().unwrap_or_else(|e| e.into_inner()).profiles = profiles;
}

pub fn request_refresh() {
    SCAN.store(true, Ordering::Release);
}

pub fn take_refresh_request() -> bool {
    SCAN.swap(false, Ordering::AcqRel)
}
pub fn refresh_catalog() {
    refresh();
}

fn refresh() {
    let Some(directory) = DIRECTORY.get() else {
        return;
    };
    if let Err(error) = std::fs::create_dir_all(directory) {
        log_event(&format!("BSVI: wallpaper folder unavailable ({error})"));
        return;
    }
    let (old, _) = snapshot();
    let Ok(mut files) = catalog(directory, &old) else {
        return;
    };
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    sort_gallery(&mut files, &state.favorites);
    for profile in state.profiles.iter_mut().flatten() {
        if let Some(item) = files
            .iter()
            .find(|item| item.preference == profile.preference)
            && item.stamp != profile.stamp
        {
            *profile = if item.crop.unwrap_or_default() == profile.crop.unwrap_or_default() {
                item.clone()
            } else {
                cropped_item(item, profile.crop.unwrap_or_default())
            };
        }
    }
    for rotated in &mut state.rotated {
        if let Some(old) = rotated {
            *rotated = files.iter().find(|item| item.id == old.id).cloned();
        }
    }
    state.files = files;
    state.gallery_views = [None, None, None];
}

fn catalog(directory: &Path, old: &[Arc<Wallpaper>]) -> std::io::Result<Vec<Arc<Wallpaper>>> {
    let entries = std::fs::read_dir(directory)?;
    let paths: Vec<_> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            if !entry.file_type().ok()?.is_file() {
                return None;
            }
            let path = entry.path();
            matches!(
                path.extension()?.to_str()?.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp"
            )
            .then_some(path)
        })
        .collect();
    let old: std::collections::HashMap<_, _> = old
        .iter()
        .map(|item| (item.preference.as_str(), item))
        .collect();
    let mut files = Vec::new();
    for path in paths {
        let Some(filename) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Ok(metadata) = path.metadata() else {
            continue;
        };
        if metadata.len() > 32 * 1024 * 1024 {
            log_event(&format!("BSVI: skipped {filename} (over 32 MiB)"));
            continue;
        }
        let preference = format!("file:{filename}");
        let stamp = metadata
            .modified()
            .ok()
            .map(|modified| (metadata.len(), modified));
        let crop = read_crop(&path);
        if let Some(existing) = old
            .get(preference.as_str())
            .filter(|item| item.stamp == stamp && item.crop == crop)
        {
            files.push((*existing).clone());
        } else {
            files.push(Arc::new(Wallpaper::new(path, preference, stamp, crop)));
        }
    }
    Ok(files)
}

fn sort_gallery(files: &mut [Arc<Wallpaper>], favorites: &[String]) {
    files.sort_by_cached_key(|item| {
        (
            !favorites.contains(&item.preference),
            item.preference.to_lowercase(),
        )
    });
}

pub fn snapshot() -> (Vec<Arc<Wallpaper>>, Option<String>) {
    let state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    (
        state.files.clone(),
        state
            .protagonist
            .and_then(|person| active_wallpaper(&state, person.index()))
            .map(|image| image.preference.clone()),
    )
}

fn active_wallpaper(state: &State, index: usize) -> Option<&Arc<Wallpaper>> {
    if state.settings[index].rotation != Rotation::Off {
        if let Some(item) = state.rotated[index].as_ref()
            && state
                .files
                .iter()
                .any(|file| file.preference == item.preference)
        {
            return Some(item);
        }
    }
    state.profiles[index].as_ref()
}

struct RotationJob {
    person: Protagonist,
    request: usize,
    choices: Vec<Arc<Wallpaper>>,
}

static ROTATION_WORKER: OnceLock<Option<std::sync::mpsc::Sender<RotationJob>>> = OnceLock::new();

pub fn rotate_on_open() {
    let job = {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(person) = state.protagonist else {
            return;
        };
        let index = person.index();
        let settings = state.settings[index];
        if !settings.enabled || settings.rotation == Rotation::Off {
            return;
        }
        let mut choices: Vec<_> = state
            .files
            .iter()
            .filter(|item| settings.rotation.includes(item, &state.favorites))
            .cloned()
            .collect();
        if choices.len() > 1
            && let Some(active) = active_wallpaper(&state, index)
        {
            choices.retain(|item| item.preference != active.preference);
        }
        if choices.is_empty() {
            return;
        }
        state.rotation_request[index] += 1;
        RotationJob {
            person,
            request: state.rotation_request[index],
            choices,
        }
    };
    let worker = ROTATION_WORKER.get_or_init(|| {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("BSVI wallpaper rotation".into())
            .spawn(move || {
                while let Ok(job) = receiver.recv() {
                    prepare_rotation(job);
                }
            })
            .ok()?;
        Some(sender)
    });
    if let Some(sender) = worker {
        let _ = sender.send(job);
    }
}

fn prepare_rotation(mut job: RotationJob) {
    use std::{collections::hash_map::RandomState, hash::BuildHasher};
    let index = job.person.index();
    let random = RandomState::new();
    while !job.choices.is_empty() {
        let settings = {
            let state = STATE.lock().unwrap_or_else(|e| e.into_inner());
            let settings = state.settings[index];
            if state.rotation_request[index] != job.request
                || !settings.enabled
                || settings.rotation == Rotation::Off
            {
                return;
            }
            settings
        };
        let offset = random.hash_one(job.choices.len()) % job.choices.len() as u64;
        let item = job.choices.swap_remove(offset as usize);
        if item.pixels_for(settings.blur, settings.quality).is_err() {
            log_event(&format!("BSVI: skipped unreadable wallpaper {}", item.name));
            continue;
        }
        if settings.animation_fps != AnimationFps::Off {
            item.prepare_animation(settings.quality);
        }
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let now = state.settings[index];
        if state.rotation_request[index] != job.request
            || !now.enabled
            || now.rotation == Rotation::Off
        {
            return;
        }
        if state.files.iter().any(|file| file.id == item.id)
            && now.rotation.includes(&item, &state.favorites)
        {
            state.rotated[index] = Some(item);
            state.rotation_ready[index] = true;
            return;
        }
    }
}

pub fn take_rotation_ready() -> bool {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    state
        .protagonist
        .is_some_and(|person| std::mem::take(&mut state.rotation_ready[person.index()]))
}

pub fn is_favorite(item: &Wallpaper) -> bool {
    STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .favorites
        .contains(&item.preference)
}

fn save_favorites(favorites: &[String]) -> std::io::Result<()> {
    if let Some(path) = preference_path("wallpaper-favorites.txt") {
        write_preference(&path, &favorites.join("\n"))?;
    }
    Ok(())
}

pub fn toggle_favorite(item: &Wallpaper) -> std::io::Result<()> {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let mut next = state.favorites.clone();
    if let Some(index) = next.iter().position(|value| value == &item.preference) {
        next.remove(index);
    } else {
        next.push(item.preference.clone());
    }
    save_favorites(&next)?;
    sort_gallery(&mut state.files, &next);
    state.favorites = next;
    state.gallery_views = [None, None, None];
    Ok(())
}

pub fn delete(item: &Wallpaper) -> std::io::Result<()> {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let current = state.files.iter().any(|file| file.id == item.id);
    let metadata = std::fs::symlink_metadata(&item.source)?;
    if !current
        || !metadata.is_file()
        || metadata
            .modified()
            .ok()
            .map(|modified| (metadata.len(), modified))
            != item.stamp
    {
        return Err(std::io::Error::other(
            "wallpaper changed since it was opened",
        ));
    }
    std::fs::remove_file(&item.source)?;
    for person in [Protagonist::Jason, Protagonist::Lucia] {
        let i = person.index();
        let is_deleted = |value: &Arc<Wallpaper>| value.preference == item.preference;
        if state.rotated[i].as_ref().is_some_and(is_deleted) {
            state.rotated[i] = None;
            state.rotation_ready[i] = false;
        }
        if !state.profiles[i].as_ref().is_some_and(is_deleted) {
            continue;
        }
        state.profiles[i] = None;
        if let Some(path) = preference_path(person.filename())
            && let Err(error) = write_preference(&path, "")
        {
            log_event(&format!(
                "BSVI: could not clear wallpaper preference ({error})"
            ));
        }
    }
    state.files.retain(|file| file.id != item.id);
    state.gallery_views = [None, None, None];
    state.favorites.retain(|value| value != &item.preference);
    if let Err(error) = save_favorites(&state.favorites) {
        log_event(&format!("BSVI: could not save favorites ({error})"));
    }
    match std::fs::remove_file(crop_path(&item.source)) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => log_event(&format!("BSVI: could not remove crop data ({error})")),
    }
    Ok(())
}

pub fn selected() -> Option<Arc<Wallpaper>> {
    let state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let index = state.protagonist?.index();
    if !state.settings[index].enabled {
        return None;
    }
    let item = active_wallpaper(&state, index)?;
    state
        .files
        .iter()
        .any(|file| file.preference == item.preference)
        .then(|| item.clone())
}

pub fn is_selected(item: &Wallpaper, preference: Option<&str>) -> bool {
    preference == Some(item.preference.as_str())
        && selected().is_some_and(|applied| {
            applied.crop.unwrap_or_default() == item.crop.unwrap_or_default()
        })
}

pub fn applied(person: Protagonist, item: &Arc<Wallpaper>) {
    {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        state.profiles[person.index()] = Some(item.clone());
        state.rotated[person.index()] = None;
        state.rotation_request[person.index()] += 1;
        state.rotation_ready[person.index()] = false;
    }
    log_event(&format!(
        "BSVI: wallpaper saved for {} ({})",
        person.name(),
        item.name
    ));
    let Some(path) = PATH.get() else {
        return;
    };
    let crop = item.crop.unwrap_or_default();
    if let Err(error) = write_preference(
        &path.with_file_name(person.filename()),
        &format!("{}\n{} {} {}\n", item.preference, crop.x, crop.y, crop.zoom),
    ) {
        log_event(&format!("BSVI: wallpaper could not be saved ({error})"));
    }
}

pub fn import_directory() -> Result<&'static Path, &'static str> {
    DIRECTORY
        .get()
        .map(PathBuf::as_path)
        .ok_or("Wallpaper folder unavailable.")
}

pub fn imported_index(files: &[Arc<Wallpaper>], filename: &str) -> Option<usize> {
    files
        .iter()
        .position(|item| item.preference.strip_prefix("file:") == Some(filename))
}

fn crop_path(image: &Path) -> PathBuf {
    let mut path = image.as_os_str().to_os_string();
    path.push(".bsvi-crop");
    PathBuf::from(path)
}

fn read_crop(source: &Path) -> Option<Crop> {
    let data = std::fs::read_to_string(crop_path(source))
        .or_else(|error| {
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(error);
            }
            let mut legacy = source.as_os_str().to_owned();
            legacy.push(".cwvi-crop");
            std::fs::read_to_string(PathBuf::from(legacy))
        })
        .ok()?;
    parse_crop(&data)
}

fn parse_crop(data: &str) -> Option<Crop> {
    let mut values = data.split_whitespace().map(str::parse::<u16>);
    let (x, y, zoom) = (
        values.next()?.ok()?,
        values.next()?.ok()?,
        values.next()?.ok()?,
    );
    (x <= 1000 && y <= 1000 && (100..=300).contains(&zoom)).then_some(Crop { x, y, zoom })
}
pub fn editor_image(item: &Wallpaper) -> Result<Image, String> {
    crate::import_image::editor_image(&item.source)
}
fn cropped_item(item: &Wallpaper, crop: Crop) -> Arc<Wallpaper> {
    Arc::new(Wallpaper::new(
        item.source.clone(),
        item.preference.clone(),
        item.stamp,
        Some(crop),
    ))
}
pub fn save_crop(item: &Wallpaper, crop: Crop) -> Result<(), String> {
    let updated = cropped_item(item, crop);
    let path = crop_path(&item.source);
    let temp = path.with_extension("bsvi-crop.tmp");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(
        &temp,
        format!(
            "{} {} {}
",
            crop.x, crop.y, crop.zoom
        ),
    )
    .map_err(|e| e.to_string())?;
    std::fs::rename(&temp, &path).map_err(|e| e.to_string())?;
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(slot) = state.files.iter_mut().find(|old| old.id == item.id) {
        *slot = updated;
        state.gallery_views = [None, None, None];
    }
    Ok(())
}

impl Wallpaper {
    fn new(
        source: PathBuf,
        preference: String,
        stamp: Option<(u64, SystemTime)>,
        crop: Option<Crop>,
    ) -> Self {
        Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            name: source
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            animation_frames: crate::import_image::animation_frame_count(&source),
            source,
            preference,
            stamp,
            crop,
            textures: std::array::from_fn(|_| WallpaperTextures::default()),
        }
    }

    pub fn is_animated(&self) -> bool {
        self.animation_frames > 1
    }

    pub fn has_large_animation(&self, quality: ImageQuality) -> bool {
        let [width, height] = quality.gif_size().map(usize::from);
        // Decoded frames and retained native texture pixels can coexist in memory.
        self.animation_frames as usize * width * height * 4 * 2 > 32 * 1024 * 1024
    }

    pub fn textures(&self, quality: ImageQuality) -> &WallpaperTextures {
        &self.textures[quality as usize]
    }

    fn base_pixels(&self, quality: ImageQuality) -> Result<&[u8], &str> {
        let crop = self.crop.unwrap_or_default();
        let size = quality.still_size();
        self.textures(quality)
            .pixels
            .get_or_init(|| {
                if crate::import_image::is_gif(&self.source) {
                    let (pixels, _) =
                        crate::import_image::gif_first_frame(&self.source, crop, quality)?;
                    Ok(crate::import_image::resize_gif_frame(
                        &pixels,
                        quality.gif_size(),
                        size,
                    ))
                } else {
                    crate::import_image::decode_crop(&self.source, crop, size)
                        .map(|(pixels, _)| pixels)
                }
            })
            .as_deref()
            .map_err(String::as_str)
    }

    fn animation_key(&self, quality: ImageQuality) -> usize {
        self.id * ImageQuality::OPTIONS.len() + quality as usize
    }

    pub fn animation(&self, quality: ImageQuality) -> Option<Animation> {
        cached(&ANIMATION_CACHE, self.animation_key(quality)).flatten()
    }

    pub fn prepare_animation(&self, quality: ImageQuality) -> Option<Animation> {
        if !self.is_animated() {
            return None;
        }
        let key = self.animation_key(quality);
        if let Some(frames) = cached(&ANIMATION_CACHE, key) {
            return frames;
        }
        let frames = crate::import_image::animation_frames(
            &self.source,
            self.crop.unwrap_or_default(),
            quality,
        )
        .ok()
        .and_then(|frames| (frames.len() > 1).then(|| Arc::from(frames)));
        insert_cached(&ANIMATION_CACHE, key, frames.clone(), CACHED_ANIMATIONS);
        frames
    }

    pub fn thumbnail(&self) -> Option<Arc<Thumbnail>> {
        cached(&THUMBNAIL_CACHE, self.id).flatten()
    }

    pub fn needs_thumbnail(&self) -> bool {
        !THUMBNAIL_CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|(id, _)| *id == self.id)
    }

    pub fn prepare_thumbnail(&self) {
        let result = crate::import_image::thumbnail(&self.source, self.crop.unwrap_or_default())
            .map(|(pixels, warning)| Arc::new(Thumbnail { pixels, warning }));
        if let Err(error) = &result {
            log_event(&format!(
                "BSVI: thumbnail unavailable for {} ({error})",
                self.name
            ));
        }
        insert_cached(&THUMBNAIL_CACHE, self.id, result.ok(), THUMBNAILS);
    }

    pub fn pixels_for(&self, blur: u8, quality: ImageQuality) -> Result<&[u8], &'static str> {
        let pixels = self
            .base_pixels(quality)
            .map_err(|_| "wallpaper could not be decoded")?;
        let step = usize::from(normalize_blur(blur) / BLUR_STEP);
        if step == 0 {
            return Ok(pixels);
        }
        let [width, height] = quality.still_size().map(usize::from);
        let radius = (step * (width / 256) * 12).div_ceil(BLUR_LEVELS);
        Ok(self.textures(quality).blurred[step - 1]
            .pixels
            .get_or_init(|| blur_image(pixels, width, height, radius)))
    }
}

fn cached<T: ?Sized>(cache: &GalleryCache<T>, id: usize) -> Option<Option<Arc<T>>> {
    let mut cache = cache.lock().unwrap_or_else(|error| error.into_inner());
    let index = cache.iter().position(|(key, _)| *key == id)?;
    let entry = cache.remove(index)?;
    let value = entry.1.clone();
    cache.push_back(entry);
    Some(value)
}

fn insert_cached<T: ?Sized>(
    cache: &GalleryCache<T>,
    id: usize,
    value: Option<Arc<T>>,
    limit: usize,
) {
    let mut cache = cache.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(index) = cache.iter().position(|(key, _)| *key == id) {
        cache.remove(index);
    } else if cache.len() == limit {
        cache.pop_front();
    }
    cache.push_back((id, value));
}

pub(crate) fn blur_image(source: &[u8], width: usize, height: usize, radius: usize) -> Box<[u8]> {
    // Three separable box passes approximate a Gaussian; full strength uses a 12 px radius.
    fn pass(
        src: &[u8],
        dst: &mut [u8],
        width: usize,
        height: usize,
        horizontal: bool,
        radius: usize,
    ) {
        let diameter = (radius * 2 + 1) as u32;
        let (lines, length, stride, line_stride) = if horizontal {
            (height, width, 4, width * 4)
        } else {
            (width, height, width * 4, 4)
        };
        for line in 0..lines {
            let base = line * line_stride;
            let index = |i: usize| base + i * stride;
            let mut sum = [0u32; 3];
            for i in 0..=radius * 2 {
                let p = index(i.saturating_sub(radius).min(length - 1));
                for c in 0..3 {
                    sum[c] += u32::from(src[p + c]);
                }
            }
            for i in 0..length {
                let p = index(i);
                let leaving = index(i.saturating_sub(radius));
                let entering = index((i + radius + 1).min(length - 1));
                for c in 0..3 {
                    dst[p + c] = ((sum[c] + diameter / 2) / diameter) as u8;
                    sum[c] = sum[c] + u32::from(src[entering + c]) - u32::from(src[leaving + c]);
                }
                dst[p + 3] = 255;
            }
        }
    }
    let mut current = source.to_vec();
    let mut scratch = vec![0; source.len()];
    for _ in 0..3 {
        pass(&current, &mut scratch, width, height, true, radius);
        pass(&scratch, &mut current, width, height, false, radius);
    }
    current.into_boxed_slice()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animation_fps_migrates_legacy_toggle_and_prefers_the_new_setting() {
        let parse = |text| Settings::parse(text, Settings::DEFAULT);
        assert_eq!(parse("").animation_fps, AnimationFps::Fps15);
        assert_eq!(parse("animate_gifs=off").animation_fps, AnimationFps::Off);
        let saved = parse("animation_fps=25\nanimate_gifs=off\nquality=high");
        assert_eq!(saved.animation_fps, AnimationFps::Fps25);
        assert_eq!(saved.quality, ImageQuality::High);
        assert_eq!(
            parse("animation_fps=99\nanimate_gifs=off").animation_fps,
            AnimationFps::Off
        );
        assert_eq!(AnimationFps::Off.interval(), None);
        assert_eq!(
            AnimationFps::Fps25.interval(),
            Some(std::time::Duration::from_millis(40))
        );
    }

    #[test]
    fn live_rotation_and_memory_warning_use_playable_frames() {
        let mut wallpaper = Wallpaper::new("still.webp".into(), "still.webp".into(), None, None);
        let settings = Settings::parse("rotation=animated", Settings::DEFAULT);
        assert_eq!(settings.rotation, Rotation::Animated);
        assert!(!settings.rotation.includes(&wallpaper, &[]));

        wallpaper.animation_frames = 32;
        assert!(settings.rotation.includes(&wallpaper, &[]));
        assert!(!wallpaper.has_large_animation(ImageQuality::High));

        wallpaper.animation_frames = 33;
        assert!(wallpaper.has_large_animation(ImageQuality::High));
        assert!(!wallpaper.has_large_animation(ImageQuality::Standard));
    }

    #[test]
    fn large_gallery_indexes_all_files_and_opens_past_the_old_session_limit() {
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("bsvi-gallery-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let png = include_bytes!("../assets/icons/bsvi.png");
        for index in 0..220 {
            std::fs::write(directory.join(format!("wallpaper-{index:03}.png")), png).unwrap();
        }
        let gif = [
            71, 73, 70, 56, 57, 97, 1, 0, 1, 0, 128, 0, 0, 255, 0, 0, 0, 0, 255, 44, 0, 0, 0, 0, 1,
            0, 1, 0, 0, 2, 2, 68, 1, 0, 44, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 76, 1, 0, 59,
        ];
        for index in 0..12 {
            std::fs::write(directory.join(format!("animated-{index:02}.gif")), gif).unwrap();
        }
        for (name, bytes) in [
            (
                "still.webp",
                include_bytes!("../tests/fixtures/still.webp").as_slice(),
            ),
            (
                "animated.webp",
                include_bytes!("../tests/fixtures/animated.webp").as_slice(),
            ),
        ] {
            std::fs::write(directory.join(name), bytes).unwrap();
        }
        let mut files = catalog(&directory, &[]).unwrap();
        assert_eq!(files.len(), 234);
        assert!(
            files
                .iter()
                .all(|item| item.textures(ImageQuality::Standard).pixels.get().is_none())
        );
        let favorites = vec!["file:wallpaper-219.png".to_owned()];
        sort_gallery(&mut files, &favorites);
        assert_eq!(files[0].preference, favorites[0]);
        assert_eq!(
            files
                .iter()
                .filter(|file| Filter::Favorites.matches(file, &favorites))
                .count(),
            1
        );
        assert_eq!(
            files
                .iter()
                .filter(|file| Filter::Animated.matches(file, &favorites))
                .count(),
            13
        );

        for item in files.iter().filter(|item| !item.is_animated()).take(72) {
            item.prepare_thumbnail();
            assert_eq!(
                item.thumbnail().unwrap().pixels.len(),
                THUMB_WIDTH * THUMB_HEIGHT * 4
            );
            assert!(item.textures(ImageQuality::Standard).pixels.get().is_none());
            assert_eq!(
                item.pixels_for(0, ImageQuality::Standard).unwrap().len(),
                256 * 512 * 4
            );
        }
        assert_eq!(
            files[0].pixels_for(0, ImageQuality::High).unwrap().len(),
            512 * 1024 * 4
        );
        assert_eq!(
            files[0].pixels_for(10, ImageQuality::High).unwrap().len(),
            512 * 1024 * 4
        );
        assert!(files[0].needs_thumbnail());
        let animated = files
            .iter()
            .find(|item| item.source.ends_with("animated-00.gif"))
            .unwrap();
        animated.prepare_thumbnail();
        assert!(animated.thumbnail().is_some());
        assert!(animated.animation(ImageQuality::Standard).is_none());
        let frames = animated.prepare_animation(ImageQuality::Standard).unwrap();
        assert_eq!(frames.len(), 2);
        assert_ne!(frames[0].0, frames[1].0);
        assert_eq!(frames[0].0.len(), 128 * 256 * 4);
        let high = animated.prepare_animation(ImageQuality::High).unwrap();
        assert_eq!(high[0].0.len(), 256 * 512 * 4);
        assert_eq!(high[0].1, frames[0].1);
        assert!(Arc::ptr_eq(
            &frames,
            &animated.animation(ImageQuality::Standard).unwrap()
        ));

        let webp = files
            .iter()
            .find(|item| item.source.ends_with("animated.webp"))
            .unwrap();
        webp.prepare_thumbnail();
        assert_eq!(&webp.thumbnail().unwrap().pixels[..4], &[255, 0, 0, 255]);
        let frames = webp.prepare_animation(ImageQuality::High).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].0.len(), 256 * 512 * 4);
        assert_eq!(&frames[1].0[..4], &[0, 0, 255, 255]);
        assert_eq!((frames[0].1, frames[1].1), (80, 120));
        assert_eq!(crate::import_image::gif_frame_at(&frames, 200), 0);
        let still = files
            .iter()
            .find(|item| item.source.ends_with("still.webp"))
            .unwrap();
        assert!(!still.is_animated());
        assert_eq!(
            &still.pixels_for(0, ImageQuality::High).unwrap()[..4],
            &[255, 0, 0, 255]
        );

        let selected = &files[0];
        std::fs::write(crop_path(&selected.source), "700 500 150").unwrap();
        let rescanned = catalog(&directory, &files).unwrap();
        let rescanned = rescanned
            .iter()
            .find(|item| item.preference == selected.preference)
            .unwrap();
        assert_eq!(
            rescanned.crop,
            Some(Crop {
                x: 700,
                y: 500,
                zoom: 150
            })
        );
        assert_ne!(rescanned.id, selected.id);

        for item in files {
            std::fs::remove_file(&item.source).unwrap();
        }
        std::fs::remove_file(directory.join("wallpaper-219.png.bsvi-crop")).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }
}
