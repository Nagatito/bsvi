use std::{
    fs,
    io::{self, BufRead, BufReader},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Mutex, OnceLock, mpsc},
    time::{Duration, Instant},
};

const HOST: &str = "https://github.com";
const RELEASES: &str = "/Nagatito/bsvi/releases/";

pub fn note_updated_startup(dll: &Path) {
    let Some(directory) = dll.parent().filter(|_| dll.is_absolute()) else {
        return;
    };
    let version = env!("BSVI_INSTALLED_VERSION");
    let seen = format!("seen:{version}");
    if crate::config::read(|cfg| cfg.update_notice.as_deref() == Some(seen.as_str())) {
        return;
    }
    // The backup also identifies an upgrade from v0.2.0, whose updater never wrote a receipt.
    if fs::read_dir(directory).is_ok_and(|entries| {
        entries.filter_map(Result::ok).any(|entry| {
            is_update_backup(&entry.file_name().to_string_lossy())
                && entry.file_type().is_ok_and(|kind| kind.is_file())
        })
    }) && let Err(error) = crate::config::update(|cfg| {
        cfg.update_notice = Some(version.to_owned());
    }) {
        crate::integration::observer::log_event(&format!(
            "BSVI: could not record update ({error})"
        ));
    }
}

pub fn take_updated_notice() -> bool {
    let version = env!("BSVI_INSTALLED_VERSION");
    if !crate::config::read(|cfg| cfg.update_notice.as_deref() == Some(version)) {
        return false;
    }
    if let Err(error) = crate::config::update(|cfg| {
        cfg.update_notice = Some(format!("seen:{version}"));
    }) {
        crate::integration::observer::log_event(&format!(
            "BSVI: could not acknowledge update ({error})"
        ));
    }
    true
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Checking,
    Current,
    Available(String),
    Unavailable,
}

static CHECK: Mutex<(Status, Option<Instant>)> = Mutex::new((Status::Checking, None));
static DLL_PATH: OnceLock<PathBuf> = OnceLock::new();
static INSTALL: Mutex<(Install, Option<String>)> = Mutex::new((Install::Idle, None));

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Install {
    Idle,
    Downloading(u8),
    Ready,
    Failed,
}

impl Install {
    pub fn in_progress(self) -> bool {
        matches!(self, Self::Downloading(_) | Self::Ready)
    }
}

pub fn set_dll_path(path: PathBuf) {
    let _ = DLL_PATH.set(path);
}

pub fn cleanup_backups(dll: &Path) -> io::Result<()> {
    let Some(directory) = dll.parent().filter(|_| dll.is_absolute()) else {
        return Ok(());
    };

    // Match backups produced by update-release.ps1, including older releases.
    let mut result = Ok(());
    for entry in fs::read_dir(directory)? {
        if let Err(error) = entry.and_then(|entry| {
            if is_update_backup(&entry.file_name().to_string_lossy())
                && entry.file_type()?.is_file()
            {
                match fs::remove_file(entry.path()) {
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    outcome => outcome?,
                }
            }
            Ok(())
        }) {
            result = Err(error);
        }
    }
    result
}

fn is_update_backup(name: &str) -> bool {
    let Some(id) = name
        .strip_prefix(".bsvi-update-")
        .and_then(|name| name.strip_suffix(".tmp.bak"))
    else {
        return false;
    };
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

fn helper(tag: &str, mode: &str) -> std::io::Result<Command> {
    let root = std::env::var_os("SystemRoot")
        .ok_or_else(|| std::io::Error::other("Windows directory unavailable"))?;
    let mut command =
        Command::new(PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
    command
        .creation_flags(0x0800_0000)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("../scripts/update-release.ps1"),
        ])
        .env("BSVI_RELEASE_TAG", tag)
        .env("BSVI_UPDATE_MODE", mode)
        .stdin(Stdio::null());
    Ok(command)
}

