use crate::{
    integration::{observer::log_event, ringtone_native, ringtone_preview},
    locale::{portuguese, text as tr},
    phonescreen,
    update::{self, Status as UpdateStatus},
    wallpaper::{self, Wallpaper},
};
use std::{
    hash::{Hash, Hasher},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, TryRecvError},
    },
};

static READY: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);
static OPEN: AtomicBool = AtomicBool::new(false);
static SHORTCUT_DISPLAY: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static COPIED: AtomicBool = AtomicBool::new(false);
static WALLPAPER_DELETED: AtomicBool = AtomicBool::new(false);
const WIDTH: usize = 512;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Screen {
    Home,
    HomeRingtones,
    HomeSettings,
    Settings(usize),
    Gallery { selected: usize, scroll: usize },
    Ringtones,
}

struct Display {
    screen: Screen,
    frame: Option<Arc<Frame>>,
    preview: Option<GalleryPreview>,
    update: UpdateStatus,
    update_panel: Option<UpdatePanel>,
    refreshing: bool,
    blur_draft: Option<u8>,
    language_focus: Option<usize>,
    rotation_focus: Option<usize>,
    wallpaper_error: Option<&'static str>,
    prompt: Option<Prompt>,
    notice: Option<std::time::Instant>,
    actions: Option<WallpaperAction>,
    editor: Option<Editor>,
    ringtones: Option<Ringtones>,
}
static DISPLAY: Mutex<Display> = Mutex::new(Display {
    screen: Screen::Home,
    frame: None,
    preview: None,
    update: UpdateStatus::Checking,
    update_panel: None,
    refreshing: false,
    blur_draft: None,
    language_focus: None,
    rotation_focus: None,
    wallpaper_error: None,
    prompt: None,
    notice: None,
    actions: None,
    editor: None,
    ringtones: None,
});

const UPDATE_LINES: usize = 6;

struct UpdatePanel {
    tag: String,
    notes: Vec<String>,
    pending: Option<Receiver<Option<String>>>,
    scroll: usize,
    focus: usize,
    confirm: bool,
    install: update::Install,
}

impl UpdatePanel {
    fn new(tag: String) -> Self {
        Self {
            pending: Some(update::notes(tag.clone())),
            tag,
            notes: Vec::new(),
            scroll: 0,
            focus: 0,
            confirm: false,
            install: update::install_status(),
        }
    }

    fn poll(&mut self, pressed: u16) -> bool {
        let install = match update::install_status() {
            update::Install::Downloading(percent) => {
                update::Install::Downloading(percent / 10 * 10)
            }
            other => other,
        };
        let mut changed = self.install != install;
        self.install = install;
        if let Some(receiver) = &self.pending {
            match receiver.try_recv() {
                Err(TryRecvError::Empty) => {}
                result => {
                    self.pending = None;
                    let body = result.ok().flatten();
                    self.notes = release_lines(
                        body.as_deref()
                            .unwrap_or_else(|| tr("Could not load release notes.")),
                    );
                    changed = true;
                }
            }
        }
        let old = (self.focus, self.scroll);
        if matches!(
            self.install,
            update::Install::Idle | update::Install::Failed
        ) {
            match pressed {
                1 if !self.confirm => self.scroll = self.scroll.saturating_sub(1),
                2 if !self.confirm => {
                    self.scroll =
                        (self.scroll + 1).min(self.notes.len().saturating_sub(UPDATE_LINES))
                }
                4 => self.focus = 0,
                8 => self.focus = 1,
                _ => {}
            }
        }
        changed || old != (self.focus, self.scroll)
    }
}

fn release_lines(body: &str) -> Vec<String> {
    let mut lines = Vec::new();
    for raw in body.lines() {
        let raw = raw
            .trim()
            .trim_start_matches('#')
            .trim()
            .trim_start_matches(['-', '*'])
            .trim_start();
        let mut line = String::new();
        for word in raw.split_whitespace() {
            if !line.is_empty() {
                if line.chars().count() + word.chars().count() >= 32 {
                    lines.push(std::mem::take(&mut line));
                } else {
                    line.push(' ');
                }
            }
            for character in word.chars() {
                if line.chars().count() == 32 {
                    lines.push(std::mem::take(&mut line));
                }
                line.push(character);
            }
        }
        if !line.is_empty() {
            lines.push(line);
        }
    }
    lines
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WallpaperAction {
    Apply,
    Crop,
    More,
    Manage(usize),
    Delete(bool),
}

pub fn take_wallpaper_deleted() -> bool {
    WALLPAPER_DELETED.swap(false, Ordering::AcqRel)
}

struct Ringtones {
    files: Vec<String>,
    selected: usize,
    first: usize,
    revision: usize,
    previewing: bool,
    status: Option<&'static str>,
    pending: Option<(
        Receiver<Result<Option<ringtone_native::Clip>, ringtone_native::SelectionError>>,
        Option<String>,
    )>,
    actions: Option<bool>,
    trim: Option<RingtoneTrim>,
}

struct RingtoneTrim {
    focus: usize,
    clip: ringtone_native::Clip,
    waveform: Option<ringtone_native::Waveform>,
    loading: Option<Receiver<Result<ringtone_native::Waveform, String>>>,
    cancel: Arc<AtomicBool>,
    repeat_at: Option<std::time::Instant>,
}

impl Drop for RingtoneTrim {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        ringtone_preview::stop();
    }
}

impl RingtoneTrim {
    fn open(name: String, saved: Option<ringtone_native::Clip>) -> Self {
        let (send, receive) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let _ = std::thread::Builder::new()
            .name("BSVI audio waveform".into())
            .spawn(move || {
                let result = ringtone_native::waveform(&name, &worker_cancel);
                let _ = send.send(result);
            });
        Self {
            focus: 0,
            clip: saved.unwrap_or(ringtone_native::Clip {
                start_ms: 0,
                end_ms: ringtone_native::MAX_MS,
            }),
            waveform: None,
            loading: Some(receive),
            cancel,
            repeat_at: None,
        }
    }

    fn update(&mut self, pressed: u16, held: u16) -> bool {
        if let Some(receiver) = &self.loading {
            match receiver.try_recv() {
                Err(TryRecvError::Empty) => return false,
                result => {
                    self.loading = None;
                    if let Ok(Ok(waveform)) = result {
                        let duration = waveform.duration_ms;
                        self.clip.end_ms = self.clip.end_ms.min(duration);
                        self.clip.start_ms =
                            self.clip.start_ms.min(self.clip.end_ms.saturating_sub(1));
                        self.waveform = Some(waveform);
                    }
                    return true;
                }
            }
        }
        let Some(waveform) = &self.waveform else {
            return false;
        };
        let next = match pressed {
            1 => self.focus.saturating_sub(1),
            2 => (self.focus + 1).min(3),
            _ => self.focus,
        };
        let moved = next != self.focus;
        self.focus = next;
        let side = held & 12;
        if !matches!(side, 4 | 8) || next >= 2 {
            self.repeat_at = None;
            return moved;
        }
        let now = std::time::Instant::now();
        let tap = pressed & side != 0;
        if !tap && self.repeat_at.is_none_or(|deadline| now < deadline) {
            return moved;
        }
        self.repeat_at = Some(now + std::time::Duration::from_millis(if tap { 350 } else { 85 }));
        let delta = if tap { 250 } else { 1000 };
        let shift = |ms: u64| {
            if side == 4 {
                ms.saturating_sub(delta)
            } else {
                ms.saturating_add(delta)
            }
        };
        let previous = self.clip;
        if next == 0 {
            self.clip.start_ms =
                shift(self.clip.start_ms).min(waveform.duration_ms.saturating_sub(1));
            let limit = (self.clip.start_ms + ringtone_native::MAX_MS).min(waveform.duration_ms);
            self.clip.end_ms = if previous.end_ms - previous.start_ms == ringtone_native::MAX_MS {
                limit
            } else {
                self.clip.end_ms.clamp(self.clip.start_ms + 1, limit)
            };
        } else {
            self.clip.end_ms = shift(self.clip.end_ms).clamp(1, waveform.duration_ms);
            self.clip.start_ms = self.clip.start_ms.clamp(
                self.clip.end_ms.saturating_sub(ringtone_native::MAX_MS),
                self.clip.end_ms - 1,
            );
        }
        if self.clip != previous {
            ringtone_preview::stop();
        }
        moved || self.clip != previous
    }
}

const RINGTONE_ROWS: usize = 8;

impl Drop for Ringtones {
    fn drop(&mut self) {
        ringtone_preview::stop();
    }
}

impl Ringtones {
    fn open() -> Self {
        let revision = ringtone_native::revision();
        let (files, status) = match ringtone_native::catalog() {
            Ok(files) => (files, None),
            Err(_) => (Vec::new(), Some("Ringtone folder unavailable.")),
        };
        let selected = wallpaper::protagonist()
            .and_then(ringtone_native::active_name)
            .and_then(|name| files.iter().position(|file| file == &name))
            .map_or(0, |index| index + 1);
        Self {
            files,
            selected,
            first: selected.saturating_sub(RINGTONE_ROWS - 1),
            revision,
            previewing: false,
            status,
            pending: None,
            actions: None,
            trim: None,
        }
    }

    fn confirm(&mut self) {
        if self.pending.is_some() {
            return;
        }
        let Some(person) = wallpaper::protagonist() else {
            self.status = Some("Character unavailable.");
            return;
        };
        let name = self
            .selected
            .checked_sub(1)
            .map(|index| self.files[index].clone());
        let mut clip = None;
        if let Some(file) = &name {
            if let Some(trim) = &self.trim {
                if trim.waveform.is_none() || trim.focus < 2 {
                    return;
                }
                if trim.focus == 2 {
                    ringtone_preview::play(file, Some(trim.clip), true);
                    return;
                }
                clip = Some(trim.clip);
            } else {
                match self.actions {
                    None => {
                        self.status = None;
                        self.actions = Some(false);
                        return;
                    }
                    Some(true) => {
                        self.status = None;
                        ringtone_preview::stop();
                        self.trim = Some(RingtoneTrim::open(
                            file.clone(),
                            ringtone_native::saved_clip(person, file),
                        ));
                        return;
                    }
                    Some(false) => {}
                }
            }
        }
        match ringtone_native::select(person, name.clone(), clip) {
            Ok(receiver) => {
                ringtone_preview::stop();
                self.pending = Some((receiver, name));
                self.status = Some("Preparing ringtone...");
            }
            Err(_) => self.status = Some("Ringtone service unavailable."),
        }
    }

    fn update(&mut self, pressed: u16, held: u16) -> bool {
        let previewing = ringtone_preview::playing();
        let preview_changed = self.previewing != previewing;
        self.previewing = previewing;
        let revision = ringtone_native::revision();
        let audio_changed = revision != self.revision;
        self.revision = revision;
        let result = self
            .pending
            .as_ref()
            .map(|(receiver, _)| receiver.try_recv());
        let completed = match result {
            Some(Ok(result)) => Some(result),
            Some(Err(TryRecvError::Disconnected)) => {
                Some(Err(ringtone_native::SelectionError::Unavailable))
            }
            _ => None,
        };
        if let Some(result) = completed {
            let name = self.pending.take().and_then(|(_, name)| name);
            self.actions = None;
            self.status = Some(match result {
                Ok(clip) => {
                    self.trim = None;
                    if let Some(name) = name {
                        ringtone_preview::play(&name, clip, false);
                    }
                    "Ringtone saved."
                }
                Err(ringtone_native::SelectionError::Unavailable) => {
                    "Ringtone service unavailable."
                }
                Err(ringtone_native::SelectionError::InvalidFile) => "Could not open audio file.",
                Err(ringtone_native::SelectionError::SaveFailed) => "Could not save ringtone.",
            });
        }
        let changed = audio_changed || preview_changed || completed.is_some();
        if self.pending.is_some() || completed.is_some() {
            return changed;
        }
        if let Some(trim) = &mut self.trim {
            return trim.update(pressed, held) || changed;
        }
        if let Some(adjust) = self.actions {
            let next = match pressed {
                1 => false,
                2 => true,
                _ => adjust,
            };
            self.actions = Some(next);
            return changed || next != adjust;
        }
        let next = match pressed {
            1 => self.selected.saturating_sub(1),
            2 => (self.selected + 1).min(self.files.len()),
            _ => self.selected,
        };
        let moved = next != self.selected;
        if moved {
            self.selected = next;
            self.first = self
                .first
                .clamp(next.saturating_sub(RINGTONE_ROWS - 1), next);
            if self.pending.is_none() && completed.is_none() {
                self.status = None;
            }
        }
        moved || changed
    }
}

