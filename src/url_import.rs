use std::{
    ffi::c_void,
    io::Write,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows::{
    Win32::Networking::WinHttp::*,
    core::{PCWSTR, w},
};

const MAX_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_URL: usize = 2048;
const FAILED: &str = "Download failed. Check the link.";
const INVALID: &str = "Use a direct HTTPS image link.";

pub type ResultMessage = Result<String, &'static str>;
static RUNNING: AtomicBool = AtomicBool::new(false);

pub fn start(
    url: String,
    cancel: Arc<AtomicBool>,
) -> Result<Receiver<ResultMessage>, &'static str> {
    if RUNNING.swap(true, Ordering::AcqRel) {
        return Err("A download is still stopping.");
    }
    let (send, receive) = mpsc::channel();
    if std::thread::Builder::new()
        .name("BSVI URL import".into())
        .spawn(move || {
            let result = import(&url, &cancel);
            RUNNING.store(false, Ordering::Release);
            let _ = send.send(result);
        })
        .is_err()
    {
        RUNNING.store(false, Ordering::Release);
        return Err("Could not start download.");
    }
    Ok(receive)
}

struct Handle(*mut c_void);
impl Handle {
    fn new(raw: *mut c_void) -> Result<Self, &'static str> {
        if raw.is_null() {
            Err(FAILED)
        } else {
            Ok(Self(raw))
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

fn parse(url: &str) -> Result<(Vec<u16>, u16, Vec<u16>), &'static str> {
    let url = url.trim();
    if url.len() > MAX_URL
        || !url
            .get(..8)
            .is_some_and(|head| head.eq_ignore_ascii_case("https://"))
        || url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return Err(INVALID);
    }
    let url: Vec<u16> = url
        .split('#')
        .next()
        .unwrap_or(url)
        .encode_utf16()
        .collect();
    let mut parts = URL_COMPONENTS {
        dwStructSize: size_of::<URL_COMPONENTS>() as u32,
        dwHostNameLength: u32::MAX,
        dwUserNameLength: u32::MAX,
        dwPasswordLength: u32::MAX,
        dwUrlPathLength: u32::MAX,
        dwExtraInfoLength: u32::MAX,
        ..Default::default()
    };
    unsafe { WinHttpCrackUrl(&url, 0, &mut parts) }.map_err(|_| INVALID)?;
    if parts.dwHostNameLength == 0 || parts.dwUserNameLength != 0 || parts.dwPasswordLength != 0 {
        return Err(INVALID);
    }
    // CrackUrl returns slices into the input when the pointer is null and length is nonzero.
    let copy = |pointer: *const u16, len: u32| {
        if len == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(pointer, len as usize) }.to_vec()
        }
    };
    let mut host = copy(parts.lpszHostName.0, parts.dwHostNameLength);
    host.push(0);
    let mut path = copy(parts.lpszUrlPath.0, parts.dwUrlPathLength);
    if path.is_empty() {
        path.push(b'/' as u16);
    }
    path.extend(copy(parts.lpszExtraInfo.0, parts.dwExtraInfoLength));
    path.push(0);
    Ok((host, parts.nPort, path))
}

fn with_response<T>(
    url: &str,
    redirect_policy: u32,
    read: impl FnOnce(*mut c_void) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    let (host, port, path) = parse(url)?;
    let none = PCWSTR::null();
    unsafe {
        let session = Handle::new(WinHttpOpen(
            w!("BSVI"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            none,
            none,
            0,
        ))?;
        WinHttpSetTimeouts(session.0, 5000, 5000, 5000, 5000).map_err(|_| FAILED)?;
        let connection = Handle::new(WinHttpConnect(session.0, PCWSTR(host.as_ptr()), port, 0))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            PCWSTR(path.as_ptr()),
            none,
            none,
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        let disabled = WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION;
        WinHttpSetOption(
            Some(request.0),
            WINHTTP_OPTION_DISABLE_FEATURE,
            Some(&disabled.to_ne_bytes()),
        )
        .map_err(|_| FAILED)?;
        WinHttpSetOption(
            Some(request.0),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&redirect_policy.to_ne_bytes()),
        )
        .map_err(|_| FAILED)?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).map_err(|_| FAILED)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(|_| FAILED)?;
        read(request.0)
    }
}