pub fn notes(tag: String) -> mpsc::Receiver<Option<String>> {
    let (sender, receiver) = mpsc::channel();
    let _ = std::thread::Builder::new().name("BSVI release notes".into()).spawn(move || {
        let body = if cfg!(feature = "simulate-update") {
            Some("# Wallpapers\n- Filter the gallery and open its folder.\n- Browse larger collections.\n\n# Ringtones\n- Adjust preview volume in Settings.\n\nThis is a simulated release. No files will be replaced.".into())
        } else {
            helper(&tag, "notes").and_then(|mut command| command.output()).ok()
                .filter(|output| output.status.success())
                .and_then(|output| String::from_utf8(output.stdout).ok())
        };
        let _ = sender.send(body);
    });
    receiver
}

pub fn install_status() -> Install {
    INSTALL.lock().unwrap_or_else(|e| e.into_inner()).0
}

pub fn install_target() -> Option<String> {
    let install = INSTALL.lock().unwrap_or_else(|e| e.into_inner());
    install.1.clone().filter(|_| install.0.in_progress())
}

fn publish_install(status: Install) {
    INSTALL.lock().unwrap_or_else(|e| e.into_inner()).0 = status;
}

pub fn start_install(tag: String) {
    {
        let mut state = INSTALL.lock().unwrap_or_else(|e| e.into_inner());
        if state.0.in_progress() {
            return;
        }
        if !matches!((version(&tag), version(env!("BSVI_INSTALLED_VERSION"))), (Some(new), Some(old)) if new > old)
        {
            *state = (Install::Failed, None);
            return;
        }
        *state = (Install::Downloading(0), Some(tag.clone()));
    }
    if std::thread::Builder::new()
        .name("BSVI update installer".into())
        .spawn(move || {
            if cfg!(feature = "simulate-update") {
                for percent in (0..=100).step_by(10) {
                    publish_install(Install::Downloading(percent));
                    std::thread::sleep(Duration::from_millis(160));
                }
                publish_install(Install::Ready);
            } else if run_installer(&tag).is_err() {
                publish_install(Install::Failed);
                crate::integration::observer::log_event(
                    "BSVI: update helper could not stage the release",
                );
            }
        })
        .is_err()
    {
        publish_install(Install::Failed);
    }
}

fn run_installer(tag: &str) -> std::io::Result<()> {
    let plugin = DLL_PATH
        .get()
        .ok_or_else(|| std::io::Error::other("Plugin path unavailable"))?;
    let format = if plugin
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("asi"))
    {
        "asi"
    } else {
        "dll"
    };
    let mut child = helper(tag, "install")?
        .env("BSVI_UPDATE_DLL", plugin)
        .env("BSVI_UPDATE_FORMAT", format)
        .env("BSVI_GAME_PID", std::process::id().to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("Installer stdout unavailable"))?;
    for line in BufReader::new(stdout).lines() {
        let line = line?;
        if line == "READY" {
            publish_install(Install::Ready);
        } else if let Ok(percent) = line.parse::<u8>() {
            publish_install(Install::Downloading(percent.min(100)));
        }
    }
    if !child.wait()?.success() {
        return Err(std::io::Error::other("The update helper failed"));
    }
    Ok(())
}

pub fn status() -> Status {
    if cfg!(feature = "simulate-update") {
        return Status::Available("v0.4.1".into());
    }
    CHECK.lock().unwrap_or_else(|e| e.into_inner()).0.clone()
}

pub fn refresh() {
    if cfg!(feature = "simulate-update") {
        return;
    }
    let mut check = CHECK.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    if check.1.is_some_and(|next| now < next) {
        return;
    }
    check.1 = Some(now + Duration::from_secs(300));
    if std::thread::Builder::new()
        .name("BSVI update check".into())
        .spawn(|| {
            let status = crate::url_import::redirect_location(&format!("{HOST}{RELEASES}latest"))
                .ok()
                .and_then(|location| release_status(&location, env!("BSVI_INSTALLED_VERSION")))
                .unwrap_or(Status::Unavailable);
            let retry = if status == Status::Unavailable {
                300
            } else {
                6 * 3600
            };
            *CHECK.lock().unwrap_or_else(|e| e.into_inner()) =
                (status, Some(Instant::now() + Duration::from_secs(retry)));
        })
        .is_err()
    {
        check.0 = Status::Unavailable;
    }
}