#[derive(Default)]
struct Prompt {
    url: String,
    focus: usize,
    status: Option<&'static str>,
    pending: Option<std::sync::mpsc::Receiver<crate::url_import::ResultMessage>>,
    cancel: Arc<AtomicBool>,
    replace_text: bool,
}

impl Drop for Prompt {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

struct Editor {
    item: Arc<Wallpaper>,
    token: Arc<()>,
    image: Option<crate::import_image::Image>,
    crop: crate::import_image::Crop,
    save_focused: bool,
    save_requested: bool,
    status: Option<&'static str>,
    next_move: std::time::Instant,
}
pub struct Frame {
    pub number: u64,
    pub rgba: Vec<u8>,
    pub regions: Box<[[u32; 4]]>,
}

struct GalleryPreview {
    item: Arc<Wallpaper>,
    applied: bool,
    origin: [u32; 2],
    started: std::time::Instant,
    next: std::time::Instant,
    card: Option<Arc<PreviewCard>>,
}

pub struct PreviewCard {
    pub key: (usize, usize, bool, bool),
    pub origin: [u32; 2],
    pub rgba: Vec<u8>,
}

pub const PREVIEW_WIDTH: u32 = CARD_WIDTH as u32;
pub const PREVIEW_HEIGHT: u32 = CARD_HEIGHT as u32;
pub const PREVIEW_PITCH: u32 = (PREVIEW_WIDTH * 4).div_ceil(256) * 256;

impl GalleryPreview {
    fn update(&mut self) {
        let now = std::time::Instant::now();
        if now < self.next {
            return;
        }
        self.next = now + crate::import_image::GIF_UPDATE_INTERVAL;
        let index = crate::import_image::gif_frame_at(
            &self.item.animation,
            (now - self.started).as_millis() as u64,
        );
        if index == 0 {
            self.card = None;
            return;
        }
        let key = (
            self.item.id,
            index,
            self.applied,
            wallpaper::is_favorite(&self.item),
        );
        if self.card.as_ref().is_some_and(|card| card.key == key) {
            return;
        }
        let mut row_pixels = BACKGROUND.repeat(WIDTH * CARD_HEIGHT);
        draw_card(
            &mut row_pixels,
            0,
            &self.item,
            true,
            self.applied,
            Some(index),
        );
        let mut rgba = vec![0; (PREVIEW_PITCH * PREVIEW_HEIGHT) as usize];
        for (source, target) in row_pixels
            .chunks_exact(WIDTH * 4)
            .zip(rgba.chunks_exact_mut(PREVIEW_PITCH as usize))
        {
            target[..CARD_WIDTH * 4].copy_from_slice(&source[..CARD_WIDTH * 4]);
        }
        self.card = Some(Arc::new(PreviewCard {
            key,
            origin: self.origin,
            rgba,
        }));
    }
}

pub fn prepare() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    if std::thread::Builder::new()
        .name("BSVI display".into())
        .spawn(|| match phonescreen::install() {
            Ok(()) => {
                READY.store(true, Ordering::Release);
                log_event("Display ready");
                poll_navigation();
            }
            Err(error) => log_event(&format!("Display unavailable: {error}")),
        })
        .is_err()
    {
        STARTED.store(false, Ordering::Release);
    }
}

pub fn open() -> bool {
    if !READY.load(Ordering::Acquire) {
        log_event("Display not ready");
        return false;
    }
    update::refresh();
    let mut display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
    display.update = update::status();
    display.update_panel = None;
    display.screen = Screen::Home;
    display.blur_draft = None;
    display.language_focus = None;
    display.rotation_focus = None;
    display.wallpaper_error = None;
    display.prompt = None;
    display.notice = None;
    display.actions = None;
    display.editor = None;
    display.ringtones = None;
    display.refreshing = true;
    let mut loading = template(HOME, HOME_PT).to_vec();
    label(
        &mut loading,
        256,
        568,
        tr("Checking wallpaper folder..."),
        30,
    );
    display.frame = Some(finish_frame(loading));
    wallpaper::request_refresh();
    COPIED.store(false, Ordering::Release);
    phonescreen::want(true);
    OPEN.store(true, Ordering::Release);
    true
}

pub fn close() {
    if OPEN.swap(false, Ordering::AcqRel) {
        let mut display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
        display.preview = None;
        display.prompt = None;
        display.ringtones = None;
        phonescreen::want(false);
        log_event(&format!(
            "BSVI closed; submitted={}; {}",
            COPIED.load(Ordering::Acquire),
            phonescreen::seen()
        ));
    }
}

pub fn found() -> bool {
    OPEN.load(Ordering::Acquire)
}
pub fn has_surface() -> bool {
    found() || SHORTCUT_DISPLAY.load(Ordering::Acquire) != 0
}
pub fn current() -> Option<(Arc<Frame>, Option<Arc<PreviewCard>>)> {
    if !found() {
        return crate::integration::shortcut_probe::presentation()
            .map(|selected| (shortcut_frame(selected), None));
    }
    let display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
    Some((
        display.frame.clone()?,
        display.preview.as_ref().and_then(|p| p.card.clone()),
    ))
}
pub fn copied(_: u64) {
    COPIED.store(true, Ordering::Release);
}

pub fn gallery_selection() -> Option<Arc<Wallpaper>> {
    let display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
    if display.prompt.is_some()
        || display.editor.is_some()
        || display.actions != Some(WallpaperAction::Apply)
    {
        return None;
    }
    let Screen::Gallery {
        selected: index, ..
    } = display.screen
    else {
        return None;
    };
    wallpaper::snapshot().0.get(index).cloned()
}

pub fn settings_selected() -> Option<wallpaper::Setting> {
    let mut display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
    match display.screen {
        Screen::Settings(0) => Some(wallpaper::Setting::Wallpapers),
        Screen::Settings(2) => display.blur_draft.map(wallpaper::Setting::Blur),
        Screen::Settings(3) => display
            .rotation_focus
            .take()
            .map(|choice| wallpaper::Setting::Rotation(wallpaper::Rotation::OPTIONS[choice])),
        Screen::Settings(1) => Some(wallpaper::Setting::AnimateGifs),
        _ => None,
    }
}

pub fn refresh_screen() {
    if !found() {
        return;
    }
    let mut display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
    let screen = display.screen;
    display.blur_draft = None;
    let (files, active) = wallpaper::snapshot();
    show(&mut display, screen, &files, active.as_deref());
}

pub fn refresh_gallery() {
    let mut display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
    let screen = display.screen;
    if !matches!(screen, Screen::Gallery { .. }) || !found() {
        return;
    }
    display.actions = None;
    let (files, active) = wallpaper::snapshot();
    show(&mut display, screen, &files, active.as_deref());
}

pub fn confirm() {
    let mut display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(panel) = &mut display.update_panel {
        match panel.install {
            update::Install::Downloading(_) | update::Install::Ready => display.update_panel = None,
            _ if panel.confirm => {
                if panel.focus == 1 {
                    update::start_install(panel.tag.clone());
                    panel.install = update::install_status();
                }
                panel.confirm = false;
                panel.focus = 0;
            }
            _ if panel.focus == 0 => update::open_release(&panel.tag),
            _ => {
                panel.confirm = true;
                panel.focus = 0;
            }
        }
        let screen = display.screen;
        show(&mut display, screen, &[], None);
        return;
    }
    let (files, active) = wallpaper::snapshot();
    if let Some(editor) = display.editor.as_mut() {
        if editor.image.is_none() || editor.save_requested {
            return;
        }
        if editor.save_focused {
            editor.save_requested = true;
        } else {
            editor.crop = Default::default();
            editor.status = None;
        }
    } else if let Some(ringtones) = display.ringtones.as_mut() {
        ringtones.confirm();
    } else if let Some(prompt) = display.prompt.as_mut() {
        match (prompt.pending.is_some(), prompt.focus) {
            (_, 1) => display.prompt = None,
            (true, _) => return,
            (false, 0) => paste_url(prompt),
            (false, _) if !prompt.url.trim().is_empty() => {
                prompt.cancel = Arc::new(AtomicBool::new(false));
                match crate::url_import::start(prompt.url.clone(), prompt.cancel.clone()) {
                    Ok(receiver) => {
                        prompt.pending = Some(receiver);
                        prompt.focus = 1;
                        prompt.status = None;
                    }
                    Err(error) => prompt.status = Some(error),
                }
            }
            _ => return,
        }
    } else {
        match display.screen {
            Screen::Settings(3) => {
                display.rotation_focus = wallpaper::Rotation::OPTIONS
                    .iter()
                    .position(|&mode| mode == wallpaper::settings().rotation);
            }
            Screen::Settings(4) => {
                if let Some(choice) = display.language_focus {
                    match crate::locale::select(choice) {
                        Ok(()) => display.language_focus = None,
                        Err(error) => {
                            log_event(&format!("BSVI: could not save language ({error})"))
                        }
                    }
                } else {
                    display.language_focus = Some(crate::locale::choice());
                }
            }
            Screen::Settings(5) => {
                if let UpdateStatus::Available(tag) = &display.update {
                    display.update_panel = Some(UpdatePanel::new(tag.clone()));
                }
            }
            Screen::HomeRingtones if !display.refreshing => {
                display.ringtones = Some(Ringtones::open());
                display.screen = Screen::Ringtones;
            }
            Screen::HomeSettings if !display.refreshing => display.screen = Screen::Settings(0),
            Screen::Home if !display.refreshing => {
                display.screen = Screen::Gallery {
                    selected: 0,
                    scroll: 0,
                }
            }
            Screen::Gallery { selected, .. } if selected == files.len() => {
                display.prompt = Some(Prompt::default())
            }
            Screen::Gallery { selected, scroll } if selected < files.len() => {
                match display.actions {
                    Some(WallpaperAction::Crop) => {
                        let item = files[selected].clone();
                        display.editor = Some(Editor {
                            crop: item.crop.unwrap_or_default(),
                            item,
                            image: None,
                            token: Arc::new(()),
                            save_focused: true,
                            save_requested: false,
                            status: None,
                            next_move: std::time::Instant::now(),
                        });
                    }
                    Some(WallpaperAction::More) | Some(WallpaperAction::Delete(false)) => {
                        display.actions = Some(WallpaperAction::Manage(0));
                    }
                    Some(WallpaperAction::Manage(0)) => {
                        if let Err(error) = wallpaper::toggle_favorite(&files[selected]) {
                            log_event(&format!("BSVI: could not save favorite ({error})"));
                            display.wallpaper_error = Some("Could not save favorite.");
                        } else {
                            let item = &files[selected];
                            let (files, active) = wallpaper::snapshot();
                            let selected = files
                                .iter()
                                .position(|candidate| Arc::ptr_eq(candidate, item))
                                .unwrap_or(selected.min(files.len()));
                            let screen = Screen::Gallery {
                                selected,
                                scroll: follow_focus(selected, scroll, files.len() + 1),
                            };
                            display.wallpaper_error = None;
                            show(&mut display, screen, &files, active.as_deref());
                            return;
                        }
                    }
                    Some(WallpaperAction::Manage(1)) => {
                        display.actions = Some(WallpaperAction::Delete(false))
                    }
                    Some(WallpaperAction::Manage(_)) => {
                        display.actions = Some(WallpaperAction::More)
                    }
                    Some(WallpaperAction::Delete(true)) => {
                        match wallpaper::delete(&files[selected]) {
                            Ok(()) => {
                                WALLPAPER_DELETED.store(true, Ordering::Release);
                                display.actions = None;
                                display.screen = Screen::Gallery {
                                    selected,
                                    scroll: follow_focus(selected, scroll, files.len()),
                                };
                                let (files, active) = wallpaper::snapshot();
                                let screen = display.screen;
                                show(&mut display, screen, &files, active.as_deref());
                                return;
                            }
                            Err(error) => {
                                log_event(&format!("BSVI: could not delete wallpaper ({error})"));
                                display.actions = Some(WallpaperAction::Manage(1));
                                display.wallpaper_error = Some("Could not delete wallpaper.");
                            }
                        }
                    }
                    _ => display.actions = Some(WallpaperAction::Apply),
                }
            }
            _ => return,
        }
    }
    let screen = display.screen;
    show(&mut display, screen, &files, active.as_deref());
}

