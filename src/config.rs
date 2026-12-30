use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs, io,
    path::{Path, PathBuf},
    sync::Mutex,
};

use crate::{
    import_image::Crop,
    integration::observer::log_event,
    wallpaper::{AnimationFps, ImageQuality, Protagonist, Rotation, Settings, normalize_blur, parse_crop},
};

pub const DEFAULT_PREVIEW_VOLUME: u8 = 40;

const CONFIG_FILENAME: &str = "settings.ini";
const LEGACY_FILES: &[&str] = &[
    ".bsvi-migrated",
    "gallery-filter.txt",
    "game-dir.txt",
    "language.txt",
    "phone-access.txt",
    "ringtone-jason.txt",
    "ringtone-lucia.txt",
    "ringtone-preview-volume.txt",
    "settings-jason.txt",
    "settings-lucia.txt",
    "update-notice.txt",
    "wallpaper.txt",
    "wallpaper-favorites.txt",
    "wallpaper-jason.txt",
    "wallpaper-lucia.txt",
    "wallpapers-enabled.txt",
];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RingtonePreference {
    #[default]
    Unset,
    Original,
    File(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileConfig {
    pub settings: Settings,
    pub wallpaper: Option<String>,
    pub wallpaper_crop: Crop,
    pub ringtone: RingtonePreference,
    pub ringtone_clips: BTreeMap<String, (u64, u64)>,
}

impl Default for ProfileConfig {
    fn default() -> Self {
        Self {
            settings: Settings::DEFAULT,
            wallpaper: None,
            wallpaper_crop: Crop::default(),
            ringtone: RingtonePreference::Unset,
            ringtone_clips: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub language: String,
    pub game_dir: Option<String>,
    pub ringtone_preview_volume: u8,
    pub gallery_filter: String,
    pub update_notice: Option<String>,
    pub favorites: Vec<String>,
    pub profiles: [ProfileConfig; 2],
}

impl Default for Config {
    fn default() -> Self {
        Self {
            language: "auto".to_owned(),
            game_dir: None,
            ringtone_preview_volume: DEFAULT_PREVIEW_VOLUME,
            gallery_filter: "all".to_owned(),
            update_notice: None,
            favorites: Vec::new(),
            profiles: [ProfileConfig::default(), ProfileConfig::default()],
        }
    }
}

struct Store {
    path: Option<PathBuf>,
    config: Config,
}

static STORE: Mutex<Store> = Mutex::new(Store {
    path: None,
    config: Config {
        language: String::new(),
        game_dir: None,
        ringtone_preview_volume: DEFAULT_PREVIEW_VOLUME,
        gallery_filter: String::new(),
        update_notice: None,
        favorites: Vec::new(),
        profiles: [
            ProfileConfig {
                settings: Settings::DEFAULT,
                wallpaper: None,
                wallpaper_crop: Crop {
                    x: 500,
                    y: 500,
                    zoom: 100,
                },
                ringtone: RingtonePreference::Unset,
                ringtone_clips: BTreeMap::new(),
            },
            ProfileConfig {
                settings: Settings::DEFAULT,
                wallpaper: None,
                wallpaper_crop: Crop {
                    x: 500,
                    y: 500,
                    zoom: 100,
                },
                ringtone: RingtonePreference::Unset,
                ringtone_clips: BTreeMap::new(),
            },
        ],
    },
});

fn resolve_config_path(default_log_path: &Path) -> (PathBuf, Option<PathBuf>) {
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        let dir = local.join("BetterSettings");
        let legacy_cwvi = local.join("Custom Wallpapers VI");
        (dir.join(CONFIG_FILENAME), Some(legacy_cwvi))
    } else {
        (default_log_path.with_file_name("bsvi-settings.ini"), None)
    }
}

fn write_atomic(path: &Path, contents: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("ini.tmp");
    fs::write(&temp, contents)?;
    if let Err(rename_err) = fs::rename(&temp, path) {
        let fallback = fs::write(path, contents);
        let _ = fs::remove_file(&temp);
        fallback.map_err(|_| rename_err)?;
    }
    Ok(())
}

pub fn init(default_log_path: &Path) {
    let (path, legacy_cwvi_dir) = resolve_config_path(default_log_path);
    let config = if path.is_file() {
        match fs::read_to_string(&path) {
            Ok(data) => parse_ini(&data),
            Err(error) => {
                log_event(&format!(
                    "BSVI: could not read {} ({error}); using defaults",
                    path.display()
                ));
                Config::default()
            }
        }
    } else {
        let config_dir = path.parent().unwrap_or_else(|| Path::new("."));
        let (migrated, found_legacy) =
            migrate_legacy_files(config_dir, legacy_cwvi_dir.as_deref(), default_log_path);
        match write_atomic(&path, &format_ini(&migrated)) {
            Ok(()) => {
                if found_legacy > 0 {
                    let removed = remove_legacy_files(config_dir);
                    log_event(&format!(
                        "BSVI: migrated {found_legacy} legacy settings files into {} (cleaned up {removed} files)",
                        path.display()
                    ));
                } else {
                    log_event(&format!("BSVI: created unified settings file {}", path.display()));
                }
            }
            Err(error) => {
                log_event(&format!(
                    "BSVI: could not write unified settings file {} ({error})",
                    path.display()
                ));
            }
        }
        migrated
    };

    let mut store = STORE.lock().unwrap_or_else(|e| e.into_inner());
    store.path = Some(path);
    store.config = config;
}

pub fn read<R>(f: impl FnOnce(&Config) -> R) -> R {
    let store = STORE.lock().unwrap_or_else(|e| e.into_inner());
    f(&store.config)
}

pub fn update<R>(f: impl FnOnce(&mut Config) -> R) -> io::Result<R> {
    let mut store = STORE.lock().unwrap_or_else(|e| e.into_inner());
    let path = store
        .path
        .clone()
        .ok_or_else(|| io::Error::other("preferences unavailable"))?;
    let mut next = store.config.clone();
    let result = f(&mut next);
    write_atomic(&path, &format_ini(&next))?;
    store.config = next;
    Ok(result)
}

fn read_legacy_file(dir: &Path, name: &str, fallback_dir: Option<&Path>) -> Option<String> {
    fs::read_to_string(dir.join(name))
        .ok()
        .or_else(|| fallback_dir.and_then(|old| fs::read_to_string(old.join(name)).ok()))
}

fn parse_legacy_wallpaper_entry(raw: &str) -> (Option<String>, Crop) {
    let mut lines = raw.lines();
    let Some(first) = lines.next().map(str::trim).filter(|s| !s.is_empty()) else {
        return (None, Crop::default());
    };
    let crop = lines.next().and_then(parse_crop).unwrap_or_default();
    (Some(first.to_owned()), crop)
}

fn parse_legacy_ringtone_entry(raw: &str) -> (RingtonePreference, BTreeMap<String, (u64, u64)>) {
    let mut lines = raw.lines();
    let first = lines.next().map(str::trim).unwrap_or_default();
    let pref = if first.eq_ignore_ascii_case("original") {
        RingtonePreference::Original
    } else if let Some(name) = first.strip_prefix("file:").or_else(|| first.strip_prefix("file=")) {
        let name = name.trim();
        if name.is_empty() {
            RingtonePreference::Original
        } else {
            RingtonePreference::File(name.to_owned())
        }
    } else if first.is_empty() {
        RingtonePreference::Unset
    } else {
        RingtonePreference::Original
    };

    let mut clips = BTreeMap::new();
    for line in lines {
        let Some(record) = line.strip_prefix("clip=") else {
            continue;
        };
        let mut fields = record.splitn(3, ',');
        let (Some(start), Some(end), Some(name)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if let (Ok(start_ms), Ok(end_ms)) = (start.trim().parse::<u64>(), end.trim().parse::<u64>())
            && end_ms > start_ms
            && !name.is_empty()
        {
            clips.insert(name.to_owned(), (start_ms, end_ms));
        }
    }
    (pref, clips)
}

fn migrate_legacy_files(
    dir: &Path,
    legacy_cwvi: Option<&Path>,
    default_log_path: &Path,
) -> (Config, usize) {
    let mut cfg = Config::default();
    let mut found = 0usize;

    let cwvi = legacy_cwvi.filter(|old| old.is_dir() && !dir.join(".bsvi-migrated").exists());

    if let Some(raw) = read_legacy_file(dir, "language.txt", None) {
        found += 1;
        cfg.language = match raw.trim() {
            "pt-BR" => "pt-BR".to_owned(),
            "en" => "en".to_owned(),
            _ => "auto".to_owned(),
        };
    }

    if let Some(raw) = read_legacy_file(dir, "game-dir.txt", None) {
        found += 1;
        let trimmed = raw.trim().trim_matches('"');
        if !trimmed.is_empty() {
            cfg.game_dir = Some(trimmed.to_owned());
        }
    }

    if let Some(raw) = read_legacy_file(dir, "ringtone-preview-volume.txt", None) {
        found += 1;
        if let Ok(value) = raw.trim().parse::<u8>()
            && value <= 100
        {
            cfg.ringtone_preview_volume = value;
        }
    }

    if let Some(raw) = read_legacy_file(dir, "gallery-filter.txt", None) {
        found += 1;
        cfg.gallery_filter = match raw.trim() {
            "favorites" => "favorites".to_owned(),
            "gifs" | "animated" => "animated".to_owned(),
            _ => "all".to_owned(),
        };
    }

    if let Some(raw) = read_legacy_file(dir, "update-notice.txt", None) {
        found += 1;
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            cfg.update_notice = Some(trimmed.to_owned());
        }
    }

    if let Some(raw) = read_legacy_file(dir, "wallpaper-favorites.txt", None) {
        found += 1;
        for line in raw.lines() {
            let trimmed = line.trim();
            if !trimmed.is_empty() && !cfg.favorites.iter().any(|existing| existing == trimmed) {
                cfg.favorites.push(trimmed.to_owned());
            }
        }
    }

    let global_enabled = if let Some(raw) = read_legacy_file(dir, "wallpapers-enabled.txt", cwvi) {
        found += 1;
        raw.trim() != "off"
    } else {
        true
    };

    let legacy_wallpaper_raw = read_legacy_file(dir, "wallpaper.txt", cwvi).or_else(|| {
        fs::read_to_string(default_log_path.with_file_name("bsvi-wallpaper.txt"))
            .ok()
            .or_else(|| fs::read_to_string(default_log_path.with_file_name("cwvi-wallpaper.txt")).ok())
    });
    if legacy_wallpaper_raw.is_some() {
        found += 1;
    }

    for (person, settings_file, wallpaper_file, ringtone_file) in [
        (
            Protagonist::Jason,
            "settings-jason.txt",
            "wallpaper-jason.txt",
            "ringtone-jason.txt",
        ),
        (
            Protagonist::Lucia,
            "settings-lucia.txt",
            "wallpaper-lucia.txt",
            "ringtone-lucia.txt",
        ),
    ] {
        let profile = &mut cfg.profiles[person.index()];
        let fallback_settings = Settings {
            enabled: global_enabled,
            ..Settings::DEFAULT
        };
        profile.settings = if let Some(raw) = read_legacy_file(dir, settings_file, None) {
            found += 1;
            Settings::parse(&raw, fallback_settings)
        } else {
            fallback_settings
        };

        let wp_raw = if let Some(raw) = read_legacy_file(dir, wallpaper_file, cwvi) {
            found += 1;
            Some(raw)
        } else {
            legacy_wallpaper_raw.clone()
        };
        if let Some(raw) = wp_raw {
            let (wp, crop) = parse_legacy_wallpaper_entry(&raw);
            profile.wallpaper = wp;
            profile.wallpaper_crop = crop;
        }

        if let Some(raw) = read_legacy_file(dir, ringtone_file, None) {
            found += 1;
            let (pref, clips) = parse_legacy_ringtone_entry(&raw);
            profile.ringtone = pref;
            profile.ringtone_clips = clips;
        }
    }

    if dir.join("phone-access.txt").is_file() {
        found += 1;
    }
    if dir.join(".bsvi-migrated").is_file() {
        found += 1;
    }

    (cfg, found)
}

fn remove_legacy_files(dir: &Path) -> usize {
    let mut removed = 0usize;
    for name in LEGACY_FILES {
        let path = dir.join(name);
        if path.is_file() && fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

fn format_ini(cfg: &Config) -> String {
    let mut out = String::with_capacity(1024);
    out.push_str("# BetterSettings VI configuration\n\n");

    out.push_str("[general]\n");
    let language = if cfg.language.is_empty() {
        "auto"
    } else {
        cfg.language.as_str()
    };
    let gallery_filter = if cfg.gallery_filter.is_empty() {
        "all"
    } else {
        cfg.gallery_filter.as_str()
    };
    let _ = writeln!(out, "language = {language}");
    if let Some(game_dir) = cfg.game_dir.as_deref().filter(|s| !s.is_empty()) {
        let _ = writeln!(out, "game_dir = {game_dir}");
    }
    let _ = writeln!(out, "ringtone_preview_volume = {}", cfg.ringtone_preview_volume.min(100));
    let _ = writeln!(out, "gallery_filter = {gallery_filter}");
    if let Some(notice) = cfg.update_notice.as_deref().filter(|s| !s.is_empty()) {
        let _ = writeln!(out, "update_notice = {notice}");
    }

    if !cfg.favorites.is_empty() {
        out.push_str("\n[favorites]\n");
        for fav in &cfg.favorites {
            if !fav.is_empty() {
                let _ = writeln!(out, "item = {fav}");
            }
        }
    }

    for (section, person) in [("jason", Protagonist::Jason), ("lucia", Protagonist::Lucia)] {
        let profile = &cfg.profiles[person.index()];
        let s = profile.settings;
        let _ = writeln!(out, "\n[{section}]");
        let _ = writeln!(out, "wallpapers = {}", if s.enabled { "on" } else { "off" });
        let _ = writeln!(out, "blur = {}", normalize_blur(s.blur));
        let _ = writeln!(
            out,
            "rotation = {}",
            match s.rotation {
                Rotation::Off => "off",
                Rotation::All => "on",
                Rotation::Favorites => "favorites",
                Rotation::Animated => "animated",
            }
        );
        let _ = writeln!(out, "animation_fps = {}", s.animation_fps as u8);
        let _ = writeln!(
            out,
            "quality = {}",
            match s.quality {
                ImageQuality::Standard => "standard",
                ImageQuality::High => "high",
            }
        );
        if let Some(wp) = profile.wallpaper.as_deref().filter(|s| !s.is_empty()) {
            let _ = writeln!(out, "wallpaper = {wp}");
            let c = profile.wallpaper_crop;
            let _ = writeln!(out, "wallpaper_crop = {} {} {}", c.x, c.y, c.zoom);
        }
        match &profile.ringtone {
            RingtonePreference::Unset => {}
            RingtonePreference::Original => {
                out.push_str("ringtone = original\n");
            }
            RingtonePreference::File(name) => {
                let _ = writeln!(out, "ringtone = file:{name}");
            }
        }
    }

    for (section, person) in [
        ("clips.jason", Protagonist::Jason),
        ("clips.lucia", Protagonist::Lucia),
    ] {
        let clips = &cfg.profiles[person.index()].ringtone_clips;
        if clips.is_empty() {
            continue;
        }
        let _ = writeln!(out, "\n[{section}]");
        for (name, (start_ms, end_ms)) in clips {
            let _ = writeln!(out, "clip = {start_ms},{end_ms},{name}");
        }
    }

    out
}

fn parse_ini(data: &str) -> Config {
    let mut cfg = Config::default();
    let mut section = String::new();

    for raw_line in data.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('[')
            && let Some(name) = rest.strip_suffix(']')
        {
            section = name.trim().to_ascii_lowercase();
            continue;
        }
        let Some((raw_key, raw_value)) = line.split_once('=') else {
            continue;
        };
        let key = raw_key.trim().to_ascii_lowercase();
        let value = raw_value.strip_prefix(' ').unwrap_or(raw_value);
        let value_trimmed = value.trim();

        match section.as_str() {
            "general" => match key.as_str() {
                "language" => {
                    cfg.language = match value_trimmed {
                        "pt-BR" => "pt-BR".to_owned(),
                        "en" => "en".to_owned(),
                        _ => "auto".to_owned(),
                    };
                }
                "game_dir" => {
                    let cleaned = value_trimmed.trim_matches('"');
                    cfg.game_dir = (!cleaned.is_empty()).then(|| cleaned.to_owned());
                }
                "ringtone_preview_volume" => {
                    if let Ok(v) = value_trimmed.parse::<u8>()
                        && v <= 100
                    {
                        cfg.ringtone_preview_volume = v;
                    }
                }
                "gallery_filter" => {
                    cfg.gallery_filter = match value_trimmed {
                        "favorites" => "favorites".to_owned(),
                        "gifs" | "animated" => "animated".to_owned(),
                        _ => "all".to_owned(),
                    };
                }
                "update_notice" => {
                    cfg.update_notice =
                        (!value_trimmed.is_empty()).then(|| value_trimmed.to_owned());
                }
                _ => {}
            },
            "favorites" => {
                if key == "item"
                    && !value_trimmed.is_empty()
                    && !cfg.favorites.iter().any(|existing| existing == value_trimmed)
                {
                    cfg.favorites.push(value_trimmed.to_owned());
                }
            }
            "jason" | "lucia" => {
                let idx = if section == "jason" {
                    Protagonist::Jason.index()
                } else {
                    Protagonist::Lucia.index()
                };
                let profile = &mut cfg.profiles[idx];
                match key.as_str() {
                    "wallpapers" => match value_trimmed.to_ascii_lowercase().as_str() {
                        "on" | "true" | "1" => profile.settings.enabled = true,
                        "off" | "false" | "0" => profile.settings.enabled = false,
                        _ => {}
                    },
                    "blur" => match value_trimmed.to_ascii_lowercase().as_str() {
                        "on" => profile.settings.blur = 100,
                        "off" => profile.settings.blur = 0,
                        other => {
                            if let Ok(v) = other.parse::<u8>() {
                                profile.settings.blur = normalize_blur(v);
                            }
                        }
                    },
                    "rotation" => match value_trimmed.to_ascii_lowercase().as_str() {
                        "off" => profile.settings.rotation = Rotation::Off,
                        "on" | "all" => profile.settings.rotation = Rotation::All,
                        "favorites" => profile.settings.rotation = Rotation::Favorites,
                        "animated" | "live" => profile.settings.rotation = Rotation::Animated,
                        _ => {}
                    },
                    "animation_fps" => match value_trimmed.to_ascii_lowercase().as_str() {
                        "off" => profile.settings.animation_fps = AnimationFps::Off,
                        other => {
                            if let Ok(fps) = other.parse::<u8>()
                                && let Some(mode) = AnimationFps::OPTIONS
                                    .into_iter()
                                    .find(|mode| *mode as u8 == fps)
                            {
                                profile.settings.animation_fps = mode;
                            }
                        }
                    },
                    "quality" => match value_trimmed.to_ascii_lowercase().as_str() {
                        "standard" => profile.settings.quality = ImageQuality::Standard,
                        "high" => profile.settings.quality = ImageQuality::High,
                        _ => {}
                    },
                    "wallpaper" => {
                        profile.wallpaper =
                            (!value_trimmed.is_empty()).then(|| value_trimmed.to_owned());
                    }
                    "wallpaper_crop" => {
                        if let Some(crop) = parse_crop(value_trimmed) {
                            profile.wallpaper_crop = crop;
                        }
                    }
                    "ringtone" => {
                        profile.ringtone = if value_trimmed.is_empty() {
                            RingtonePreference::Unset
                        } else if value_trimmed.eq_ignore_ascii_case("original") {
                            RingtonePreference::Original
                        } else if let Some(name) = value_trimmed
                            .strip_prefix("file:")
                            .or_else(|| value_trimmed.strip_prefix("file="))
                        {
                            if name.is_empty() {
                                RingtonePreference::Original
                            } else {
                                RingtonePreference::File(name.to_owned())
                            }
                        } else {
                            RingtonePreference::File(value_trimmed.to_owned())
                        };
                    }
                    _ => {}
                }
            }
            "clips.jason" | "clips.lucia" => {
                if key == "clip" {
                    let idx = if section == "clips.jason" {
                        Protagonist::Jason.index()
                    } else {
                        Protagonist::Lucia.index()
                    };
                    let mut fields = value.splitn(3, ',');
                    if let (Some(start), Some(end), Some(name)) =
                        (fields.next(), fields.next(), fields.next())
                        && let (Ok(start_ms), Ok(end_ms)) =
                            (start.trim().parse::<u64>(), end.trim().parse::<u64>())
                        && end_ms > start_ms
                        && !name.is_empty()
                    {
                        cfg.profiles[idx]
                            .ringtone_clips
                            .insert(name.to_owned(), (start_ms, end_ms));
                    }
                }
            }
            _ => {}
        }
    }

    cfg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ini_roundtrip_preserves_all_fields() {
        let mut cfg = Config::default();
        cfg.language = "pt-BR".to_owned();
        cfg.game_dir = Some(r"D:\Games\GTA VI".to_owned());
        cfg.ringtone_preview_volume = 75;
        cfg.gallery_filter = "favorites".to_owned();
        cfg.update_notice = Some("seen:0.4.0".to_owned());
        cfg.favorites = vec![
            "file:lambo.png".to_owned(),
            "file:vice city = night.gif".to_owned(),
        ];

        cfg.profiles[Protagonist::Jason.index()] = ProfileConfig {
            settings: Settings {
                enabled: false,
                blur: 35,
                rotation: Rotation::Favorites,
                animation_fps: AnimationFps::Fps20,
                quality: ImageQuality::High,
            },
            wallpaper: Some("file:lambo.png".to_owned()),
            wallpaper_crop: Crop {
                x: 420,
                y: 510,
                zoom: 145,
            },
            ringtone: RingtonePreference::Original,
            ringtone_clips: BTreeMap::from([("Track, 01.mp3".to_owned(), (1200, 14500))]),
        };

        cfg.profiles[Protagonist::Lucia.index()] = ProfileConfig {
            settings: Settings {
                enabled: true,
                blur: 80,
                rotation: Rotation::Animated,
                animation_fps: AnimationFps::Off,
                quality: ImageQuality::Standard,
            },
            wallpaper: Some("file:vice city = night.gif".to_owned()),
            wallpaper_crop: Crop::default(),
            ringtone: RingtonePreference::File("Nightmare.mp3".to_owned()),
            ringtone_clips: BTreeMap::from([("Nightmare.mp3".to_owned(), (500, 9500))]),
        };

        let serialized = format_ini(&cfg);
        let parsed = parse_ini(&serialized);
        assert_eq!(parsed, cfg);
    }

    #[test]
    fn legacy_migration_imports_and_cleans_up_files() {
        let dir = std::env::temp_dir().join(format!("bsvi-cfg-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        fs::write(dir.join("language.txt"), "pt-BR").unwrap();
        fs::write(dir.join("game-dir.txt"), r"C:\GTA VI").unwrap();
        fs::write(dir.join("ringtone-preview-volume.txt"), "65").unwrap();
        fs::write(dir.join("gallery-filter.txt"), "animated").unwrap();
        fs::write(dir.join("update-notice.txt"), "seen:0.4.0").unwrap();
        fs::write(dir.join("wallpaper-favorites.txt"), "file:lambo.png\n").unwrap();
        fs::write(
            dir.join("settings-lucia.txt"),
            "wallpapers=on\nblur=40\nrotation=favorites\nanimation_fps=25\nquality=high\n",
        )
        .unwrap();
        fs::write(dir.join("wallpaper-lucia.txt"), "file:lambo.png\n400 600 120\n").unwrap();
        fs::write(
            dir.join("ringtone-lucia.txt"),
            "file=Nightmare.mp3\nclip=1000,12000,Nightmare.mp3\n",
        )
        .unwrap();
        fs::write(dir.join("phone-access.txt"), "1").unwrap();

        let (cfg, found) = migrate_legacy_files(&dir, None, &dir.join("bsvi.log"));
        assert!(found >= 10);
        assert_eq!(cfg.language, "pt-BR");
        assert_eq!(cfg.game_dir.as_deref(), Some(r"C:\GTA VI"));
        assert_eq!(cfg.ringtone_preview_volume, 65);
        assert_eq!(cfg.gallery_filter, "animated");
        assert_eq!(cfg.update_notice.as_deref(), Some("seen:0.4.0"));
        assert_eq!(cfg.favorites, vec!["file:lambo.png"]);
        let lucia = &cfg.profiles[Protagonist::Lucia.index()];
        assert_eq!(lucia.settings.blur, 40);
        assert_eq!(lucia.settings.rotation, Rotation::Favorites);
        assert_eq!(lucia.settings.animation_fps, AnimationFps::Fps25);
        assert_eq!(lucia.settings.quality, ImageQuality::High);
        assert_eq!(lucia.wallpaper.as_deref(), Some("file:lambo.png"));
        assert_eq!(
            lucia.wallpaper_crop,
            Crop {
                x: 400,
                y: 600,
                zoom: 120
            }
        );
        assert_eq!(
            lucia.ringtone,
            RingtonePreference::File("Nightmare.mp3".to_owned())
        );
        assert_eq!(
            lucia.ringtone_clips.get("Nightmare.mp3"),
            Some(&(1000, 12000))
        );

        let removed = remove_legacy_files(&dir);
        assert_eq!(removed, 10);
        assert!(!dir.join("language.txt").exists());
        assert!(!dir.join("phone-access.txt").exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