fn version(tag: &str) -> Option<[u32; 3]> {
    let mut parts = tag.strip_prefix('v').unwrap_or(tag).split('.');
    let parse = |part: &str| {
        (part.len() <= 3 && part.bytes().all(|c| c.is_ascii_digit()))
            .then(|| part.parse().ok())
            .flatten()
    };
    let result = [
        parse(parts.next()?)?,
        parse(parts.next()?)?,
        parse(parts.next()?)?,
    ];
    parts.next().is_none().then_some(result)
}

fn release_status(location: &str, installed: &str) -> Option<Status> {
    let tag = location
        .strip_prefix(HOST)
        .unwrap_or(location)
        .strip_prefix(RELEASES)?
        .strip_prefix("tag/")?;
    Some(if version(tag)? > version(installed)? {
        Status::Available(tag.to_owned())
    } else {
        Status::Current
    })
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteW(
        window: usize,
        verb: *const u16,
        file: *const u16,
        parameters: *const u16,
        directory: *const u16,
        show: i32,
    ) -> isize;
}

pub fn open_release(tag: &str) {
    if version(tag).is_none() {
        return;
    }
    let target = if cfg!(feature = "simulate-update") {
        format!("{HOST}{}", RELEASES.trim_end_matches('/'))
    } else {
        format!("{HOST}{RELEASES}tag/{tag}")
    };
    let url: Vec<u16> = target.encode_utf16().chain([0]).collect();
    let _ = std::thread::Builder::new()
        .name("BSVI release link".into())
        .spawn(move || {
            let null = std::ptr::null();
            if unsafe { ShellExecuteW(0, null, url.as_ptr(), null, null, 1) } <= 32 {
                crate::integration::observer::log_event("BSVI: could not open release in browser");
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_old_updater_backups_and_preserves_other_entries() {
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("bsvi-{}-{timestamp}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let plugin = directory.join("BetterSettings.asi");
        let old_backups = [
            directory.join(".bsvi-update-00000000-0000-0000-0000-000000000001.tmp.bak"),
            directory.join(".bsvi-update-00000000-0000-0000-0000-000000000002.tmp.bak"),
        ];
        let retained_files = [
            &plugin,
            &directory.join("BetterSettings.asi.bak"),
            &directory.join(".bsvi-update-manual.tmp.bak"),
            &directory.join(".bsvi-update-00000000-0000-0000-0000-000000000003.tmp"),
        ];
        let retained_directory =
            directory.join(".bsvi-update-00000000-0000-0000-0000-000000000004.tmp.bak");
        fs::create_dir(&retained_directory).unwrap();
        for path in old_backups.iter().chain(retained_files.into_iter()) {
            fs::write(path, b"test").unwrap();
        }

        cleanup_backups(&plugin).unwrap();
        cleanup_backups(&plugin).unwrap();

        for path in old_backups {
            assert!(!path.exists());
        }
        for path in retained_files {
            assert_eq!(fs::read(path).unwrap(), b"test");
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(retained_directory).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn recognizes_release_tags_and_rejects_unrelated_redirects() {
        assert_eq!(
            release_status(
                "https://github.com/Nagatito/bsvi/releases/tag/v0.1.10",
                "0.1.2"
            ),
            Some(Status::Available("v0.1.10".into()))
        );
        assert_eq!(
            release_status("/Nagatito/bsvi/releases/tag/0.1.2", "0.1.2"),
            Some(Status::Current)
        );
        assert_eq!(
            release_status("/Nagatito/bsvi/releases/tag/v0.1.3-beta", "0.1.2"),
            None
        );
        assert_eq!(
            release_status(
                "https://example.org/Nagatito/bsvi/releases/tag/v0.1.3",
                "0.1.2"
            ),
            None
        );
    }
}
