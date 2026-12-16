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

pub const WIDTH: usize = 256;
pub const HEIGHT: usize = 512;
const MAX_FILES: usize = 32;
const MAX_IMPORTS_PER_SESSION: usize = 64;
static NEXT_ID: AtomicUsize = AtomicUsize::new(4);
static DIRECTORY: OnceLock<PathBuf> = OnceLock::new();
static PATH: OnceLock<PathBuf> = OnceLock::new();
static STATE: Mutex<State> = Mutex::new(State {
    files: Vec::new(),
    favorites: Vec::new(),
    profiles: [None, None],
    rotated: [None, None],
    protagonist: None,
    settings: [Settings::DEFAULT; 2],
});
static SCAN: AtomicBool = AtomicBool::new(false);

struct State {
    files: Vec<Arc<Wallpaper>>,
    favorites: Vec<String>,
    profiles: [Option<Arc<Wallpaper>>; 2],
    rotated: [Option<Arc<Wallpaper>>; 2],
    protagonist: Option<Protagonist>,
    settings: [Settings; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub enabled: bool,
    pub blur: u8,
    pub rotation: Rotation,
    pub animate_gifs: bool,
}
impl Settings {
    const DEFAULT: Self = Self {
        enabled: true,
        blur: 0,
        rotation: Rotation::Off,
        animate_gifs: true,
    };
    fn parse(data: &str, fallback: Self) -> Self {
        let mut settings = fallback;
        for line in data.lines() {
            match line.trim() {
                "wallpapers=on" => settings.enabled = true,
                "wallpapers=off" => settings.enabled = false,
                "blur=on" => settings.blur = 100,
                "blur=off" => settings.blur = 0,
                "rotation=on" => settings.rotation = Rotation::All,
                "rotation=off" => settings.rotation = Rotation::Off,
                "rotation=favorites" => settings.rotation = Rotation::Favorites,
                "animate_gifs=on" => settings.animate_gifs = true,
                "animate_gifs=off" => settings.animate_gifs = false,
                line => {
                    if let Some(value) = line
                        .strip_prefix("blur=")
                        .and_then(|value| value.parse::<u8>().ok())
                    {
                        settings.blur = normalize_blur(value);
                    }
                }
            }
        }
        settings
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation {
    Off,
    All,
    Favorites,
}
impl Rotation {
    pub const OPTIONS: [Self; 3] = [Self::Off, Self::All, Self::Favorites];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Disabled",
            Self::All => "All wallpapers",
            Self::Favorites => "Favorites only",
        }
    }
}

#[derive(Clone, Copy)]
pub enum Setting {
    Wallpapers,
    Blur(u8),
    Rotation(Rotation),
    AnimateGifs,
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
    let mut next = state.settings[person.index()];
    match setting {
        Setting::Wallpapers => next.enabled = !next.enabled,
        Setting::Blur(value) => next.blur = normalize_blur(value),
        Setting::Rotation(mode) => next.rotation = mode,
        Setting::AnimateGifs => next.animate_gifs = !next.animate_gifs,
    }
    if let Some(path) = PATH.get() {
        write_preference(
            &path.with_file_name(settings_name(person)),
            &format!(
                "wallpapers={}\nblur={}\nrotation={}\nanimate_gifs={}\n",
                if next.enabled { "on" } else { "off" },
                next.blur,
                match next.rotation {
                    Rotation::Off => "off",
                    Rotation::All => "on",
                    Rotation::Favorites => "favorites",
                },
                if next.animate_gifs { "on" } else { "off" }
            ),
        )?;
    }
    if next.rotation == Rotation::Off {
        state.rotated[person.index()] = None;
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

pub struct Wallpaper {
    pub id: usize,
    pub name: String,
    pub warning: bool,
    pub pixels: Box<[u8]>,
    pub animation: Vec<crate::import_image::GifFrame>,
    preference: String,
    stamp: Option<(u64, SystemTime)>,
    source: PathBuf,
    pub crop: Option<Crop>,
    pub ready: AtomicBool,
    pub attempted: AtomicBool,
    pub blurred: [BlurredTexture; BLUR_LEVELS],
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
        protagonist: None,
        settings: [Protagonist::Jason, Protagonist::Lucia].map(|person| {
            let fallback = Settings {
                enabled,
                blur: 0,
                rotation: Rotation::Off,
                animate_gifs: true,
            };
            std::fs::read_to_string(path.with_file_name(settings_name(person)))
                .map(|data| Settings::parse(&data, fallback))
                .unwrap_or(fallback)
        }),
        files: Vec::new(),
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
                cropped_item(item, crop).ok()
            };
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
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let mut paths: Vec<_> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            if !entry.file_type().ok()?.is_file() {
                return None;
            }
            let path = entry.path();
            matches!(
                path.extension()?.to_str()?.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif"
            )
            .then_some(path)
        })
        .collect();
    let favorites = STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .favorites
        .clone();
    paths.sort_by_cached_key(|path| {
        let filename = path.file_name().unwrap_or_default().to_string_lossy();
        (
            !favorites.contains(&format!("file:{filename}")),
            filename.to_lowercase(),
        )
    });
    let (old, _) = snapshot();
    if let Some(path) = PATH.get() {
        let preferences: Vec<_> = [
            path.clone(),
            path.with_file_name("wallpaper-jason.txt"),
            path.with_file_name("wallpaper-lucia.txt"),
        ]
        .into_iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .filter_map(|text| {
            text.lines()
                .next()?
                .strip_prefix("file:")
                .map(str::to_owned)
        })
        .collect();
        paths.sort_by_key(|path| {
            !path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| preferences.iter().any(|value| value == name))
        });
    }
    if paths.len() > MAX_FILES {
        log_event("BSVI: only 32 imported wallpapers are shown");
    }
    let mut files = Vec::new();
    for path in paths {
        if files.len() == MAX_FILES {
            break;
        }
        let Some(filename) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let preference = format!("file:{filename}");
        let Ok(metadata) = path.metadata() else {
            continue;
        };
        if metadata.len() > 32 * 1024 * 1024 {
            log_event(&format!("BSVI: skipped {filename} (over 32 MiB)"));
            continue;
        }
        let stamp = metadata
            .modified()
            .ok()
            .map(|modified| (metadata.len(), modified));
        if let Some(existing) = old
            .iter()
            .find(|item| item.preference == preference && stamp.is_some() && item.stamp == stamp)
        {
            files.push(existing.clone());
            continue;
        }
        let id = NEXT_ID.load(Ordering::Relaxed);
        if id >= MAX_IMPORTS_PER_SESSION + 4 {
            log_event("BSVI: restart the game to load additional new or edited files");
            continue;
        }
        let source = path.clone();
        let crop = read_crop(&source);
        match load_wallpaper(&path, crop.unwrap_or_default()) {
            Ok((pixels, warning, animation)) => {
                NEXT_ID.fetch_add(1, Ordering::Relaxed);
                files.push(Arc::new(Wallpaper {
                    id,
                    name: path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    warning,
                    pixels,
                    animation,
                    preference,
                    stamp,
                    source,
                    crop,
                    ready: AtomicBool::new(false),
                    attempted: AtomicBool::new(false),
                    blurred: std::array::from_fn(|_| BlurredTexture::default()),
                }));
            }
            Err(error) => log_event(&format!("BSVI: skipped {filename} ({error})")),
        }
    }
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    sort_gallery(&mut files, &state.favorites);
    state.files = files;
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