pub fn back() -> bool {
    let mut display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(panel) = &mut display.update_panel {
        if panel.confirm {
            panel.confirm = false;
            panel.focus = 1;
        } else {
            display.update_panel = None;
        }
        let screen = display.screen;
        show(&mut display, screen, &[], None);
        return true;
    }
    if display
        .editor
        .as_ref()
        .is_some_and(|editor| editor.save_requested)
    {
        return true;
    }
    let ringtone_back = display.ringtones.as_mut().is_some_and(|list| {
        list.pending.is_some() || list.trim.take().is_some() || list.actions.take().is_some()
    });
    display.wallpaper_error = None;
    let nested = match display.actions {
        Some(WallpaperAction::Delete(_)) => Some(WallpaperAction::Manage(1)),
        Some(WallpaperAction::Manage(_)) => Some(WallpaperAction::More),
        _ => None,
    };
    let next = if let Some(action) = nested {
        display.actions = Some(action);
        display.screen
    } else if display.language_focus.take().is_some()
        || display.rotation_focus.take().is_some()
        || ringtone_back
        || display.editor.take().is_some()
        || display.actions.take().is_some()
        || display.prompt.take().is_some()
    {
        display.screen
    } else {
        match display.screen {
            Screen::Home | Screen::HomeRingtones | Screen::HomeSettings => return false,
            Screen::Ringtones => {
                display.ringtones = None;
                Screen::HomeRingtones
            }
            Screen::Settings(_) => {
                display.blur_draft = None;
                Screen::HomeSettings
            }
            Screen::Gallery { .. } => Screen::Home,
        }
    };
    display.notice = None;
    let (files, active) = wallpaper::snapshot();
    show(&mut display, next, &files, active.as_deref());
    true
}

fn show(display: &mut Display, screen: Screen, files: &[Arc<Wallpaper>], active: Option<&str>) {
    display.screen = screen;
    display.preview = None;
    if display.editor.is_none()
        && display.actions.is_none()
        && display.prompt.is_none()
        && display.notice.is_none()
        && wallpaper::settings().animate_gifs
        && let Screen::Gallery { selected, scroll } = screen
        && let Some(item) = files.get(selected).filter(|item| item.animation.len() > 1)
        && let Some(top) = (selected / 2 * ROW_PITCH).checked_sub(scroll)
        && top + CARD_HEIGHT <= VIEW_HEIGHT
    {
        let now = std::time::Instant::now();
        display.preview = Some(GalleryPreview {
            item: item.clone(),
            applied: wallpaper::is_selected(item, active),
            origin: [(20 + selected % 2 * 238) as u32, (VIEW_TOP + top) as u32],
            started: now,
            next: now,
            card: None,
        });
    }
    let frame = if let Some(ringtones) = &display.ringtones {
        draw_ringtones(ringtones)
    } else if let Screen::Settings(row) = screen {
        draw_settings(
            row,
            display.blur_draft,
            display.language_focus,
            display.rotation_focus,
            &display.update,
        )
    } else {
        render(screen, files, active, &display.update)
    };
    display.frame = if let Some(update_panel) = &display.update_panel {
        Some(draw_update_panel(frame, update_panel))
    } else if let Some(editor) = &display.editor {
        Some(draw_editor(editor))
    } else if let Some(adjust) = display.actions {
        let Screen::Gallery { selected, .. } = screen else {
            return;
        };
        Some(draw_wallpaper_actions(
            frame,
            files.get(selected).map(Arc::as_ref),
            adjust,
            display.wallpaper_error,
        ))
    } else if let Some(prompt) = &display.prompt {
        Some(draw_prompt(frame, prompt))
    } else if display.notice.is_some() && matches!(screen, Screen::Gallery { .. }) {
        let mut pixels = frame.rgba.clone();
        panel(&mut pixels, 110, 938, 292, 52, 14, [37, 32, 49, 255]);
        label(&mut pixels, 256, 950, tr("Wallpaper added."), 21);
        Some(finish_frame(pixels))
    } else {
        Some(frame)
    };
}

const HOME: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/home.rgba"));
const HOME_SETTINGS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/home-settings.rgba"));
const HOME_RINGTONES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/home-ringtones.rgba"));
const SETTINGS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/settings.rgba"));
const SETTINGS_PT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/settings-pt.rgba"));
const GALLERY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/gallery.rgba"));
const HOME_PT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/home-pt.rgba"));
const HOME_SETTINGS_PT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/home-settings-pt.rgba"));
const HOME_RINGTONES_PT: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/home-ringtones-pt.rgba"));
const GALLERY_PT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/gallery-pt.rgba"));
const RINGTONES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ringtones.rgba"));
const RINGTONES_PT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ringtones-pt.rgba"));

fn template(english: &'static [u8], pt: &'static [u8]) -> &'static [u8] {
    if portuguese() { pt } else { english }
}
const CROP_WARNING: &[u8; 40 * 38 * 4] =
    include_bytes!(concat!(env!("OUT_DIR"), "/crop-warning.rgba"));
const ANIMATION_WARNING: &[u8; 40 * 38 * 4] =
    include_bytes!(concat!(env!("OUT_DIR"), "/animation-warning.rgba"));
const GLYPHS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/glyphs.bin"));

const VIEW_TOP: usize = 96;
const VIEW_HEIGHT: usize = 908;
const CARD_HEIGHT: usize = 405;
const CARD_WIDTH: usize = 222;
const ROW_PITCH: usize = 424;
const BACKGROUND: [u8; 4] = [25, 26, 32, 255];

fn content_height(count: usize) -> usize {
    count
        .div_ceil(2)
        .saturating_mul(ROW_PITCH)
        .saturating_sub(ROW_PITCH - CARD_HEIGHT)
}

fn follow_focus(selected: usize, scroll: usize, count: usize) -> usize {
    let top = selected / 2 * ROW_PITCH;
    let bottom = top + CARD_HEIGHT;
    scroll
        .clamp(bottom.saturating_sub(VIEW_HEIGHT), top)
        .min(content_height(count).saturating_sub(VIEW_HEIGHT))
}

fn render(
    screen: Screen,
    files: &[Arc<Wallpaper>],
    active: Option<&str>,
    update: &UpdateStatus,
) -> Arc<Frame> {
    let Screen::Gallery { selected, scroll } = screen else {
        let pixels = match screen {
            Screen::HomeSettings => template(HOME_SETTINGS, HOME_SETTINGS_PT),
            Screen::HomeRingtones => template(HOME_RINGTONES, HOME_RINGTONES_PT),
            _ => template(HOME, HOME_PT),
        };
        let mut pixels = pixels.to_vec();
        if let UpdateStatus::Available(tag) = update {
            menu_icon(&mut pixels, 416, 419, 4, LAVENDER);
            panel(&mut pixels, 245, 140, 244, 38, 12, [123, 78, 174, 255]);
            let text = format!("↑ {}", release_label(tag));
            centered_row_text(&mut pixels, 255, 159, 224, &text, 21, [247; 4]);
        }
        return finish_frame(pixels);
    };
    let mut pixels = template(GALLERY, GALLERY_PT).to_vec();
    let first_row = scroll / ROW_PITCH;
    let bottom = scroll + VIEW_HEIGHT;
    let mut row_pixels = vec![0; WIDTH * CARD_HEIGHT * 4];
    let count = files.len() + 1;
    for row in first_row..count.div_ceil(2) {
        let top = row * ROW_PITCH;
        if top >= bottom {
            break;
        }
        let first_visible = scroll.saturating_sub(top);
        let end_visible = CARD_HEIGHT.min(bottom - top);
        if first_visible >= end_visible {
            continue;
        }
        for pixel in row_pixels.chunks_exact_mut(4) {
            pixel.copy_from_slice(&BACKGROUND);
        }
        for column in 0..2 {
            let index = row * 2 + column;
            let x = 20 + column * 238;
            if let Some(item) = files.get(index) {
                draw_card(
                    &mut row_pixels,
                    x,
                    item,
                    index == selected,
                    wallpaper::is_selected(item, active),
                    None,
                );
            } else if index == files.len() {
                draw_import_tile(&mut row_pixels, x, index == selected);
            }
        }
        for y in first_visible..end_visible {
            let src = y * WIDTH * 4;
            let dst = (VIEW_TOP + top + y - scroll) * WIDTH * 4;
            pixels[dst..dst + WIDTH * 4].copy_from_slice(&row_pixels[src..src + WIDTH * 4]);
        }
    }
    let height = content_height(count);
    if height > VIEW_HEIGHT {
        let thumb = (VIEW_HEIGHT * VIEW_HEIGHT / height).max(38);
        let offset = scroll * (VIEW_HEIGHT - thumb) / (height - VIEW_HEIGHT);
        for y in 0..VIEW_HEIGHT {
            let color = if (offset..offset + thumb).contains(&y) {
                [175, 158, 198, 255]
            } else {
                [63, 59, 72, 255]
            };
            for x in 494..498 {
                put(&mut pixels, x, VIEW_TOP + y, color);
            }
        }
    }
    finish_frame(pixels)
}

const LAVENDER: [u8; 4] = [199, 157, 247, 255];

fn panel(pixels: &mut [u8], x: usize, y: usize, w: usize, h: usize, r: usize, color: [u8; 4]) {
    for py in 0..h {
        for px in 0..w {
            if rounded(px, py, w, h, r) {
                put(pixels, x + px, y + py, color);
            }
        }
    }
}

fn clip_time(ms: u64) -> String {
    format!(
        "{:02}:{:02}.{:02}",
        ms / 60_000,
        (ms / 1000) % 60,
        (ms / 10) % 100
    )
}

fn draw_ringtone_trim(list: &Ringtones, trim: &RingtoneTrim, name: &str) -> Arc<Frame> {
    const WHITE: [u8; 4] = [247, 247, 248, 255];
    const MUTED: [u8; 4] = [189, 185, 200, 255];
    let mut pixels = vec![0; WIDTH * 1024 * 4];
    panel(&mut pixels, 0, 0, WIDTH, 1024, 0, BACKGROUND);
    ringtone_text(&mut pixels, 25, 30, 42, "<", LAVENDER, false);
    ringtone_text(&mut pixels, 77, 30, 410, tr("Adjust clip"), WHITE, false);
    panel(&mut pixels, 20, 79, 472, 2, 0, [61, 57, 73, 255]);
    ringtone_text(&mut pixels, 26, 110, 459, name, WHITE, false);
    let Some(waveform) = &trim.waveform else {
        let status = if trim.loading.is_some() {
            "Loading waveform..."
        } else {
            "Could not open audio file."
        };
        ringtone_text(&mut pixels, 26, 171, 459, tr(status), MUTED, false);
        return finish_frame(pixels);
    };
    ringtone_text(
        &mut pixels,
        26,
        150,
        459,
        &clip_time(waveform.duration_ms),
        MUTED,
        false,
    );
    panel(&mut pixels, 20, 205, 472, 185, 13, [38, 37, 48, 255]);
    let span = waveform.duration_ms.min(90_000);
    let midpoint = (trim.clip.start_ms + trim.clip.end_ms) / 2;
    let start = midpoint
        .saturating_sub(span / 2)
        .min(waveform.duration_ms - span);
    let end = start + span;
    const LEFT: usize = 33;
    const WAVE_WIDTH: usize = 446;
    let position = |time: u64| {
        LEFT + (time.saturating_sub(start).min(span) * WAVE_WIDTH as u64 / span) as usize
    };
    let clip_start = position(trim.clip.start_ms);
    let clip_end = position(trim.clip.end_ms);
    panel(
        &mut pixels,
        clip_start,
        225,
        (clip_end - clip_start).max(1),
        117,
        0,
        [68, 50, 85, 255],
    );
    for column in (0..WAVE_WIDTH).step_by(4) {
        let time = start + span * column as u64 / WAVE_WIDTH as u64;
        let next = start + span * (column + 4) as u64 / WAVE_WIDTH as u64;
        let first = (time / 100) as usize;
        let last = ((next / 100) as usize + 1).min(waveform.peaks.len());
        let peak = waveform
            .peaks
            .get(first..last)
            .and_then(|bins| bins.iter().copied().max())
            .unwrap_or(0);
        let height = 3 + usize::from(peak) * 96 / 255;
        let x = LEFT + column;
        panel(
            &mut pixels,
            x,
            283 - height / 2,
            2,
            height,
            0,
            if (clip_start..clip_end).contains(&x) {
                LAVENDER
            } else {
                [126, 118, 139, 255]
            },
        );
    }
    for x in [clip_start, clip_end] {
        panel(&mut pixels, x, 225, 2, 117, 0, LAVENDER);
    }
    ringtone_text(&mut pixels, 33, 351, 175, &clip_time(start), MUTED, false);
    ringtone_text(&mut pixels, 329, 351, 150, &clip_time(end), MUTED, true);
    for (index, (y, title)) in [
        (425, "Start"),
        (502, "End"),
        (763, "Listen to clip"),
        (840, "Apply clip"),
    ]
    .into_iter()
    .enumerate()
    {
        let focused = index == trim.focus;
        panel(
            &mut pixels,
            20,
            y,
            472,
            62,
            12,
            if focused { LAVENDER } else { [65, 60, 78, 255] },
        );
        panel(
            &mut pixels,
            22,
            y + 2,
            468,
            58,
            10,
            if focused {
                [67, 49, 88, 255]
            } else {
                [39, 36, 50, 255]
            },
        );
        ringtone_text(&mut pixels, 39, y + 17, 275, tr(title), WHITE, false);
        if index < 2 {
            let ms = [trim.clip.start_ms, trim.clip.end_ms][index];
            ringtone_text(
                &mut pixels,
                321,
                y + 17,
                147,
                &clip_time(ms),
                LAVENDER,
                true,
            );
        }
    }
    let length = trim.clip.end_ms - trim.clip.start_ms;
    let duration = if portuguese() {
        format!("Duração  {},{:02} s", length / 1000, length % 1000 / 10)
    } else {
        format!("Duration  {}.{:02} s", length / 1000, length % 1000 / 10)
    };
    ringtone_text(&mut pixels, 26, 600, 459, &duration, MUTED, false);
    ringtone_text(
        &mut pixels,
        26,
        650,
        459,
        tr("Left/right adjusts position."),
        MUTED,
        false,
    );
    if let Some(status) = if list.previewing {
        Some("Playing preview.")
    } else {
        list.status
    } {
        ringtone_text(&mut pixels, 26, 929, 459, tr(status), LAVENDER, false);
    }
    finish_frame(pixels)
}