pub fn redirect_location(url: &str) -> Result<String, &'static str> {
    with_response(url, WINHTTP_OPTION_REDIRECT_POLICY_NEVER, |request| {
        let mut location = [0u16; 512];
        let mut size = size_of_val(&location) as u32;
        unsafe {
            WinHttpQueryHeaders(
                request,
                WINHTTP_QUERY_LOCATION,
                PCWSTR::null(),
                Some(location.as_mut_ptr().cast()),
                &mut size,
                std::ptr::null_mut(),
            )
        }
        .map_err(|_| FAILED)?;
        let end = location.iter().position(|&unit| unit == 0).ok_or(FAILED)?;
        String::from_utf16(&location[..end]).map_err(|_| FAILED)
    })
}

fn download(url: &str, cancel: &AtomicBool) -> Result<Vec<u8>, &'static str> {
    let start = Instant::now();
    with_response(
        url,
        WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP,
        |request| unsafe {
            let none = PCWSTR::null();
            let number = |header| {
                let mut value = 0u32;
                let mut size = 4;
                WinHttpQueryHeaders(
                    request,
                    header | WINHTTP_QUERY_FLAG_NUMBER,
                    none,
                    Some((&mut value as *mut u32).cast()),
                    &mut size,
                    std::ptr::null_mut(),
                )
                .map(|_| value)
            };
            if number(WINHTTP_QUERY_STATUS_CODE).ok() != Some(200) {
                return Err(FAILED);
            }
            if number(WINHTTP_QUERY_CONTENT_LENGTH).is_ok_and(|n| n as usize > MAX_BYTES) {
                return Err("Image exceeds 32 MB.");
            }
            let mut bytes = Vec::new();
            let mut buffer = [0u8; 16 * 1024];
            loop {
                if cancel.load(Ordering::Acquire) {
                    return Err("Import cancelled.");
                }
                if start.elapsed() > Duration::from_secs(45) {
                    return Err(FAILED);
                }
                let mut read = 0;
                WinHttpReadData(
                    request,
                    buffer.as_mut_ptr().cast(),
                    buffer.len() as u32,
                    &mut read,
                )
                .map_err(|_| FAILED)?;
                if read == 0 {
                    break;
                }
                if bytes.len() + read as usize > MAX_BYTES {
                    return Err("Image exceeds 32 MB.");
                }
                bytes.extend_from_slice(&buffer[..read as usize]);
            }
            Ok(bytes)
        },
    )
}

fn import(url: &str, cancel: &AtomicBool) -> ResultMessage {
    let directory = crate::wallpaper::import_directory()?;
    let bytes = download(url, cancel)?;
    save_image(directory, bytes, cancel)
}

fn save_image(directory: &std::path::Path, bytes: Vec<u8>, cancel: &AtomicBool) -> ResultMessage {
    if cancel.load(Ordering::Acquire) {
        return Err("Import cancelled.");
    }
    let extension = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        "jpg"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "gif"
    } else if crate::import_image::is_webp_bytes(&bytes) {
        "webp"
    } else {
        return Err("Link must point to a PNG, JPEG, GIF or WebP.");
    };
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let filename = format!("Import-{timestamp}.{extension}");
    let temp = directory.join(format!(".{filename}.part"));
    let target = directory.join(&filename);
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&temp)
        .map_err(|_| "Could not write wallpaper file.")?;
    let saved = file.write_all(&bytes);
    drop(file);
    let result = (|| {
        saved.map_err(|_| "Could not write wallpaper file.")?;
        if extension == "gif" {
            crate::import_image::gif_frames(&temp, Default::default(), Default::default())
                .map_err(|_| "GIF exceeds the animation limits.")?;
        } else if extension == "webp" {
            crate::import_image::validate_webp(&temp).map_err(|error| match error.as_str() {
                "WebP exceeds the animation limits." => "WebP exceeds the animation limits.",
                "Image exceeds 40 megapixels." => "Image exceeds 40 megapixels.",
                _ => "This image could not be read.",
            })?;
        } else {
            crate::import_image::decode(&temp).map_err(|error| {
                if error.contains("40 megapixel") {
                    "Image exceeds 40 megapixels."
                } else {
                    "This image could not be read."
                }
            })?;
        }
        if cancel.load(Ordering::Acquire) {
            return Err("Import cancelled.");
        }
        std::fs::rename(&temp, &target).map_err(|_| "Could not save wallpaper file.")?;
        Ok(filename)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}