pub fn rotate_on_open() {
    use std::{collections::hash_map::RandomState, hash::BuildHasher};
    static DRAW: AtomicUsize = AtomicUsize::new(0);
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(person) = state.protagonist else {
        return;
    };
    let index = person.index();
    if !state.settings[index].enabled
        || state.settings[index].rotation == Rotation::Off
        || state.files.is_empty()
    {
        return;
    }
    let mut eligible: Vec<_> = state
        .files
        .iter()
        .filter(|item| {
            state.settings[index].rotation == Rotation::All
                || state.favorites.contains(&item.preference)
        })
        .collect();
    if eligible.is_empty() {
        return;
    }
    if eligible.len() > 1
        && let Some(active) = active_wallpaper(&state, index)
    {
        eligible.retain(|item| item.preference != active.preference);
    }
    let random = RandomState::new().hash_one(DRAW.fetch_add(1, Ordering::Relaxed));
    state.rotated[index] = Some(eligible[(random % eligible.len() as u64) as usize].clone());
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
            state.profiles[i] = None;
        } else if state.profiles[i].as_ref().is_some_and(is_deleted) {
            state.profiles[i] = None;
        } else {
            continue;
        }
        if let Some(path) = preference_path(person.filename())
            && let Err(error) = write_preference(&path, "")
        {
            log_event(&format!(
                "BSVI: could not clear wallpaper preference ({error})"
            ));
        }
    }
    state.files.retain(|file| file.id != item.id);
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
    let state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if state.files.len() >= MAX_FILES {
        return Err("Gallery full. Remove an imported image.");
    }
    if NEXT_ID.load(Ordering::Acquire) >= MAX_IMPORTS_PER_SESSION + 4 {
        return Err("Restart BSVI to import more images.");
    }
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
fn load_wallpaper(
    path: &Path,
    crop: Crop,
) -> Result<(Box<[u8]>, bool, Vec<crate::import_image::GifFrame>), String> {
    if !crate::import_image::is_gif(path) {
        let (pixels, warning) = crate::import_image::decode_crop(path, crop)?;
        return Ok((pixels, warning, Vec::new()));
    }
    let (frames, warning) = crate::import_image::gif_frames(path, crop)?;
    let first = &frames[0].0;
    let mut pixels = Vec::with_capacity(WIDTH * HEIGHT * 4);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let offset = ((y / 2) * crate::import_image::GIF_WIDTH + x / 2) * 4;
            pixels.extend_from_slice(&first[offset..offset + 4]);
        }
    }
    Ok((pixels.into_boxed_slice(), warning, frames))
}