fn draw_ringtones(list: &Ringtones) -> Arc<Frame> {
    let name = list
        .selected
        .checked_sub(1)
        .and_then(|index| list.files.get(index))
        .map(|name| {
            std::path::Path::new(name)
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or(name)
        });
    if let (Some(trim), Some(name)) = (&list.trim, name) {
        return draw_ringtone_trim(list, trim, name);
    }
    const WHITE: [u8; 4] = [247, 247, 248, 255];
    const MUTED: [u8; 4] = [189, 185, 200, 255];
    const EDGE: [u8; 4] = [56, 57, 68, 255];
    let mut pixels = template(RINGTONES, RINGTONES_PT).to_vec();
    let person = wallpaper::protagonist();
    let active = person.and_then(ringtone_native::active_name);
    let count = list.files.len() + 1;
    for (row, index) in (list.first..count).take(RINGTONE_ROWS).enumerate() {
        let y = 101 + row * 87;
        let file = index.checked_sub(1).map(|index| list.files[index].as_str());
        let playing = person.is_some() && active.as_deref() == file;
        let focused = index == list.selected;
        let outline = if focused { 3 } else { 2 };
        panel(
            &mut pixels,
            19,
            y,
            474,
            72,
            14,
            if focused { LAVENDER } else { EDGE },
        );
        panel(
            &mut pixels,
            19 + outline,
            y + outline,
            474 - 2 * outline,
            72 - 2 * outline,
            14 - outline,
            if focused {
                [51, 43, 67, 255]
            } else {
                [35, 36, 45, 255]
            },
        );
        let title = file
            .and_then(|file| std::path::Path::new(file).file_stem()?.to_str())
            .unwrap_or_else(|| tr("Original ringtone"));
        ringtone_text(&mut pixels, 37, y + 22, 392, title, WHITE, false);
        let center = y + 36;
        panel(
            &mut pixels,
            441,
            center - 13,
            26,
            26,
            13,
            if playing {
                LAVENDER
            } else {
                [119, 112, 132, 255]
            },
        );
        panel(
            &mut pixels,
            443,
            center - 11,
            22,
            22,
            11,
            if focused {
                [51, 43, 67, 255]
            } else {
                [35, 36, 45, 255]
            },
        );
        if playing {
            panel(&mut pixels, 447, center - 7, 14, 14, 7, LAVENDER);
        }
    }
    let empty = list.files.is_empty();
    if empty {
        panel(&mut pixels, 19, 194, 474, 145, 14, EDGE);
        panel(&mut pixels, 21, 196, 470, 141, 12, [35, 36, 45, 255]);
        ringtone_text(
            &mut pixels,
            37,
            217,
            436,
            tr("No custom ringtones"),
            WHITE,
            false,
        );
        ringtone_text(
            &mut pixels,
            37,
            258,
            436,
            tr("Add MP3 or WAV files to"),
            MUTED,
            false,
        );
        ringtone_text(
            &mut pixels,
            37,
            289,
            436,
            "mods/BSVI/Ringtones",
            LAVENDER,
            false,
        );
    } else if count > RINGTONE_ROWS {
        let height = 681;
        let thumb = (height * RINGTONE_ROWS / count).max(16);
        let position = (height - thumb) * list.first / (count - RINGTONE_ROWS);
        panel(&mut pixels, 500, 101, 5, height, 2, EDGE);
        panel(&mut pixels, 500, 101 + position, 5, thumb, 2, LAVENDER);
    }
    if list.previewing && list.pending.is_none() {
        for (x, height) in [(28, 10), (35, 20), (42, 14), (49, 8)] {
            panel(&mut pixels, x, 869 - height / 2, 3, height, 1, LAVENDER);
        }
        ringtone_text(
            &mut pixels,
            62,
            855,
            426,
            tr("Playing preview…"),
            LAVENDER,
            false,
        );
    } else if let Some(status) = list.status {
        ringtone_text(&mut pixels, 24, 855, 464, tr(status), LAVENDER, false);
    }
    let (action, hint) = if empty {
        ("Back · BSVI menu", "")
    } else {
        (
            if list.selected == 0 {
                "Confirm · Restore original"
            } else {
                "Confirm · Ringtone options"
            },
            "Custom audio plays in the Dreamy slot.",
        )
    };
    ringtone_text(&mut pixels, 24, 929, 464, tr(action), WHITE, false);
    if !hint.is_empty() {
        ringtone_text(&mut pixels, 24, 968, 464, tr(hint), MUTED, false);
    }
    let frame = finish_frame(pixels);
    if let (Some(adjust), Some(name)) = (list.actions, name) {
        if list.pending.is_none() && list.status.is_none() {
            return draw_actions(frame, name, adjust, true);
        }
    }
    frame
}

fn ringtone_text(
    pixels: &mut [u8],
    x: usize,
    y: usize,
    width: usize,
    text: &str,
    color: [u8; 4],
    centered: bool,
) {
    if let Some(mask) = crate::unicode_text::mask(text, width, centered) {
        paint_text_mask(pixels, x, y, width, &mask, color);
    } else {
        label(pixels, x + width / 2, y, text, width / 16);
    }
}

fn paint_text_mask(
    pixels: &mut [u8],
    x: usize,
    y: usize,
    width: usize,
    mask: &[u8],
    color: [u8; 4],
) {
    for (row, line) in mask.chunks_exact(width).enumerate() {
        for (column, &alpha) in line.iter().enumerate() {
            let offset = ((y + row) * WIDTH + x + column) * 4;
            let alpha = u16::from(alpha);
            for (sample, target) in pixels[offset..offset + 3].iter_mut().zip(color) {
                *sample =
                    ((u16::from(*sample) * (255 - alpha) + u16::from(target) * alpha) / 255) as u8;
            }
        }
    }
}

fn draw_language_select(pixels: &mut [u8], focus: Option<usize>) {
    const SYMBOLS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/language-symbols.rgba"));
    let symbol = |pixels: &mut [u8], choice: usize, x: usize, y: usize| {
        let start = choice * 32 * 24 * 4;
        for (index, rgba) in SYMBOLS[start..start + 32 * 24 * 4]
            .chunks_exact(4)
            .enumerate()
        {
            if rgba[3] != 0 {
                put(
                    pixels,
                    x + index % 32,
                    y + index / 32,
                    rgba.try_into().unwrap(),
                );
            }
        }
    };
    let language_label = |pixels: &mut [u8], choice: usize, center: usize| {
        let name = crate::locale::name(choice);
        if let Some(mask) = crate::unicode_text::mask_sized(name, 178, false, 21) {
            let mut rows = mask.chunks_exact(178);
            let visible = |row: &[u8]| row.iter().any(|&alpha| alpha != 0);
            if let (Some(top), Some(bottom)) =
                (rows.clone().position(visible), rows.rposition(visible))
            {
                let glyphs = &mask[top * 178..(bottom + 1) * 178];
                paint_text_mask(
                    pixels,
                    263,
                    center - (bottom - top + 1) / 2,
                    178,
                    glyphs,
                    [247; 4],
                );
            }
        } else {
            ringtone_text(pixels, 263, center - 14, 178, name, [247; 4], false);
        }
    };
    let active = crate::locale::choice();
    panel(
        pixels,
        202,
        537,
        275,
        48,
        9,
        if focus.is_some() {
            LAVENDER
        } else {
            [81, 71, 96, 255]
        },
    );
    panel(
        pixels,
        204,
        539,
        271,
        44,
        7,
        if focus.is_some() {
            [51, 43, 67, 255]
        } else {
            [32, 33, 42, 255]
        },
    );
    symbol(pixels, active, 218, 548);
    language_label(pixels, active, 560);
    draw_select_chevron(pixels, 537, focus.is_some());
    let Some(focus) = focus else { return };
    panel(pixels, 202, 590, 275, 170, 10, [81, 71, 96, 255]);
    panel(pixels, 203, 591, 273, 168, 9, [35, 36, 45, 255]);
    for choice in 0..crate::locale::CHOICES {
        let y = 596 + choice * 52;
        let color = if choice == focus {
            panel(pixels, 207, y, 265, 51, 7, LAVENDER);
            let color = [51, 43, 67, 255];
            panel(pixels, 209, y + 2, 261, 47, 5, color);
            color
        } else {
            [35, 36, 45, 255]
        };
        symbol(pixels, choice, 218, y + 13);
        language_label(pixels, choice, y + 25);
        panel(
            pixels,
            443,
            y + 18,
            15,
            15,
            7,
            if choice == active {
                LAVENDER
            } else {
                [140, 132, 154, 255]
            },
        );
        panel(pixels, 445, y + 20, 11, 11, 5, color);
        if choice == active {
            panel(pixels, 447, y + 22, 7, 7, 3, LAVENDER);
        }
    }
}

fn release_label(tag: &str) -> String {
    format!("v{} {}", tag.trim_start_matches('v'), tr("available"))
}

fn centered_row_text(
    pixels: &mut [u8],
    x: usize,
    middle: usize,
    width: usize,
    text: &str,
    size: usize,
    color: [u8; 4],
) {
    if let Some(mask) = crate::unicode_text::mask_sized(text, width, false, size) {
        let mut rows = mask.chunks_exact(width);
        let visible = |row: &[u8]| row.iter().any(|&alpha| alpha != 0);
        if let (Some(first), Some(last)) = (rows.clone().position(visible), rows.rposition(visible))
        {
            let ink = &mask[first * width..(last + 1) * width];
            paint_text_mask(
                pixels,
                x,
                middle.saturating_sub((last - first + 1) / 2),
                width,
                ink,
                color,
            );
        }
    } else {
        ringtone_text(
            pixels,
            x,
            middle.saturating_sub(14),
            width,
            text,
            color,
            false,
        );
    }
}

fn menu_icon(pixels: &mut [u8], x: usize, y: usize, index: usize, color: [u8; 4]) {
    const ICONS: &[u8; 24 * 24 * 5] = include_bytes!(concat!(env!("OUT_DIR"), "/menu-icons.bin"));
    let start = index * 24 * 24;
    paint_text_mask(pixels, x, y, 24, &ICONS[start..start + 24 * 24], color);
}

fn draw_select_chevron(pixels: &mut [u8], top: usize, expanded: bool) {
    for offset in 0..8 {
        let y = top + if expanded { 20 + offset } else { 27 - offset };
        for thickness in 0..2 {
            put(pixels, 452 - offset, y + thickness, LAVENDER);
            put(pixels, 452 + offset, y + thickness, LAVENDER);
        }
    }
}

fn draw_settings(
    selected: usize,
    draft: Option<u8>,
    language_focus: Option<usize>,
    rotation_focus: Option<usize>,
    update: &UpdateStatus,
) -> Arc<Frame> {
    let mut pixels = template(SETTINGS, SETTINGS_PT).to_vec();
    let settings = wallpaper::settings();
    for (index, top) in [141, 224, 307, 390, 525].into_iter().enumerate() {
        if index == selected && language_focus.is_none() && rotation_focus.is_none() {
            for y in 0..72 {
                for x in 0..474 {
                    if rounded(x, y, 474, 72, 13)
                        && (x < 3
                            || y < 3
                            || x >= 471
                            || y >= 69
                            || !rounded(x - 3, y - 3, 468, 66, 10))
                    {
                        put(&mut pixels, 19 + x, top + y, LAVENDER);
                    }
                }
            }
        }
        if index == 4 {
            draw_language_select(&mut pixels, language_focus);
            continue;
        }
        if index == 3 {
            panel(&mut pixels, 202, 402, 275, 48, 9, [81, 71, 96, 255]);
            panel(&mut pixels, 204, 404, 271, 44, 7, [32, 33, 42, 255]);
            centered_row_text(
                &mut pixels,
                216,
                426,
                227,
                tr(settings.rotation.label()),
                23,
                [247; 4],
            );
            draw_select_chevron(&mut pixels, 402, rotation_focus.is_some());
            continue;
        }
        if index == 2 {
            let value = draft.unwrap_or(settings.blur);
            let length = usize::from(value) * 109 / 100;
            panel(&mut pixels, 309, top + 32, 109, 8, 4, [88, 82, 99, 255]);
            if length > 0 {
                panel(&mut pixels, 309, top + 32, length, 8, 4, LAVENDER);
            }
            panel(&mut pixels, 302 + length, top + 29, 14, 14, 7, [247; 4]);
            ringtone_text(
                &mut pixels,
                424,
                top + 22,
                56,
                &format!("{value}%"),
                [247; 4],
                true,
            );
            continue;
        }
        let on = if index == 0 {
            settings.enabled
        } else {
            settings.animate_gifs
        };
        panel(
            &mut pixels,
            399,
            top + 19,
            74,
            34,
            17,
            if on {
                [155, 114, 213, 255]
            } else {
                [92, 86, 104, 255]
            },
        );
        panel(
            &mut pixels,
            if on { 439 } else { 405 },
            top + 23,
            26,
            26,
            13,
            [247; 4],
        );
    }
    if selected == 2 {
        ringtone_text(
            &mut pixels,
            24,
            920,
            464,
            tr("Left/right adjusts. Confirm."),
            [189, 185, 200, 255],
            false,
        );
    }
    if language_focus.is_none() && rotation_focus.is_none() {
        let (text, detail, icon, icon_color) = match update {
            UpdateStatus::Available(tag) => {
                ("View update", Some(release_label(tag)), "↗", LAVENDER)
            }
            UpdateStatus::Current => (
                "You're on the latest version",
                Some(format!("v{}", env!("BSVI_INSTALLED_VERSION"))),
                "✓",
                [173, 225, 192, 255],
            ),
            UpdateStatus::Checking => ("Checking for updates…", None, "⟳", LAVENDER),
            UpdateStatus::Unavailable => (
                "Couldn't check for updates",
                None,
                "⟳",
                [156, 144, 175, 255],
            ),
        };
        let focused = selected == 5;
        panel(
            &mut pixels,
            19,
            608,
            474,
            77,
            13,
            if focused { [247; 4] } else { [61, 57, 73, 255] },
        );
        panel(
            &mut pixels,
            22,
            611,
            468,
            71,
            10,
            if focused {
                [51, 43, 67, 255]
            } else {
                [38, 38, 48, 255]
            },
        );
        centered_row_text(
            &mut pixels,
            38,
            if detail.is_some() { 634 } else { 646 },
            380,
            tr(text),
            24,
            [247; 4],
        );
        centered_row_text(&mut pixels, 442, 646, 39, icon, 28, icon_color);
        if let Some(detail) = detail {
            centered_row_text(&mut pixels, 38, 659, 380, &detail, 20, LAVENDER);
        }
    }
    if let Some(focus) = rotation_focus {
        panel(&mut pixels, 202, 455, 275, 161, 10, [81, 71, 96, 255]);
        panel(&mut pixels, 204, 457, 271, 157, 8, [35, 36, 45, 255]);
        for (index, mode) in wallpaper::Rotation::OPTIONS.into_iter().enumerate() {
            let y = 461 + index * 50;
            if index == focus {
                panel(&mut pixels, 208, y, 263, 48, 7, LAVENDER);
                panel(&mut pixels, 210, y + 2, 259, 44, 5, [51, 43, 67, 255]);
            }
            centered_row_text(
                &mut pixels,
                219,
                y + 24,
                211,
                tr(mode.label()),
                23,
                [247; 4],
            );
            if mode == settings.rotation {
                centered_row_text(&mut pixels, 441, y + 24, 27, "✓", 24, LAVENDER);
            }
        }
    }
    finish_frame(pixels)
}

fn draw_update_panel(base: Arc<Frame>, state: &UpdatePanel) -> Arc<Frame> {
    use update::Install;

    let mut pixels = base.rgba.clone();
    for pixel in pixels.chunks_exact_mut(4) {
        for channel in &mut pixel[..3] {
            *channel /= 2;
        }
    }
    let height = match (state.confirm, state.install) {
        (true, _) => 274,
        (_, Install::Downloading(_) | Install::Ready) => 264,
        _ => 432,
    };
    let y = (1024 - height) / 2;
    panel(&mut pixels, 20, y, 472, height, 16, [102, 84, 128, 255]);
    panel(
        &mut pixels,
        22,
        y + 2,
        468,
        height - 4,
        14,
        [39, 37, 53, 255],
    );
    let warning = |pixels: &mut [u8], x, top| paint_indicator(pixels, x, top, ANIMATION_WARNING);
    if state.confirm {
        warning(&mut pixels, 38, y + 15);
        centered_row_text(
            &mut pixels,
            86,
            y + 34,
            382,
            tr("Experimental update"),
            27,
            [247; 4],
        );
        ringtone_text(
            &mut pixels,
            42,
            y + 78,
            428,
            tr("The update installs after you close"),
            [247; 4],
            true,
        );
        ringtone_text(
            &mut pixels,
            42,
            y + 110,
            428,
            tr("the game. You can also use GitHub."),
            [247; 4],
            true,
        );
        update_buttons(
            &mut pixels,
            y + 183,
            ["Cancel", "Continue"],
            state.focus == 1,
            true,
        );
    } else {
        let title = format!("BetterSettings v{}", state.tag.trim_start_matches('v'));
        ringtone_text(&mut pixels, 42, y + 20, 428, &title, [247; 4], true);
        match state.install {
            Install::Downloading(percent) => {
                ringtone_text(
                    &mut pixels,
                    42,
                    y + 78,
                    428,
                    tr("Downloading update…"),
                    [247; 4],
                    true,
                );
                panel(&mut pixels, 48, y + 126, 416, 18, 9, [76, 69, 91, 255]);
                let fill = 416 * usize::from(percent) / 100;
                if fill > 0 {
                    panel(&mut pixels, 48, y + 126, fill, 18, 8, LAVENDER);
                }
                label(&mut pixels, 256, y + 154, &format!("{percent}%"), 13);
                ringtone_text(
                    &mut pixels,
                    42,
                    y + 207,
                    428,
                    tr("You can keep playing."),
                    [210, 201, 229, 255],
                    true,
                );
            }
            Install::Ready => {
                let message = if cfg!(feature = "simulate-update") {
                    ["Simulation complete", "No files were changed."]
                } else {
                    ["Update ready", "Close the game to install."]
                };
                ringtone_text(
                    &mut pixels,
                    42,
                    y + 76,
                    428,
                    tr(message[0]),
                    [173, 225, 192, 255],
                    true,
                );
                ringtone_text(
                    &mut pixels,
                    42,
                    y + 111,
                    428,
                    tr(message[1]),
                    [247; 4],
                    true,
                );
                panel(&mut pixels, 48, y + 175, 416, 63, 12, LAVENDER);
                panel(&mut pixels, 51, y + 178, 410, 57, 9, [72, 52, 109, 255]);
                ringtone_text(
                    &mut pixels,
                    58,
                    y + 192,
                    396,
                    tr("Back to game"),
                    [247; 4],
                    true,
                );
            }
            _ => {
                let installed = format!("{} v{}", tr("Installed:"), env!("BSVI_INSTALLED_VERSION"));
                ringtone_text(&mut pixels, 42, y + 57, 428, &installed, LAVENDER, true);
                let heading = if state.install == Install::Failed {
                    "Update failed. Try again or use GitHub."
                } else {
                    "What's new"
                };
                centered_row_text(&mut pixels, 41, y + 108, 430, tr(heading), 22, [247; 4]);
                panel(&mut pixels, 39, y + 132, 434, 202, 9, [29, 28, 40, 255]);
                if state.notes.is_empty() {
                    let text = if state.pending.is_some() {
                        "Loading release notes…"
                    } else {
                        "No release notes."
                    };
                    centered_row_text(&mut pixels, 52, y + 154, 394, tr(text), 22, [247; 4]);
                }
                for (i, line) in state
                    .notes
                    .iter()
                    .skip(state.scroll)
                    .take(UPDATE_LINES)
                    .enumerate()
                {
                    centered_row_text(&mut pixels, 52, y + 150 + i * 31, 394, line, 22, [247; 4]);
                }
                if state.notes.len() > UPDATE_LINES {
                    let thumb = (186 * UPDATE_LINES / state.notes.len()).max(18);
                    let offset = (186 - thumb) * state.scroll / (state.notes.len() - UPDATE_LINES);
                    panel(&mut pixels, 457, y + 140, 5, 186, 2, [75, 67, 91, 255]);
                    panel(&mut pixels, 457, y + 140 + offset, 5, thumb, 2, LAVENDER);
                }
                update_buttons(
                    &mut pixels,
                    y + 348,
                    ["GitHub", "Update"],
                    state.focus == 1,
                    false,
                );
            }
        }
    }
    finish_frame(pixels)
}

fn update_buttons(pixels: &mut [u8], top: usize, labels: [&str; 2], right: bool, warning: bool) {
    for (index, (x, title)) in [39, 264].into_iter().zip(labels).enumerate() {
        let focused = (index == 1) == right;
        let background = match (index == 1 && warning, focused) {
            (true, true) => [151, 62, 83, 255],
            (true, false) => [118, 52, 72, 255],
            (false, true) => [86, 62, 126, 255],
            (false, false) => [46, 43, 60, 255],
        };
        let border = if focused { LAVENDER } else { [81, 71, 96, 255] };
        panel(pixels, x, top, 209, 62, 11, border);
        panel(pixels, x + 2, top + 2, 205, 58, 9, background);
        ringtone_text(pixels, x + 10, top + 17, 189, tr(title), [247; 4], true);
    }
}

fn draw_import_tile(pixels: &mut [u8], x: usize, focused: bool) {
    if focused {
        panel(pixels, x, 0, CARD_WIDTH, CARD_HEIGHT, 16, [247; 4]);
    }
    let inset = if focused { 4 } else { 0 };
    panel(
        pixels,
        x + inset,
        inset,
        CARD_WIDTH - 2 * inset,
        CARD_HEIGHT - 2 * inset,
        14,
        [49, 39, 63, 255],
    );
    let middle = x + CARD_WIDTH / 2;
    panel(pixels, middle - 34, 197, 68, 10, 5, LAVENDER);
    panel(pixels, middle - 5, 168, 10, 68, 5, LAVENDER);
    label(pixels, middle, 367, tr("Add from URL"), 13);
}

fn draw_actions(base: Arc<Frame>, name: &str, adjust: bool, ringtone: bool) -> Arc<Frame> {
    let mut pixels = base.rgba.clone();
    panel(&mut pixels, 0, 809, 512, 215, 0, [29, 28, 37, 255]);
    panel(&mut pixels, 20, 811, 472, 1, 0, [79, 74, 92, 255]);
    label(&mut pixels, 256, 824, name, 28);
    let edit = if ringtone {
        "Adjust clip"
    } else {
        "Adjust crop"
    };
    for (index, title) in ["Apply", edit].into_iter().enumerate() {
        let y = 861 + 70 * index;
        let focused = (index == 1) == adjust;
        let outline = if focused {
            [224, 202, 255, 255]
        } else {
            [79, 75, 92, 255]
        };
        let background = if focused {
            [70, 53, 94, 255]
        } else {
            [43, 41, 53, 255]
        };
        panel(&mut pixels, 22, y, 468, 62, 12, outline);
        panel(&mut pixels, 24, y + 2, 464, 58, 10, background);
        panel(&mut pixels, 37, y + 10, 42, 42, 21, [28, 26, 37, 255]);
        if index == 1 && ringtone {
            for (offset, height) in [(0, 9), (5, 17), (10, 23), (15, 15), (20, 8)] {
                panel(
                    &mut pixels,
                    48 + offset,
                    y + 31 - height / 2,
                    2,
                    height,
                    1,
                    LAVENDER,
                );
            }
        } else {
            original_wallpaper_icon(&mut pixels, y, index);
        }
        let text = tr(title);
        label(&mut pixels, 93 + text.chars().count() * 8, y + 17, text, 22);
    }
    finish_frame(pixels)
}