fn cropped_item(item: &Wallpaper, crop: Crop) -> Result<Arc<Wallpaper>, String> {
    let id = NEXT_ID.load(Ordering::Relaxed);
    if id >= MAX_IMPORTS_PER_SESSION + 4 {
        return Err("Restart to edit more images.".into());
    }
    let (pixels, _, animation) = load_wallpaper(&item.source, crop)?;
    NEXT_ID.fetch_add(1, Ordering::Relaxed);
    Ok(Arc::new(Wallpaper {
        id,
        name: item.name.clone(),
        warning: item.warning,
        pixels,
        animation,
        preference: item.preference.clone(),
        stamp: item.stamp,
        source: item.source.clone(),
        crop: Some(crop),
        ready: AtomicBool::new(false),
        attempted: AtomicBool::new(false),
        blurred: std::array::from_fn(|_| BlurredTexture::default()),
    }))
}
pub fn save_crop(item: &Wallpaper, crop: Crop) -> Result<(), String> {
    let updated = cropped_item(item, crop)?;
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
    }
    Ok(())
}

impl Wallpaper {
    pub fn pixels_for(&self, blur: u8) -> &[u8] {
        let step = usize::from(normalize_blur(blur) / BLUR_STEP);
        if step == 0 {
            return &self.pixels;
        }
        // Keep the slider's maximum softer: at 50% this gives a 6 px radius.
        self.blurred[step - 1].pixels.get_or_init(|| {
            blur_image(
                &self.pixels,
                WIDTH,
                HEIGHT,
                (step * 12).div_ceil(BLUR_LEVELS),
            )
        })
    }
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