fn original_wallpaper_icon(pixels: &mut [u8], y: usize, index: usize) {
    if index == 0 {
        for x in 48..69 {
            let center = if x < 55 {
                y + 31 + (x - 48)
            } else {
                y + 38 - (x - 55)
            };
            panel(pixels, x, center, 1, 3, 0, LAVENDER);
        }
    } else {
        // A crop glyph made of two overlapping right angles.
        panel(pixels, 48, y + 19, 3, 20, 0, LAVENDER);
        panel(pixels, 48, y + 36, 19, 3, 0, LAVENDER);
        panel(pixels, 52, y + 23, 15, 3, 0, LAVENDER);
        panel(pixels, 64, y + 23, 3, 20, 0, LAVENDER);
    }
}

fn draw_wallpaper_actions(
    base: Arc<Frame>,
    item: Option<&Wallpaper>,
    action: WallpaperAction,
    error: Option<&str>,
) -> Arc<Frame> {
    let mut pixels = base.rgba.clone();
    let dim = |pixels: &mut [u8]| {
        for pixel in pixels.chunks_exact_mut(4) {
            for channel in &mut pixel[..3] {
                *channel /= 2;
            }
        }
    };
    if let WallpaperAction::Delete(focus) = action {
        dim(&mut pixels);
        panel(&mut pixels, 16, 385, 480, 236, 15, [52, 47, 69, 255]);
        ringtone_text(
            &mut pixels,
            30,
            407,
            452,
            tr("Delete wallpaper?"),
            [247; 4],
            true,
        );
        ringtone_text(
            &mut pixels,
            30,
            450,
            452,
            tr("The file will be permanently removed."),
            [211, 201, 224, 255],
            true,
        );
        action_buttons(&mut pixels, 530, ["Cancel", "Delete"], focus);
        panel(&mut pixels, 265, 533, 222, 61, 10, [118, 52, 72, 255]);
        label(&mut pixels, 376, 549, tr("Delete"), 13);
        return finish_frame(pixels);
    }
    let manage = matches!(action, WallpaperAction::Manage(_));
    let (rows, selected, title) = if let WallpaperAction::Manage(selected) = action {
        dim(&mut pixels);
        let favorite = if item.is_some_and(wallpaper::is_favorite) {
            "Remove from favorites"
        } else {
            "Add to favorites"
        };
        ([favorite, "Delete", "Back"], selected, tr("More options"))
    } else {
        (
            ["Apply", "Adjust crop", "More options"],
            match action {
                WallpaperAction::Apply => 0,
                WallpaperAction::Crop => 1,
                _ => 2,
            },
            item.map_or("", |item| item.name.as_str()),
        )
    };
    panel(&mut pixels, 0, 743, 512, 281, 12, [29, 28, 37, 255]);
    ringtone_text(
        &mut pixels,
        25,
        755,
        462,
        error.map(tr).unwrap_or(title),
        [247; 4],
        true,
    );
    for (index, text) in rows.into_iter().enumerate() {
        let y = 798 + index * 71;
        let focused = index == selected;
        panel(
            &mut pixels,
            22,
            y,
            468,
            62,
            12,
            if focused { LAVENDER } else { [79, 75, 92, 255] },
        );
        panel(
            &mut pixels,
            24,
            y + 2,
            464,
            58,
            10,
            if focused {
                [70, 53, 94, 255]
            } else {
                [43, 41, 53, 255]
            },
        );
        panel(&mut pixels, 37, y + 10, 42, 42, 21, [28, 26, 37, 255]);
        if manage {
            let color = if index == 1 {
                [245, 122, 147, 255]
            } else {
                LAVENDER
            };
            menu_icon(&mut pixels, 46, y + 19, index + 1, color);
        } else if index < 2 {
            original_wallpaper_icon(&mut pixels, y, index);
        } else {
            menu_icon(&mut pixels, 46, y + 19, 0, LAVENDER);
        }
        centered_row_text(&mut pixels, 95, y + 31, 374, tr(text), 24, [247; 4]);
    }
    finish_frame(pixels)
}
fn action_buttons(pixels: &mut [u8], y: usize, titles: [&str; 2], right: bool) {
    for (i, (x, title)) in [22, 262].into_iter().zip(titles).enumerate() {
        let selected = (i == 1) == right;
        panel(
            pixels,
            x,
            y,
            228,
            67,
            12,
            if selected {
                [248; 4]
            } else {
                [89, 75, 106, 255]
            },
        );
        panel(
            pixels,
            x + 3,
            y + 3,
            222,
            61,
            10,
            if selected {
                [112, 76, 154, 255]
            } else {
                [39, 35, 48, 255]
            },
        );
        label(pixels, x + 114, y + 19, tr(title), 13);
    }
}
fn draw_editor(editor: &Editor) -> Arc<Frame> {
    let mut pixels = vec![0; 512 * 1024 * 4];
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.copy_from_slice(&BACKGROUND);
    }
    label(&mut pixels, 256, 36, tr("Adjust crop"), 28);
    label(&mut pixels, 41, 36, "<", 1);
    if let Some(image) = &editor.image {
        const X: i32 = 98;
        const Y: i32 = 103;
        const W: i32 = 316;
        const H: i32 = 632;
        let [cx, cy, cw, ch] = editor.crop.rectangle(image.width, image.height);
        for y in Y - 18..Y + H + 18 {
            for x in 16..496 {
                let sx = cx as f32 + (x - X) as f32 * cw as f32 / W as f32;
                let sy = cy as f32 + (y - Y) as f32 * ch as f32 / H as f32;
                if sx >= 0. && sy >= 0. && sx < image.width as f32 && sy < image.height as f32 {
                    let offset = (sy as usize * image.width as usize + sx as usize) * 4;
                    let mut color: [u8; 4] = image.pixels[offset..offset + 4].try_into().unwrap();
                    if x < X || x >= X + W || y < Y || y >= Y + H {
                        for c in &mut color[..3] {
                            *c /= 3;
                        }
                    } else if x == X + W / 3
                        || x == X + 2 * W / 3
                        || y == Y + H / 3
                        || y == Y + 2 * H / 3
                    {
                        for c in &mut color[..3] {
                            *c = ((u16::from(*c) + 215) / 2) as u8;
                        }
                    }
                    put(&mut pixels, x as usize, y as usize, color);
                }
            }
        }
        let (x, y, w, h) = (X as usize, Y as usize, W as usize, H as usize);
        for col in x..x + w {
            put(&mut pixels, col, y, LAVENDER);
            put(&mut pixels, col, y + h - 1, LAVENDER);
        }
        for row in y..y + h {
            put(&mut pixels, x, row, LAVENDER);
            put(&mut pixels, x + w - 1, row, LAVENDER);
        }
        label(&mut pixels, 256, 763, tr("Stick / arrows: Move"), 29);
        label(
            &mut pixels,
            256,
            799,
            &format!("LT / RT or +/-: Zoom {}%", editor.crop.zoom),
            30,
        );
        label(&mut pixels, 256, 836, tr("D-pad L/R or Tab: Buttons"), 29);
        action_buttons(
            &mut pixels,
            927,
            ["Reset", "Save crop"],
            editor.save_focused,
        );
    }
    if let Some(message) = editor.status {
        label(&mut pixels, 256, 878, tr(message), 29);
    } else if editor.image.is_none() {
        label(&mut pixels, 256, 428, tr("Loading original image..."), 30);
    }
    finish_frame(pixels)
}

fn draw_prompt(base: Arc<Frame>, prompt: &Prompt) -> Arc<Frame> {
    let mut pixels = base.rgba.clone();
    for p in pixels.chunks_exact_mut(4) {
        for c in &mut p[..3] {
            *c /= 2;
        }
    }
    panel(&mut pixels, 19, 300, 474, 374, 22, [39, 35, 48, 255]);
    label(&mut pixels, 256, 323, tr("Import from URL"), 27);
    label(&mut pixels, 256, 368, tr("Paste a direct HTTPS link"), 28);
    label(&mut pixels, 256, 398, tr("to a PNG, JPEG or GIF."), 28);
    let field_color = if prompt.focus == 0 {
        LAVENDER
    } else {
        [95, 87, 112, 255]
    };
    panel(&mut pixels, 39, 445, 434, 58, 9, field_color);
    panel(&mut pixels, 41, 447, 430, 54, 8, BACKGROUND);
    let input = if prompt.url.is_empty() {
        "https://...".to_owned()
    } else if prompt.url.chars().count() > 25 {
        let tail: String = prompt
            .url
            .chars()
            .rev()
            .take(22)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        format!("...{tail}")
    } else {
        prompt.url.clone()
    };
    label(&mut pixels, 256, 460, &input, 25);
    let status = if prompt.pending.is_some() {
        "Downloading image..."
    } else {
        prompt.status.unwrap_or("Up to 32 MB")
    };
    let status = tr(status);
    if let Some((at, _)) = status.char_indices().nth(28) {
        let split = status[..at].rfind(' ').unwrap_or(at);
        label(&mut pixels, 256, 516, &status[..split], 28);
        label(&mut pixels, 256, 542, status[split..].trim_start(), 28);
    } else {
        label(&mut pixels, 256, 529, status, 28);
    }
    for (index, x, text) in [(1, 40, "Cancel"), (2, 263, "Import")] {
        if prompt.focus == index {
            panel(&mut pixels, x, 586, 209, 62, 13, [247; 4]);
        }
        let enabled = index == 1 || (!prompt.url.trim().is_empty() && prompt.pending.is_none());
        panel(
            &mut pixels,
            x + 3,
            589,
            203,
            56,
            10,
            if index == 2 && enabled {
                [119, 80, 167, 255]
            } else {
                [59, 54, 70, 255]
            },
        );
        label(&mut pixels, x + 105, 603, tr(text), 12);
    }
    finish_frame(pixels)
}

fn draw_card(
    pixels: &mut [u8],
    x: usize,
    item: &Wallpaper,
    focused: bool,
    applied: bool,
    frame: Option<usize>,
) {
    let (source, width, height) = match frame {
        Some(index) => (
            &item.animation[index].0,
            crate::import_image::GIF_WIDTH,
            crate::import_image::GIF_HEIGHT,
        ),
        None => (&item.pixels, wallpaper::WIDTH, wallpaper::HEIGHT),
    };
    photo(pixels, source, width, height, x);
    for y in 348..CARD_HEIGHT {
        for px in 0..CARD_WIDTH {
            if rounded(px, y, CARD_WIDTH, CARD_HEIGHT, 16) {
                let offset = (y * WIDTH + x + px) * 4;
                let brightness = 100 - (y - 348);
                for c in &mut pixels[offset..offset + 3] {
                    *c = (usize::from(*c) * brightness / 100) as u8;
                }
            }
        }
    }
    label(pixels, x + CARD_WIDTH / 2, 367, &item.name, 13);
    if focused {
        for y in 0..CARD_HEIGHT {
            for px in 0..CARD_WIDTH {
                if rounded(px, y, CARD_WIDTH, CARD_HEIGHT, 16)
                    && (px < 4
                        || y < 4
                        || px >= CARD_WIDTH - 4
                        || y >= CARD_HEIGHT - 4
                        || !rounded(px - 4, y - 4, CARD_WIDTH - 8, CARD_HEIGHT - 8, 12))
                {
                    put(pixels, x + px, y, [247, 247, 248, 255]);
                }
            }
        }
    }
    let favorite = include_bytes!(concat!(env!("OUT_DIR"), "/favorite-indicator.rgba"));
    let active = include_bytes!(concat!(env!("OUT_DIR"), "/active-indicator.rgba"));
    let badges = [
        (item.animation.len() > 1).then_some(ANIMATION_WARNING),
        (item.warning && item.crop.is_none()).then_some(CROP_WARNING),
        wallpaper::is_favorite(item).then_some(favorite),
    ];
    for (index, badge) in badges.into_iter().flatten().enumerate() {
        draw_indicator(pixels, x + 12 + index * 48, badge);
    }
    if applied {
        draw_indicator(pixels, x + CARD_WIDTH - 52, active);
    }
}

fn draw_indicator(pixels: &mut [u8], left: usize, badge: &[u8; 40 * 38 * 4]) {
    paint_indicator(pixels, left, 12, badge);
}

fn paint_indicator(pixels: &mut [u8], left: usize, top: usize, badge: &[u8; 40 * 38 * 4]) {
    for (index, rgba) in badge.chunks_exact(4).enumerate() {
        let dst = ((top + index / 40) * WIDTH + left + index % 40) * 4;
        let alpha = u16::from(rgba[3]);
        for (output, &ink) in pixels[dst..dst + 3].iter_mut().zip(rgba) {
            *output = ((u16::from(ink) * alpha + u16::from(*output) * (255 - alpha)) / 255) as u8;
        }
    }
}

fn finish_frame(pixels: Vec<u8>) -> Arc<Frame> {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    pixels.hash(&mut hash);
    Arc::new(Frame {
        number: hash.finish(),
        rgba: pixels,
        regions: Box::new([[0, 0, 512, 1024]]),
    })
}

fn shortcut_frame(selected: bool) -> Arc<Frame> {
    static ROWS: [std::sync::OnceLock<Arc<Frame>>; 2] = [const { std::sync::OnceLock::new() }; 2];
    ROWS[usize::from(selected)]
        .get_or_init(|| {
            const X: usize = 26;
            const Y: usize = 622;
            const WIDTH: usize = 459;
            const HEIGHT: usize = 72;
            let mut pixels = vec![0; 512 * 1024 * 4];
            panel(&mut pixels, X, Y, WIDTH, HEIGHT, 0, [238, 241, 241, 255]);
            let (inset, border) = if selected {
                (3, [112, 149, 228, 255])
            } else {
                (1, [241, 243, 244, 255])
            };
            panel(&mut pixels, X, Y, WIDTH, HEIGHT, 10, border);
            panel(
                &mut pixels,
                X + inset,
                Y + inset,
                WIDTH - 2 * inset,
                HEIGHT - 2 * inset,
                10 - inset,
                [255, 255, 255, 255],
            );
            let label = concat!("better_settings_v", env!("BSVI_INSTALLED_VERSION"));
            let label = label.trim_end_matches("-dev");
            if let Some(mask) = crate::unicode_text::mask_sized(label, 379, false, 32) {
                paint_text_mask(&mut pixels, 44, Y + 9, 379, &mask, [51, 58, 59, 255]);
            } else {
                ringtone_text(
                    &mut pixels,
                    44,
                    Y + 22,
                    379,
                    label,
                    [51, 58, 59, 255],
                    false,
                );
            }
            let arrow = [72, 120, 222, 255];
            for step in 0..13 {
                panel(&mut pixels, 445 + step, Y + 22 + step, 3, 3, 0, arrow);
                panel(&mut pixels, 445 + step, Y + 46 - step, 3, 3, 0, arrow);
            }
            let mut regions = vec![[X as u32, Y as u32, (X + WIDTH) as u32, (Y + HEIGHT) as u32]];
            if selected {
                // The game still owns the cloner row. Replace only its focus perimeter.
                // Also cover the lower fringe of the native focus stroke, up to our row.
                panel(&mut pixels, 20, 514, 471, Y - 514, 0, [238, 241, 241, 255]);
                panel(&mut pixels, 25, 518, 462, 82, 14, [241, 243, 244, 255]);
                panel(&mut pixels, 26, 519, 460, 80, 13, [255, 255, 255, 255]);
                regions.extend([
                    [20, 514, 491, 536],
                    [20, 582, 491, Y as u32],
                    [20, 536, 30, 582],
                    [480, 536, 491, 582],
                ]);
            }
            let mut frame = finish_frame(pixels);
            Arc::get_mut(&mut frame).unwrap().regions = regions.into_boxed_slice();
            frame
        })
        .clone()
}
fn rounded(x: usize, y: usize, w: usize, h: usize, r: usize) -> bool {
    // Measure from pixel centers. A circle (diameter == side) has
    // a single center line, so the clamp bounds can meet but never invert.
    let radius = 2 * r.min(w / 2).min(h / 2);
    let x = 2 * x + 1;
    let y = 2 * y + 1;
    let dx = x.abs_diff(x.clamp(radius, 2 * w - radius));
    let dy = y.abs_diff(y.clamp(radius, 2 * h - radius));
    dx * dx + dy * dy <= radius * radius
}
fn put(pixels: &mut [u8], x: usize, y: usize, color: [u8; 4]) {
    let offset = (y * WIDTH + x) * 4;
    pixels[offset..offset + 4].copy_from_slice(&color);
}
fn photo(pixels: &mut [u8], source: &[u8], width: usize, height: usize, x: usize) {
    let (w, h) = (CARD_WIDTH, CARD_HEIGHT);
    let source_width = width.min(w * height / h);
    let source_height = height.min(h * width / w);
    for py in 0..h {
        for px in 0..w {
            if !rounded(px, py, w, h, 16) {
                continue;
            }
            let sx = (width - source_width) / 2 + px * source_width / w;
            let sy = (height - source_height) / 2 + py * source_height / h;
            let offset = (sy * width + sx) * 4;
            put(
                pixels,
                x + px,
                py,
                source[offset..offset + 4].try_into().unwrap(),
            );
        }
    }
}
fn label(pixels: &mut [u8], center: usize, y: usize, text: &str, capacity: usize) {
    if text.chars().any(|glyph| glyph as u32 > 255) {
        let width = (capacity * 16).min(2 * center.min(WIDTH - center));
        if let Some(mask) = crate::unicode_text::mask(text, width, true) {
            let left = center - width / 2;
            for (row, alpha_row) in mask.chunks_exact(width).enumerate() {
                for (column, &alpha) in alpha_row.iter().enumerate() {
                    let offset = ((y + row) * WIDTH + left + column) * 4;
                    blend_glyph(&mut pixels[offset..offset + 3], u16::from(alpha));
                }
            }
            return;
        }
    }
    let mut glyphs: Vec<char> = text.chars().take(capacity + 1).collect();
    if glyphs.len() > capacity {
        glyphs.truncate(capacity - 3);
        glyphs.extend(['.'; 3]);
    }
    let left = center.saturating_sub(glyphs.len() * 8);
    for (index, glyph) in glyphs.into_iter().enumerate() {
        let code = if (32..=255).contains(&(glyph as u32)) {
            glyph as usize - 32
        } else {
            '?' as usize - 32
        };
        for row in 0..28 {
            for col in 0..16 {
                let alpha = u16::from(GLYPHS[row * 224 * 16 + code * 16 + col]);
                let offset = ((y + row) * WIDTH + left + index * 16 + col) * 4;
                for channel in &mut pixels[offset..offset + 3] {
                    *channel = ((u16::from(*channel) * (255 - alpha) + 247 * alpha) / 255) as u8;
                }
            }
        }
    }
}

fn blend_glyph(pixel: &mut [u8], alpha: u16) {
    for channel in pixel {
        *channel = ((u16::from(*channel) * (255 - alpha) + 247 * alpha) / 255) as u8;
    }
}

#[repr(C)]
#[derive(Default)]
struct ControllerState {
    packet: u32,
    buttons: u16,
    left_trigger: u8,
    right_trigger: u8,
    left_x: i16,
    left_y: i16,
    right_x: i16,
    right_y: i16,
}
#[link(name = "xinput")]
unsafe extern "system" {
    fn XInputGetState(index: u32, state: *mut ControllerState) -> u32;
}
#[link(name = "user32")]
unsafe extern "system" {
    fn GetAsyncKeyState(key: i32) -> i16;
    fn GetForegroundWindow() -> usize;
    fn GetWindowThreadProcessId(window: usize, process: *mut u32) -> u32;
}

fn directions() -> u16 {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut process) };
    if process != std::process::id() {
        return 0;
    }
    let mut buttons = 0;
    for (key, mask) in [(0x26, 1), (0x28, 2), (0x25, 4), (0x27, 8)] {
        if unsafe { GetAsyncKeyState(key) } < 0 {
            buttons |= mask;
        }
    }
    for index in 0..4 {
        let mut state = ControllerState::default();
        if unsafe { XInputGetState(index, &mut state) } == 0 {
            buttons |= state.buttons & 15;
            if state.left_y > 16000 {
                buttons |= 1;
            }
            if state.left_y < -16000 {
                buttons |= 2;
            }
            if state.left_x < -16000 {
                buttons |= 4;
            }
            if state.left_x > 16000 {
                buttons |= 8;
            }
            break;
        }
    }
    buttons
}

#[link(name = "user32")]
unsafe extern "system" {
    fn OpenClipboard(window: usize) -> i32;
    fn CloseClipboard() -> i32;
    fn GetClipboardData(format: u32) -> usize;
    fn GetKeyboardLayout(thread: u32) -> usize;
    fn GetKeyState(key: i32) -> i16;
    fn ToUnicodeEx(
        key: u32,
        scan: u32,
        state: *const u8,
        text: *mut u16,
        capacity: i32,
        flags: u32,
        layout: usize,
    ) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalLock(handle: usize) -> *const u16;
    fn GlobalUnlock(handle: usize) -> i32;
    fn GlobalSize(handle: usize) -> usize;
}

fn paste_url(prompt: &mut Prompt) {
    let value = unsafe {
        if OpenClipboard(0) == 0 {
            prompt.status = Some("Clipboard is unavailable.");
            return;
        }
        let handle = GetClipboardData(13); // CF_UNICODETEXT
        let value = if handle != 0 {
            let size = (GlobalSize(handle) / 2).min(crate::url_import::MAX_URL + 2);
            let data = GlobalLock(handle);
            if data.is_null() {
                None
            } else {
                let units = std::slice::from_raw_parts(data, size);
                let value = units
                    .iter()
                    .position(|&unit| unit == 0)
                    .and_then(|end| String::from_utf16(&units[..end]).ok());
                GlobalUnlock(handle);
                value
            }
        } else {
            None
        };
        CloseClipboard();
        value
    };
    if let Some(value) = value {
        let url = value.trim();
        if !url.is_empty()
            && url.len() <= crate::url_import::MAX_URL
            && !url.chars().any(char::is_control)
        {
            prompt.url = url.to_owned();
            prompt.focus = 2;
            prompt.status = None;
            prompt.replace_text = false;
            return;
        }
    }
    prompt.status = Some("Clipboard has no usable link.");
}

fn keyboard_input(prompt: &mut Prompt, previous: &mut [u8; 256]) -> bool {
    let foreground = unsafe { GetForegroundWindow() };
    let mut process = 0;
    let thread = unsafe { GetWindowThreadProcessId(foreground, &mut process) };
    if process != std::process::id() {
        *previous = [0; 256];
        return false;
    }
    let mut keys = [0u8; 256];
    for key in 8..=254 {
        keys[key] = if unsafe { GetAsyncKeyState(key as i32) } < 0 {
            128
        } else {
            0
        };
    }
    keys[20] |= (unsafe { GetKeyState(20) } as u8) & 1;
    let was = *previous;
    *previous = keys;
    if prompt.pending.is_some() {
        return false;
    }
    let pressed = |key: usize| keys[key] & 128 != 0 && was[key] & 128 == 0;
    let ctrl = keys[17] & 128 != 0;
    let alt = keys[18] & 128 != 0;
    if ctrl && !alt && pressed(b'V' as usize) {
        paste_url(prompt);
        return true;
    }
    if prompt.focus != 0 {
        return false;
    }
    if ctrl && !alt && pressed(b'A' as usize) {
        prompt.replace_text = true;
        return false;
    }
    if pressed(8) || pressed(46) {
        if prompt.replace_text {
            prompt.url.clear();
            prompt.replace_text = false;
        } else {
            prompt.url.pop();
        }
        prompt.status = None;
        return true;
    }
    if ctrl && !alt {
        return false;
    }
    let layout = unsafe { GetKeyboardLayout(thread) };
    let mut changed = false;
    for key in (0x30..=0x5a).chain(0x60..=0x6f).chain(0xba..=0xe2) {
        if !pressed(key) {
            continue;
        }
        let mut units = [0u16; 8];
        let n = unsafe {
            ToUnicodeEx(
                key as u32,
                0,
                keys.as_ptr(),
                units.as_mut_ptr(),
                8,
                4,
                layout,
            )
        };
        if n <= 0 {
            continue;
        }
        if let Ok(text) = String::from_utf16(&units[..n as usize]) {
            if text.chars().any(|c| c.is_whitespace() || c.is_control()) {
                continue;
            }
            if prompt.replace_text {
                prompt.url.clear();
                prompt.replace_text = false;
            }
            if prompt.url.len() + text.len() <= crate::url_import::MAX_URL {
                prompt.url.push_str(&text);
                prompt.status = None;
                changed = true;
            }
        }
    }
    changed
}

fn editor_controls() -> (i16, i16, i16, bool, bool) {
    let foreground = unsafe { GetForegroundWindow() };
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(foreground, &mut process) };
    if process != std::process::id() {
        return (0, 0, 0, false, false);
    }
    let down = |key| unsafe { GetAsyncKeyState(key) } < 0;
    let mut x = i16::from(down(0x27)) - i16::from(down(0x25));
    let mut y = i16::from(down(0x28)) - i16::from(down(0x26));
    let mut zoom = i16::from(down(0xbb) || down(0x6b)) - i16::from(down(0xbd) || down(0x6d));
    let mut right = false;
    let mut left = false;
    for index in 0..4 {
        let mut pad = ControllerState::default();
        if unsafe { XInputGetState(index, &mut pad) } == 0 {
            x += i16::from(pad.left_x > 14000) - i16::from(pad.left_x < -14000);
            y += i16::from(pad.left_y < -14000) - i16::from(pad.left_y > 14000);
            zoom += i16::from(pad.right_trigger > 100) - i16::from(pad.left_trigger > 100);
            left = pad.buttons & 4 != 0;
            right = pad.buttons & 8 != 0;
            break;
        }
    }
    (x.signum(), y.signum(), zoom.signum(), left, right)
}

fn poll_navigation() {
    let mut previous = 15;
    let mut previous_shortcut = 15;
    let mut tab_was_down = false;
    let mut keys = [0; 256];
    loop {
        std::thread::sleep(std::time::Duration::from_millis(16));
        if !found() {
            previous = 15;
            let overlay = crate::integration::shortcut_probe::presentation();
            SHORTCUT_DISPLAY.store(overlay.map_or(0, |_| 1), Ordering::Release);
            if overlay.is_some() {
                let buttons = directions();
                crate::integration::shortcut_probe::navigation(buttons & !previous_shortcut);
                previous_shortcut = buttons;
            } else {
                previous_shortcut = 15;
            }
            continue;
        }

        let mut display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
        let update = update::status();
        if update != display.update {
            display.update = update;
            if display.screen == Screen::Settings(5)
                && !matches!(display.update, UpdateStatus::Available(_))
            {
                display.screen = Screen::Settings(4);
            }
            let screen = display.screen;
            if !display.refreshing
                && matches!(
                    screen,
                    Screen::Home
                        | Screen::HomeRingtones
                        | Screen::HomeSettings
                        | Screen::Settings(_)
                )
            {
                show(&mut display, screen, &[], None);
            }
        }
        if display.screen == Screen::Home {
            // Keep the displayed catalog stable between entering and leaving the gallery.
            if wallpaper::take_refresh_request() {
                display.refreshing = true;
                drop(display);
                wallpaper::refresh_catalog();
                display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
                display.refreshing = false;
                if display.screen == Screen::Home && found() {
                    let (files, active) = wallpaper::snapshot();
                    show(&mut display, Screen::Home, &files, active.as_deref());
                }
            }
        }
        let buttons = directions();
        let pressed = buttons & !previous;
        previous = buttons;
        if let Some(editor) = display.editor.as_mut() {
            if editor.save_requested || (editor.image.is_none() && editor.status.is_none()) {
                let token = editor.token.clone();
                let job = editor.save_requested;
                let crop = editor.crop;
                let item = editor.item.clone();
                drop(display);
                let result = if job {
                    wallpaper::save_crop(&item, crop).map(|_| None)
                } else {
                    wallpaper::editor_image(&item).map(Some)
                };
                display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
                let Some(editor) = display
                    .editor
                    .as_mut()
                    .filter(|e| Arc::ptr_eq(&e.token, &token))
                else {
                    continue;
                };
                match result {
                    Ok(Some(image)) => editor.image = Some(image),
                    Ok(None) => {
                        display.editor = None;
                        display.actions = None;
                    }
                    Err(error) => {
                        editor.save_requested = false;
                        editor.status = Some(if job {
                            "Could not save crop."
                        } else {
                            "Could not open original."
                        });
                        log_event(&format!("BSVI crop: {error}"));
                    }
                }
                let screen = display.screen;
                let (files, active) = wallpaper::snapshot();
                show(&mut display, screen, &files, active.as_deref());
                continue;
            }
            let now = std::time::Instant::now();
            let (x, y, zoom, left, right) = editor_controls();
            let tab = unsafe { GetAsyncKeyState(9) } < 0;
            let old_focus = editor.save_focused;
            if left {
                editor.save_focused = false;
            }
            if right {
                editor.save_focused = true;
            }
            if tab && !tab_was_down {
                editor.save_focused = !editor.save_focused;
            }
            tab_was_down = tab;
            let old = editor.crop;
            if editor.image.is_some() && now >= editor.next_move && (x != 0 || y != 0 || zoom != 0)
            {
                editor.crop.x = (editor.crop.x as i16 + x * 50).clamp(0, 1000) as u16;
                editor.crop.y = (editor.crop.y as i16 + y * 50).clamp(0, 1000) as u16;
                editor.crop.zoom = (editor.crop.zoom as i16 + zoom * 10).clamp(100, 300) as u16;
                editor.next_move = now + std::time::Duration::from_millis(125);
            }
            if old != editor.crop || old_focus != editor.save_focused {
                let screen = display.screen;
                let (files, active) = wallpaper::snapshot();
                show(&mut display, screen, &files, active.as_deref());
            }
            continue;
        }
        tab_was_down = false;
        if let Some(action) = display.actions {
            let step = |index: usize| match pressed {
                1 => index.saturating_sub(1),
                2 => (index + 1).min(2),
                _ => index,
            };
            let next = match action {
                WallpaperAction::Apply | WallpaperAction::Crop | WallpaperAction::More => {
                    let actions = [
                        WallpaperAction::Apply,
                        WallpaperAction::Crop,
                        WallpaperAction::More,
                    ];
                    let index = actions
                        .iter()
                        .position(|&entry| entry == action)
                        .unwrap_or(0);
                    actions[step(index)]
                }
                WallpaperAction::Manage(index) => WallpaperAction::Manage(step(index)),
                WallpaperAction::Delete(focus) => WallpaperAction::Delete(match pressed {
                    4 => false,
                    8 => true,
                    _ => focus,
                }),
            };
            if next != action {
                display.wallpaper_error = None;
                display.actions = Some(next);
                let screen = display.screen;
                let (files, active) = wallpaper::snapshot();
                show(&mut display, screen, &files, active.as_deref());
            }
            continue;
        }
        if let Some(prompt) = display.prompt.as_mut() {
            let result = prompt.pending.as_ref().and_then(|rx| match rx.try_recv() {
                Ok(result) => Some(result),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    Some(Err("Download interrupted."))
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
            });
            if let Some(Ok(filename)) = result {
                let token = prompt.cancel.clone();
                drop(display);
                wallpaper::refresh_catalog();
                display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
                if !display
                    .prompt
                    .as_ref()
                    .is_some_and(|p| Arc::ptr_eq(&token, &p.cancel))
                {
                    continue;
                }
                let (files, active) = wallpaper::snapshot();
                let screen = if let Some(index) = wallpaper::imported_index(&files, &filename) {
                    display.prompt = None;
                    display.notice =
                        Some(std::time::Instant::now() + std::time::Duration::from_secs(2));
                    Screen::Gallery {
                        selected: index,
                        scroll: follow_focus(index, 0, files.len() + 1),
                    }
                } else {
                    if let Some(prompt) = display.prompt.as_mut() {
                        prompt.pending = None;
                        prompt.status = Some("Saved to folder. Reopen gallery.");
                    }
                    Screen::Gallery {
                        selected: files.len(),
                        scroll: follow_focus(files.len(), 0, files.len() + 1),
                    }
                };
                show(&mut display, screen, &files, active.as_deref());
                continue;
            }
            let mut changed = keyboard_input(prompt, &mut keys);
            if let Some(Err(error)) = result {
                prompt.pending = None;
                prompt.focus = 0;
                prompt.status = Some(error);
                changed = true;
            }
            if prompt.pending.is_none() {
                let focus = match pressed {
                    1 => 0,
                    2 if prompt.focus == 0 => 2,
                    4 if prompt.focus != 0 => 1,
                    8 if prompt.focus != 0 => 2,
                    _ => prompt.focus,
                };
                changed |= focus != prompt.focus;
                prompt.focus = focus;
            }
            if changed {
                let (files, active) = wallpaper::snapshot();
                let screen = display.screen;
                show(&mut display, screen, &files, active.as_deref());
            }
            continue;
        }
        keys.fill(0);
        if display
            .notice
            .is_some_and(|until| std::time::Instant::now() >= until)
        {
            display.notice = None;
            let (files, active) = wallpaper::snapshot();
            let screen = display.screen;
            show(&mut display, screen, &files, active.as_deref());
        }
        if let Some(ringtones) = &mut display.ringtones {
            if ringtones.update(pressed, buttons) {
                display.frame = Some(draw_ringtones(ringtones));
            }
            continue;
        }
        if let Screen::Settings(row) = display.screen {
            if let Some(panel) = &mut display.update_panel {
                if panel.poll(pressed) {
                    show(&mut display, Screen::Settings(row), &[], None);
                }
                continue;
            }
            if let Some(focus) = display.rotation_focus {
                let next = match pressed {
                    1 => focus.saturating_sub(1),
                    2 => (focus + 1).min(wallpaper::Rotation::OPTIONS.len() - 1),
                    _ => focus,
                };
                if next != focus {
                    display.rotation_focus = Some(next);
                    show(&mut display, Screen::Settings(row), &[], None);
                }
                continue;
            }
            if let Some(focus) = display.language_focus {
                let next = match pressed {
                    1 => focus.saturating_sub(1),
                    2 => (focus + 1).min(crate::locale::CHOICES - 1),
                    _ => focus,
                };
                if next != focus {
                    display.language_focus = Some(next);
                    display.frame = Some(draw_settings(
                        row,
                        display.blur_draft,
                        Some(next),
                        None,
                        &display.update,
                    ));
                }
                continue;
            }
            let next = match pressed {
                1 => row.saturating_sub(1),
                2 => (row + 1).min(if matches!(display.update, UpdateStatus::Available(_)) {
                    5
                } else {
                    4
                }),
                _ => row,
            };
            let mut changed = next != row;
            if row == 2 && matches!(pressed, 4 | 8) {
                let current = display
                    .blur_draft
                    .unwrap_or_else(|| wallpaper::settings().blur);
                let value = if pressed == 4 {
                    current.saturating_sub(wallpaper::BLUR_STEP)
                } else {
                    (current + wallpaper::BLUR_STEP).min(100)
                };
                changed = value != current;
                if changed {
                    display.blur_draft = Some(value);
                }
            }
            if changed {
                let (files, active) = wallpaper::snapshot();
                show(
                    &mut display,
                    Screen::Settings(next),
                    &files,
                    active.as_deref(),
                );
            }
            continue;
        }
        if matches!(
            display.screen,
            Screen::Home | Screen::HomeRingtones | Screen::HomeSettings
        ) && !display.refreshing
        {
            let next = match (display.screen, pressed) {
                (Screen::Home, 2) | (Screen::HomeSettings, 1) => Screen::HomeRingtones,
                (Screen::HomeRingtones, 1) => Screen::Home,
                (Screen::HomeRingtones, 2) => Screen::HomeSettings,
                (screen, _) => screen,
            };
            if next != display.screen {
                let (files, active) = wallpaper::snapshot();
                show(&mut display, next, &files, active.as_deref());
            }
            continue;
        }
        let Screen::Gallery {
            selected: index,
            scroll,
        } = display.screen
        else {
            continue;
        };
        let (files, active) = wallpaper::snapshot();
        let count = files.len() + 1;
        let next = match pressed {
            1 if index >= 2 => index - 2,
            2 if index / 2 + 1 < count.div_ceil(2) => (index + 2).min(count - 1),
            4 if index % 2 == 1 => index - 1,
            8 if index % 2 == 0 && index + 1 < count => index + 1,
            _ => index,
        };
        if next == index {
            if let Some(preview) = &mut display.preview {
                preview.update();
            }
            continue;
        }
        show(
            &mut display,
            Screen::Gallery {
                selected: next,
                scroll: follow_focus(next, scroll, count),
            },
            &files,
            active.as_deref(),
        );
    }
}
