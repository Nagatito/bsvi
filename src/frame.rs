use crate::{
    integration::{observer::log_event, ringtone_native, ringtone_preview},
    locale::{portuguese, text as tr},
    phonescreen,
    update::{self, Status as UpdateStatus},
    wallpaper::{self, AnimationFps, ImageQuality, Wallpaper},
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
static HAS_FRAME: AtomicBool = AtomicBool::new(false);
static TEXT_INPUT_ACTIVE: AtomicBool = AtomicBool::new(false);
static LOGGED_CATALOG_READY: AtomicBool = AtomicBool::new(false);
static PUBLISHED_FRAME: Mutex<Option<(Arc<Frame>, Option<Arc<PreviewCard>>)>> = Mutex::new(None);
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
    preview_attempt: Option<(usize, ImageQuality)>,
    media_pending: bool,
    gallery_filter: wallpaper::Filter,
    gallery_header: Option<usize>,
    gallery_menu: Option<usize>,
    updated_notice: bool,
    update: UpdateStatus,
    install: update::Install,
    update_panel: Option<UpdatePanel>,
    refreshing: bool,
    settings_focus: Option<usize>,
    wallpaper_error: Option<&'static str>,
    prompt: Option<Prompt>,
    notice: Option<std::time::Instant>,
    actions: Option<ContextAction>,
    editor: Option<Editor>,
    ringtones: Option<Ringtones>,
    game_folder_rev: usize,
}
static DISPLAY: Mutex<Display> = Mutex::new(Display {
    screen: Screen::Home,
    frame: None,
    preview: None,
    preview_attempt: None,
    media_pending: false,
    gallery_filter: wallpaper::Filter::All,
    gallery_header: None,
    gallery_menu: None,
    updated_notice: false,
    update: UpdateStatus::Checking,
    install: update::Install::Idle,
    update_panel: None,
    refreshing: false,
    settings_focus: None,
    wallpaper_error: None,
    prompt: None,
    notice: None,
    actions: None,
    editor: None,
    ringtones: None,
    game_folder_rev: 0,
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
        let install = update::install_status();
        Self {
            pending: (!install.in_progress()).then(|| update::notes(tag.clone())),
            tag,
            notes: Vec::new(),
            scroll: 0,
            focus: 0,
            confirm: false,
            install,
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
enum ContextAction {
    Menu(usize),
    Delete(bool),
}

impl ContextAction {
    fn navigate(self, pressed: u16, rows: usize) -> Self {
        match (self, pressed) {
            (Self::Menu(index), 1) => Self::Menu(index.saturating_sub(1)),
            (Self::Menu(index), 2) => Self::Menu((index + 1).min(rows - 1)),
            (Self::Delete(_), 4) => Self::Delete(false),
            (Self::Delete(_), 8) => Self::Delete(true),
            _ => self,
        }
    }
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
    actions: Option<ContextAction>,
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
        let name = self
            .selected
            .checked_sub(1)
            .and_then(|index| self.files.get(index))
            .cloned();
        match self.actions {
            Some(ContextAction::Menu(1)) => {
                self.actions = Some(ContextAction::Delete(false));
                return;
            }
            Some(ContextAction::Delete(false)) => {
                self.actions = Some(ContextAction::Menu(1));
                return;
            }
            Some(ContextAction::Delete(true)) => {
                if let Some(name) = name.as_deref() {
                    ringtone_preview::stop();
                    self.actions = None;
                    self.status = Some(match ringtone_native::delete(name) {
                        Ok(()) => {
                            self.files.retain(|file| file != name);
                            self.selected = self.selected.min(self.files.len());
                            self.first = self.first.clamp(
                                self.selected.saturating_sub(RINGTONE_ROWS - 1),
                                self.selected,
                            );
                            "Ringtone deleted."
                        }
                        Err(error) => {
                            log_event(&format!(
                                "BSVI ringtone: could not delete {name:?} ({error})"
                            ));
                            "Could not delete ringtone."
                        }
                    });
                }
                return;
            }
            _ => {}
        }
        let Some(person) = wallpaper::protagonist() else {
            self.status = Some("Character unavailable.");
            return;
        };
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
            } else if self.actions.is_some() {
                self.actions = None;
                self.status = None;
                ringtone_preview::stop();
                self.trim = Some(RingtoneTrim::open(
                    file.clone(),
                    ringtone_native::saved_clip(person, file),
                ));
                return;
            }
        }
        match ringtone_native::select(person, name.clone(), clip) {
            Ok(receiver) => {
                ringtone_preview::stop();
                self.pending = Some((receiver, name));
                self.status = Some("Preparing ringtone...");
            }
            Err(_) => self.unavailable_preview(name.as_deref(), clip),
        }
    }

    fn unavailable_preview(&mut self, name: Option<&str>, clip: Option<ringtone_native::Clip>) {
        if let Some(name) = name {
            ringtone_preview::play(name, clip, false);
            self.status = Some(if ringtone_native::needs_game_folder() {
                "Set game folder in Settings (audio.rpf)."
            } else {
                "Preview only: ringtone service unavailable."
            });
        } else {
            self.status = Some(if ringtone_native::needs_game_folder() {
                "Set game folder in Settings (audio.rpf)."
            } else {
                "Ringtone service unavailable."
            });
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
            if matches!(&result, Err(ringtone_native::SelectionError::Unavailable)) {
                let clip = self.trim.as_ref().map(|trim| trim.clip);
                self.unavailable_preview(name.as_deref(), clip);
                return true;
            }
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
        if let Some(action) = self.actions {
            let next = action.navigate(pressed, 2);
            self.actions = Some(next);
            return changed || next != action;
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
    frames: Arc<[crate::import_image::GifFrame]>,
    quality: ImageQuality,
    interval: std::time::Duration,
    applied: bool,
    origin: [u32; 2],
    started: std::time::Instant,
    next: std::time::Instant,
    card: Option<Arc<PreviewCard>>,
}

pub struct PreviewCard {
    pub key: (usize, usize, bool, bool, ImageQuality),
    pub origin: [u32; 2],
    pub rgba: Vec<u8>,
}

pub const PREVIEW_WIDTH: u32 = CARD_WIDTH as u32;
pub const PREVIEW_HEIGHT: u32 = CARD_HEIGHT as u32;
pub const PREVIEW_PITCH: u32 = (PREVIEW_WIDTH * 4).div_ceil(256) * 256;

impl GalleryPreview {
    fn update(&mut self) -> bool {
        let now = std::time::Instant::now();
        if now < self.next {
            return false;
        }
        self.next = crate::import_image::next_gif_tick(now, self.next, self.interval);
        self.draw_current(now)
    }

    fn draw_current(&mut self, now: std::time::Instant) -> bool {
        let index = crate::import_image::gif_frame_at(
            &self.frames,
            (now - self.started).as_millis() as u64,
        );
        let key = (
            self.item.id,
            index,
            self.applied,
            wallpaper::is_favorite(&self.item),
            self.quality,
        );
        if self.card.as_ref().is_some_and(|card| card.key == key) {
            return false;
        }
        let mut row_pixels = BACKGROUND.repeat(WIDTH * CARD_HEIGHT);
        draw_card(
            &mut row_pixels,
            0,
            &self.item,
            true,
            self.applied,
            self.quality,
            Some(&self.frames[index].0),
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
        true
    }
}

fn publish_snapshot(display: &Display) {
    TEXT_INPUT_ACTIVE.store(display.prompt.is_some(), Ordering::Release);
    let snapshot = display.frame.clone().map(|frame| {
        (
            frame,
            display.preview.as_ref().and_then(|p| p.card.clone()),
        )
    });
    let has = snapshot.is_some();
    *PUBLISHED_FRAME.lock().unwrap_or_else(|e| e.into_inner()) = snapshot;
    HAS_FRAME.store(has, Ordering::Release);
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
    display.install = update::install_status();
    display.updated_notice = update::take_updated_notice();
    display.gallery_filter = wallpaper::Filter::load();
    display.gallery_header = None;
    display.gallery_menu = None;
    display.preview_attempt = None;
    display.update_panel = None;
    display.screen = Screen::Home;
    display.settings_focus = None;
    display.wallpaper_error = None;
    display.prompt = None;
    display.notice = None;
    display.actions = None;
    display.editor = None;
    display.ringtones = None;
    display.game_folder_rev = ringtone_native::status_revision();
    display.refreshing = true;
    let mut loading = home_pixels(&display, Screen::Home);
    label(
        &mut loading,
        256,
        568,
        tr("Checking wallpaper folder..."),
        30,
    );
    display.frame = Some(finish_frame(loading));
    LOGGED_CATALOG_READY.store(false, Ordering::Release);
    publish_snapshot(&display);
    drop(display);
    wallpaper::request_refresh();
    COPIED.store(false, Ordering::Release);
    phonescreen::want(true);
    OPEN.store(true, Ordering::Release);
    true
}

pub fn close() {
    if OPEN.swap(false, Ordering::AcqRel) {
        let mut display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
        display.frame = None;
        display.preview = None;
        display.prompt = None;
        display.ringtones = None;
        publish_snapshot(&display);
        drop(display);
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
pub fn has_frame() -> bool {
    HAS_FRAME.load(Ordering::Acquire)
}
pub fn accepts_text_input() -> bool {
    TEXT_INPUT_ACTIVE.load(Ordering::Acquire)
}
pub fn current() -> Option<(Arc<Frame>, Option<Arc<PreviewCard>>)> {
    if !found() || !has_frame() {
        return None;
    }
    PUBLISHED_FRAME.try_lock().ok().and_then(|guard| guard.clone())
}
pub fn copied(_: u64) {
    COPIED.store(true, Ordering::Release);
}

pub fn gallery_selection() -> Option<Arc<Wallpaper>> {
    let display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
    if display.gallery_header.is_some()
        || display.gallery_menu.is_some()
        || display.prompt.is_some()
        || display.editor.is_some()
        || display.actions.is_some()
        || display.update_panel.is_some()
        || display.refreshing
    {
        return None;
    }
    let Screen::Gallery {
        selected: index, ..
    } = display.screen
    else {
        return None;
    };
    wallpaper::gallery(display.gallery_filter)
        .0
        .get(index)
        .cloned()
}

pub fn settings_selected() -> Option<wallpaper::Setting> {
    let mut display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
    match display.screen {
        Screen::Settings(0) => Some(wallpaper::Setting::Wallpapers),
        Screen::Settings(row) => {
            let choice = display.settings_focus?;
            let setting = SettingsSelect::for_row(row)?.wallpaper_setting(choice)?;
            display.settings_focus = None;
            Some(setting)
        }
        _ => None,
    }
}

pub fn refresh_screen() {
    if !found() {
        return;
    }
    let mut display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
    let screen = display.screen;
    let (files, active) = wallpaper::gallery(display.gallery_filter);
    show(&mut display, screen, &files, active.as_deref());
}

pub fn gallery_apply_failed() {
    let mut display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
    if matches!(display.screen, Screen::Gallery { .. }) && found() && display.actions.is_none() {
        display.wallpaper_error = Some("Could not apply wallpaper.");
        let (files, active) = wallpaper::gallery(display.gallery_filter);
        let screen = display.screen;
        show(&mut display, screen, &files, active.as_deref());
    }
}

pub fn refresh_gallery() {
    let mut display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
    let screen = display.screen;
    if !matches!(screen, Screen::Gallery { .. }) || !found() {
        return;
    }
    display.actions = None;
    display.wallpaper_error = None;
    let (files, active) = wallpaper::gallery(display.gallery_filter);
    show(&mut display, screen, &files, active.as_deref());
}

pub fn confirms_return_to_game() -> bool {
    DISPLAY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .update_panel
        .as_ref()
        .is_some_and(|panel| panel.install == update::Install::Ready)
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
    let (files, active) = wallpaper::gallery(display.gallery_filter);
    if let Screen::Gallery { selected, scroll } = display.screen {
        if let Some(action) = display.gallery_menu.take() {
            match action {
                0 => wallpaper::open_folder(),
                1 => {
                    display.refreshing = true;
                    wallpaper::request_refresh();
                }
                _ => {}
            }
            let screen = display.screen;
            show(&mut display, screen, &files, active.as_deref());
            return;
        }
        if let Some(header) = display.gallery_header {
            if let Some(&filter) = wallpaper::Filter::OPTIONS.get(header) {
                switch_gallery_filter(&mut display, filter, &files, selected, scroll);
            } else {
                open_gallery_options(&mut display, &files, active.as_deref());
            }
            return;
        }
        if display.refreshing {
            return;
        }
    }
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
            Screen::Settings(row) if let Some(select) = SettingsSelect::for_row(row) => {
                if select == SettingsSelect::Language
                    && let Some(choice) = display.settings_focus
                {
                    match crate::locale::select(choice) {
                        Ok(()) => display.settings_focus = None,
                        Err(error) => {
                            log_event(&format!("BSVI: could not save language ({error})"))
                        }
                    }
                } else {
                    display.settings_focus = Some(select.active(wallpaper::settings()));
                }
            }
            Screen::Settings(SETTINGS_GAME_FOLDER) => {
                ringtone_native::pick_game_folder_async();
                display.game_folder_rev = ringtone_native::status_revision();
            }
            Screen::Settings(SETTINGS_UPDATE) => {
                let tag = update::install_target().or_else(|| match &display.update {
                    UpdateStatus::Available(tag) => Some(tag.clone()),
                    _ => None,
                });
                if let Some(tag) = tag {
                    display.update_panel = Some(UpdatePanel::new(tag));
                }
            }
            Screen::HomeRingtones if !display.refreshing => {
                display.ringtones = Some(Ringtones::open());
                display.screen = Screen::Ringtones;
            }
            Screen::HomeSettings if !display.refreshing => display.screen = Screen::Settings(0),
            Screen::Home if !display.refreshing => {
                display.gallery_header = None;
                display.gallery_menu = None;
                let selected = gallery_index(&files, active.as_deref(), 0);
                display.screen = Screen::Gallery {
                    selected,
                    scroll: follow_focus(selected, 0, files.len() + 1),
                }
            }
            Screen::Gallery { selected, .. } if selected == files.len() => {
                display.prompt = Some(Prompt::default())
            }
            Screen::Gallery { selected, scroll } if selected < files.len() => {
                match display.actions {
                    Some(ContextAction::Menu(0)) => {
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
                    Some(ContextAction::Delete(false)) => {
                        display.actions = Some(ContextAction::Menu(2));
                    }
                    Some(ContextAction::Menu(1)) => {
                        if let Err(error) = wallpaper::toggle_favorite(&files[selected]) {
                            log_event(&format!("BSVI: could not save favorite ({error})"));
                            display.wallpaper_error = Some("Could not save favorite.");
                        } else {
                            let item = &files[selected];
                            let (files, active) = wallpaper::gallery(display.gallery_filter);
                            let selected = if let Some(index) = files
                                .iter()
                                .position(|candidate| Arc::ptr_eq(candidate, item))
                            {
                                index
                            } else {
                                display.actions = None;
                                selected.min(files.len())
                            };
                            let screen = Screen::Gallery {
                                selected,
                                scroll: follow_focus(selected, scroll, files.len() + 1),
                            };
                            display.wallpaper_error = None;
                            show(&mut display, screen, &files, active.as_deref());
                            return;
                        }
                    }
                    Some(ContextAction::Menu(2)) => {
                        display.actions = Some(ContextAction::Delete(false))
                    }
                    Some(ContextAction::Delete(true)) => {
                        match wallpaper::delete(&files[selected]) {
                            Ok(()) => {
                                WALLPAPER_DELETED.store(true, Ordering::Release);
                                display.actions = None;
                                display.wallpaper_error = None;
                                display.screen = Screen::Gallery {
                                    selected,
                                    scroll: follow_focus(selected, scroll, files.len()),
                                };
                                let (files, active) = wallpaper::gallery(display.gallery_filter);
                                let screen = display.screen;
                                show(&mut display, screen, &files, active.as_deref());
                                return;
                            }
                            Err(error) => {
                                log_event(&format!("BSVI: could not delete wallpaper ({error})"));
                                display.actions = Some(ContextAction::Menu(2));
                                display.wallpaper_error = Some("Could not delete wallpaper.");
                            }
                        }
                    }
                    _ => return,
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
        if matches!(list.actions, Some(ContextAction::Delete(_))) {
            list.actions = Some(ContextAction::Menu(1));
            return true;
        }
        list.pending.is_some() || list.trim.take().is_some() || list.actions.take().is_some()
    });
    display.wallpaper_error = None;
    let nested = match display.actions {
        Some(ContextAction::Delete(_)) => Some(ContextAction::Menu(2)),
        _ => None,
    };
    let next = if let Some(action) = nested {
        display.actions = Some(action);
        display.screen
    } else if display.gallery_menu.take().is_some()
        || display.settings_focus.take().is_some()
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
            Screen::Settings(_) => Screen::HomeSettings,
            Screen::Gallery { .. } => {
                display.gallery_header = None;
                display.gallery_menu = None;
                Screen::Home
            }
        }
    };
    display.notice = None;
    let (files, active) = wallpaper::gallery(display.gallery_filter);
    show(&mut display, next, &files, active.as_deref());
    true
}

fn show(display: &mut Display, screen: Screen, files: &[Arc<Wallpaper>], active: Option<&str>) {
    display.screen = screen;
    if gallery_preview_target(display, files).is_none_or(|item| {
        display.preview_attempt != Some((item.id, wallpaper::settings().quality))
    }) {
        display.preview = None;
        display.preview_attempt = None;
    } else if let Some(preview) = &mut display.preview
        && let Screen::Gallery { selected, scroll } = screen
    {
        let applied = wallpaper::is_selected(&preview.item, active);
        let origin = gallery_card_origin(selected, scroll);
        if preview.applied != applied || preview.origin != origin {
            preview.applied = applied;
            preview.origin = origin;
            preview.card = None;
            preview.draw_current(std::time::Instant::now());
        }
    }
    let frame = if let Some(ringtones) = &display.ringtones {
        draw_ringtones(ringtones)
    } else if let Screen::Settings(row) = screen {
        draw_settings(
            row,
            display.settings_focus,
            &display.update,
            display.install,
        )
    } else {
        render(display, screen, files, active)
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
    } else if let Some(action) = display.gallery_menu {
        Some(draw_gallery_menu(frame, action))
    } else if let Some(prompt) = &display.prompt {
        Some(draw_prompt(frame, prompt))
    } else if matches!(screen, Screen::Gallery { .. })
        && let Some(message) = display
            .wallpaper_error
            .or_else(|| display.notice.map(|_| "Wallpaper added."))
    {
        let mut pixels = frame.rgba.clone();
        panel(&mut pixels, 66, 907, 380, 52, 14, [37, 32, 49, 255]);
        centered_row_text(&mut pixels, 78, 933, 356, tr(message), 22, [247; 4]);
        Some(finish_frame(pixels))
    } else {
        Some(frame)
    };
    publish_snapshot(display);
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
const RED_WARNING: &[u8; 40 * 38 * 4] =
    include_bytes!(concat!(env!("OUT_DIR"), "/animation-warning.rgba"));
const GLYPHS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/glyphs.bin"));

const VIEW_TOP: usize = 143;
const VIEW_HEIGHT: usize = 797;
const GALLERY_FOOTER_TOP: usize = 950;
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

fn gallery_card_origin(selected: usize, scroll: usize) -> [u32; 2] {
    [
        (20 + selected % 2 * 238) as u32,
        (VIEW_TOP + selected / 2 * ROW_PITCH - scroll) as u32,
    ]
}

fn open_gallery_options(display: &mut Display, files: &[Arc<Wallpaper>], active: Option<&str>) {
    display.gallery_header = Some(3);
    display.gallery_menu = Some(0);
    show(display, display.screen, files, active);
}

fn switch_gallery_filter(
    display: &mut Display,
    filter: wallpaper::Filter,
    files: &[Arc<Wallpaper>],
    selected: usize,
    scroll: usize,
) {
    let key = files.get(selected).map(|file| file.preference.as_str());
    display.gallery_filter = filter;
    filter.save();
    let (files, active) = wallpaper::gallery(filter);
    let selected = gallery_index(&files, key, 0);
    let screen = Screen::Gallery {
        selected,
        scroll: follow_focus(selected, scroll, files.len() + 1),
    };
    show(display, screen, &files, active.as_deref());
}

fn gallery_tab_for_input(filter: wallpaper::Filter, edges: u16) -> Option<wallpaper::Filter> {
    let tabs = wallpaper::Filter::OPTIONS;
    let index = tabs.iter().position(|&tab| tab == filter)?;
    match edges & (GALLERY_LB | GALLERY_RB) {
        GALLERY_LB => Some(tabs[(index + tabs.len() - 1) % tabs.len()]),
        GALLERY_RB => Some(tabs[(index + 1) % tabs.len()]),
        _ => None,
    }
}

fn gallery_index(files: &[Arc<Wallpaper>], key: Option<&str>, fallback: usize) -> usize {
    key.and_then(|key| files.iter().position(|item| item.preference == key))
        .unwrap_or(fallback.min(files.len()))
}

fn gallery_preview_target<'a>(
    display: &Display,
    files: &'a [Arc<Wallpaper>],
) -> Option<&'a Arc<Wallpaper>> {
    let Screen::Gallery { selected, scroll } = display.screen else {
        return None;
    };
    let top = (selected / 2 * ROW_PITCH).checked_sub(scroll)?;
    files.get(selected).filter(|item| {
        item.is_animated()
            && top + CARD_HEIGHT <= VIEW_HEIGHT
            && display.editor.is_none()
            && display.actions.is_none()
            && display.prompt.is_none()
            && display.notice.is_none()
            && display.gallery_header.is_none()
            && display.gallery_menu.is_none()
            && !display.refreshing
            && wallpaper::settings().animation_fps != AnimationFps::Off
    })
}

fn draw_gallery_menu(base: Arc<Frame>, selected: usize) -> Arc<Frame> {
    draw_context_menu(
        base.rgba.clone(),
        tr("Gallery options"),
        &[
            ("Open folder", ContextIcon::Folder),
            ("Reload files", ContextIcon::Reload),
            ("Back", ContextIcon::Back),
        ],
        selected,
    )
}

const UPDATE_AMBER: [u8; 4] = [240, 196, 127, 255];
const UPDATE_GREEN: [u8; 4] = [172, 224, 189, 255];
const HOME_SECONDARY: [u8; 4] = [189, 185, 200, 255];

fn home_pixels(display: &Display, screen: Screen) -> Vec<u8> {
    let base = match screen {
        Screen::HomeSettings => template(HOME_SETTINGS, HOME_SETTINGS_PT),
        Screen::HomeRingtones => template(HOME_RINGTONES, HOME_RINGTONES_PT),
        _ => template(HOME, HOME_PT),
    };
    let mut pixels = base.to_vec();
    let wallpaper = wallpaper::selected();
    let wallpaper_name = match wallpaper.as_deref() {
        Some(item) => item.name.as_str(),
        None if !wallpaper::enabled() => tr("Custom wallpapers disabled"),
        None => tr("Original wallpaper"),
    };
    let ringtone = wallpaper::protagonist().and_then(ringtone_native::active_name);
    let ringtone_name = ringtone
        .as_deref()
        .map(|name| {
            std::path::Path::new(name)
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or(name)
        })
        .unwrap_or_else(|| tr("Original ringtone"));
    draw_home_entry(
        &mut pixels,
        150,
        tr("Wallpapers"),
        Some((wallpaper_name, HOME_SECONDARY, false)),
    );
    draw_home_entry(
        &mut pixels,
        241,
        tr("Ringtones"),
        Some((ringtone_name, HOME_SECONDARY, false)),
    );

    let (detail, color, check) = match display.install {
        update::Install::Ready if cfg!(feature = "simulate-update") => {
            (Some(tr("Simulation complete").into()), UPDATE_AMBER, false)
        }
        update::Install::Ready => (
            Some(tr("Restart the game to install").into()),
            UPDATE_AMBER,
            false,
        ),
        update::Install::Downloading(_) => {
            (Some(tr("Downloading update.").into()), LAVENDER, false)
        }
        _ if display.updated_notice => (
            Some(format!(
                "{} v{}",
                tr("Updated to"),
                env!("BSVI_INSTALLED_VERSION")
            )),
            UPDATE_GREEN,
            true,
        ),
        _ => match &display.update {
            UpdateStatus::Available(tag) => (Some(release_label(tag)), LAVENDER, false),
            _ => (None, LAVENDER, false),
        },
    };
    draw_home_entry(
        &mut pixels,
        386,
        tr("Settings"),
        detail.as_deref().map(|detail| (detail, color, check)),
    );
    pixels
}

fn draw_home_entry(
    pixels: &mut [u8],
    top: usize,
    title: &str,
    detail: Option<(&str, [u8; 4], bool)>,
) {
    let middle = top + if detail.is_some() { 27 } else { 41 };
    draw_row_mask(
        pixels,
        83,
        middle,
        362,
        crate::unicode_text::mask_sized_bold(title, 362, 27),
        [247; 4],
    );
    if let Some((text, color, check)) = detail {
        let middle = top + 57;
        let x = if check {
            for x in 84..98 {
                let y = if x < 89 {
                    middle + x - 84
                } else {
                    middle + 13 - (x - 80)
                };
                panel(pixels, x, y, 1, 2, 0, color);
            }
            107
        } else {
            83
        };
        let width = 445 - x;
        draw_row_mask(
            pixels,
            x,
            middle,
            width,
            crate::unicode_text::mask_sized(text, width, false, 20),
            color,
        );
    }
}

fn render(
    display: &Display,
    screen: Screen,
    files: &[Arc<Wallpaper>],
    active: Option<&str>,
) -> Arc<Frame> {
    let Screen::Gallery { selected, scroll } = screen else {
        return finish_frame(home_pixels(display, screen));
    };
    let quality = wallpaper::settings().quality;
    let mut pixels = template(GALLERY, GALLERY_PT).to_vec();
    panel(&mut pixels, 20, 128, 472, 2, 0, [61, 57, 73, 255]);
    for (index, filter) in wallpaper::Filter::OPTIONS.into_iter().enumerate() {
        let x = 20 + index * 157;
        let focused = display.gallery_header == Some(index);
        let active = filter == display.gallery_filter;
        let color = if focused {
            LAVENDER
        } else if active {
            [247; 4]
        } else {
            [186, 181, 199, 255]
        };
        ringtone_text(&mut pixels, x, 86, 157, tr(filter.label()), color, true);
        if active {
            panel(&mut pixels, x + 22, 127, 113, 3, 0, LAVENDER);
        }
    }
    panel(
        &mut pixels,
        425,
        20,
        66,
        50,
        10,
        if display.gallery_header == Some(3) {
            LAVENDER
        } else {
            [62, 55, 76, 255]
        },
    );
    panel(&mut pixels, 428, 23, 60, 44, 8, [42, 39, 54, 255]);
    menu_icon(&mut pixels, 446, 33, 0, [247; 4]);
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
                    index == selected && display.gallery_header.is_none(),
                    wallpaper::is_selected(item, active),
                    quality,
                    None,
                );
            } else if index == files.len() {
                draw_import_tile(
                    &mut row_pixels,
                    x,
                    index == selected && display.gallery_header.is_none(),
                );
            }
        }
        for y in first_visible..end_visible {
            let src = y * WIDTH * 4;
            let dst = (VIEW_TOP + top + y - scroll) * WIDTH * 4;
            pixels[dst..dst + WIDTH * 4].copy_from_slice(&row_pixels[src..src + WIDTH * 4]);
        }
    }
    panel(
        &mut pixels,
        0,
        GALLERY_FOOTER_TOP,
        WIDTH,
        1024 - GALLERY_FOOTER_TOP,
        0,
        BACKGROUND,
    );
    panel(
        &mut pixels,
        23,
        GALLERY_FOOTER_TOP,
        466,
        1,
        0,
        [61, 57, 73, 255],
    );
    let show_actions = display.gallery_header.is_none() && files.get(selected).is_some();
    if show_actions {
        for (left, hint) in [(28, "Confirm: Apply"), (260, "X / B: Options")] {
            let text = tr(hint);
            draw_row_mask(
                &mut pixels,
                left,
                GALLERY_FOOTER_TOP + 23,
                224,
                crate::unicode_text::mask_sized(text, 224, true, 19),
                HOME_SECONDARY,
            );
        }
    }
    draw_row_mask(
        &mut pixels,
        28,
        GALLERY_FOOTER_TOP + if show_actions { 50 } else { 36 },
        456,
        crate::unicode_text::mask_sized(tr("LB / RB or Q / Tab: tabs"), 456, true, 19),
        HOME_SECONDARY,
    );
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
                "Confirm · Apply and listen"
            },
            if list.selected == 0 {
                "Custom audio plays in the Dreamy slot."
            } else {
                "X / B: Options"
            },
        )
    };
    ringtone_text(&mut pixels, 24, 929, 464, tr(action), WHITE, false);
    if !hint.is_empty() {
        ringtone_text(&mut pixels, 24, 968, 464, tr(hint), MUTED, false);
    }
    match list.actions {
        Some(ContextAction::Menu(selected)) => {
            return draw_context_menu(
                pixels,
                list.status.map(tr).or(name).unwrap_or(""),
                &[
                    ("Adjust clip", ContextIcon::Clip),
                    ("Delete", ContextIcon::Delete),
                ],
                selected,
            );
        }
        Some(ContextAction::Delete(focus)) => {
            return draw_delete_confirmation(pixels, "Delete ringtone?", focus);
        }
        None => {}
    }
    finish_frame(pixels)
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

const SETTINGS_FPS: usize = 1;
const SETTINGS_QUALITY: usize = 2;
const SETTINGS_BLUR: usize = 3;
const SETTINGS_RANDOM: usize = 4;
const SETTINGS_PREVIEW: usize = 5;
const SETTINGS_LANGUAGE: usize = 6;
const SETTINGS_GAME_FOLDER: usize = 7;
const SETTINGS_UPDATE: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsSelect {
    Fps,
    Quality,
    Random,
    Language,
}

impl SettingsSelect {
    fn for_row(row: usize) -> Option<Self> {
        match row {
            SETTINGS_FPS => Some(Self::Fps),
            SETTINGS_QUALITY => Some(Self::Quality),
            SETTINGS_RANDOM => Some(Self::Random),
            SETTINGS_LANGUAGE => Some(Self::Language),
            _ => None,
        }
    }

    fn len(self) -> usize {
        match self {
            Self::Fps => AnimationFps::OPTIONS.len(),
            Self::Quality => ImageQuality::OPTIONS.len(),
            Self::Random => wallpaper::Rotation::OPTIONS.len(),
            Self::Language => crate::locale::CHOICES,
        }
    }

    fn active(self, settings: wallpaper::Settings) -> usize {
        match self {
            Self::Fps => AnimationFps::OPTIONS
                .iter()
                .position(|&value| value == settings.animation_fps)
                .unwrap_or(0),
            Self::Quality => settings.quality as usize,
            Self::Random => wallpaper::Rotation::OPTIONS
                .iter()
                .position(|&value| value == settings.rotation)
                .unwrap_or(0),
            Self::Language => crate::locale::choice(),
        }
    }

    fn label(self, option: usize) -> &'static str {
        match self {
            Self::Fps => tr(AnimationFps::OPTIONS[option].label()),
            Self::Quality => tr(ImageQuality::OPTIONS[option].label()),
            Self::Random => tr(wallpaper::Rotation::OPTIONS[option].label()),
            Self::Language => crate::locale::name(option),
        }
    }

    fn wallpaper_setting(self, choice: usize) -> Option<wallpaper::Setting> {
        use wallpaper::Setting;
        match self {
            Self::Fps => AnimationFps::OPTIONS
                .get(choice)
                .copied()
                .map(Setting::AnimationFps),
            Self::Quality => ImageQuality::OPTIONS
                .get(choice)
                .copied()
                .map(Setting::Quality),
            Self::Random => wallpaper::Rotation::OPTIONS
                .get(choice)
                .copied()
                .map(Setting::Rotation),
            Self::Language => None,
        }
    }
}

fn draw_select_option(pixels: &mut [u8], menu: SettingsSelect, choice: usize, center: usize) {
    let (left, width) = if menu == SettingsSelect::Language {
        const SYMBOLS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/language-symbols.rgba"));
        let start = choice * 32 * 24 * 4;
        for (index, rgba) in SYMBOLS[start..start + 32 * 24 * 4]
            .chunks_exact(4)
            .enumerate()
        {
            if rgba[3] != 0 {
                put(
                    pixels,
                    218 + index % 32,
                    center - 12 + index / 32,
                    rgba.try_into().unwrap(),
                );
            }
        }
        (263, 173)
    } else {
        (276, 156)
    };
    centered_row_text(
        pixels,
        left,
        center,
        width,
        menu.label(choice),
        21,
        [247; 4],
    );
}

fn draw_settings_select(
    pixels: &mut [u8],
    menu: SettingsSelect,
    top: usize,
    active: usize,
    focus: Option<usize>,
) {
    let (outline, fill) = if focus.is_some() {
        (LAVENDER, [51, 43, 67, 255])
    } else {
        ([81, 71, 96, 255], [32, 33, 42, 255])
    };
    let left = if menu == SettingsSelect::Language {
        202
    } else {
        260
    };
    let width = 477 - left;
    panel(pixels, left, top + 12, width, 48, 9, outline);
    panel(pixels, left + 2, top + 14, width - 4, 44, 7, fill);
    draw_select_option(pixels, menu, active, top + 35);
    draw_select_chevron(pixels, top + 12, focus.is_some());
    let Some(focus) = focus else { return };
    let height = 14 + menu.len() * 52;
    panel(pixels, left, top + 65, width, height, 10, [81, 71, 96, 255]);
    panel(
        pixels,
        left + 1,
        top + 66,
        width - 2,
        height - 2,
        9,
        [35, 36, 45, 255],
    );
    for choice in 0..menu.len() {
        let y = top + 71 + choice * 52;
        let color = if choice == focus {
            panel(pixels, left + 5, y, width - 10, 51, 7, LAVENDER);
            let color = [51, 43, 67, 255];
            panel(pixels, left + 7, y + 2, width - 14, 47, 5, color);
            color
        } else {
            [35, 36, 45, 255]
        };
        draw_select_option(pixels, menu, choice, y + 25);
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
    let mask = crate::unicode_text::mask_sized(text, width, false, size);
    if mask.is_none() {
        ringtone_text(
            pixels,
            x,
            middle.saturating_sub(14),
            width,
            text,
            color,
            false,
        );
    } else {
        draw_row_mask(pixels, x, middle, width, mask, color);
    }
}

fn draw_row_mask(
    pixels: &mut [u8],
    x: usize,
    middle: usize,
    width: usize,
    mask: Option<Vec<u8>>,
    color: [u8; 4],
) {
    if let Some(mask) = mask {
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
    }
}

fn menu_icon(pixels: &mut [u8], x: usize, y: usize, index: usize, color: [u8; 4]) {
    const ICONS: &[u8; 24 * 24 * 6] = include_bytes!(concat!(env!("OUT_DIR"), "/menu-icons.bin"));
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

fn draw_settings_slider(pixels: &mut [u8], x: usize, y: usize, width: usize, value: u8) {
    let fill = usize::from(value) * width / 100;
    panel(pixels, x, y, width, 8, 4, [88, 82, 99, 255]);
    if fill > 0 {
        panel(pixels, x, y, fill, 8, 4, LAVENDER);
    }
    panel(pixels, x + fill - 7, y - 3, 14, 14, 7, [247; 4]);
}

fn draw_preview_volume(pixels: &mut [u8], focused: bool, volume: u8) {
    let outline = if focused { LAVENDER } else { [61, 57, 73, 255] };
    panel(pixels, 19, 608, 474, 82, 13, outline);
    panel(pixels, 22, 611, 468, 76, 10, [38, 38, 48, 255]);
    centered_row_text(pixels, 38, 631, 341, tr("Preview volume"), 25, [247; 4]);
    ringtone_text(pixels, 386, 618, 89, &format!("{volume}%"), [247; 4], true);
    draw_settings_slider(pixels, 42, 665, 423, volume);
}

fn draw_settings(
    selected: usize,
    focus: Option<usize>,
    update: &UpdateStatus,
    install: update::Install,
) -> Arc<Frame> {
    let mut pixels = template(SETTINGS, SETTINGS_PT).to_vec();
    let settings = wallpaper::settings();
    let dropdown_open = focus.is_some();
    let mut expanded = None;
    draw_preview_volume(
        &mut pixels,
        selected == SETTINGS_PREVIEW && !dropdown_open,
        ringtone_preview::volume(),
    );
    for (index, top) in [
        (0, 141),
        (SETTINGS_FPS, 224),
        (SETTINGS_QUALITY, 307),
        (SETTINGS_BLUR, 390),
        (SETTINGS_RANDOM, 473),
        (SETTINGS_LANGUAGE, 733),
    ] {
        if index == selected && !dropdown_open {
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
        if let Some(menu) = SettingsSelect::for_row(index) {
            let active = menu.active(settings);
            if index == selected
                && let Some(choice) = focus
            {
                expanded = Some((menu, top, active, choice));
            } else {
                draw_settings_select(&mut pixels, menu, top, active, None);
            }
            continue;
        }
        if index == SETTINGS_BLUR {
            let value = settings.blur;
            draw_settings_slider(&mut pixels, 309, top + 32, 109, value);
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
        let on = settings.enabled;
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
    if selected == SETTINGS_BLUR {
        ringtone_text(
            &mut pixels,
            24,
            978,
            464,
            tr("Left/right adjusts blur."),
            [189, 185, 200, 255],
            false,
        );
    }
    if selected != SETTINGS_LANGUAGE || !dropdown_open {
        draw_game_folder_card(&mut pixels, selected == SETTINGS_GAME_FOLDER);
        let (text, detail, icon, icon_color) = match install {
            update::Install::Ready if cfg!(feature = "simulate-update") => {
                ("Simulation complete", None, "i", UPDATE_AMBER)
            }
            update::Install::Ready => ("Restart the game to install", None, "!", UPDATE_AMBER),
            update::Install::Downloading(_) => ("Downloading update.", None, "↓", LAVENDER),
            _ => match update {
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
            },
        };
        let focused = selected == SETTINGS_UPDATE;
        panel(
            &mut pixels,
            19,
            898,
            474,
            68,
            13,
            if focused { [247; 4] } else { [61, 57, 73, 255] },
        );
        panel(
            &mut pixels,
            22,
            901,
            468,
            62,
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
            if detail.is_some() { 921 } else { 932 },
            380,
            tr(text),
            23,
            [247; 4],
        );
        centered_row_text(&mut pixels, 442, 932, 39, icon, 26, icon_color);
        if let Some(detail) = detail {
            centered_row_text(&mut pixels, 38, 945, 380, &detail, 19, LAVENDER);
        }
    }
    if let Some((menu, top, active, choice)) = expanded {
        draw_settings_select(&mut pixels, menu, top, active, Some(choice));
    }
    finish_frame(pixels)
}

fn draw_game_folder_card(pixels: &mut [u8], focused: bool) {
    let (subtitle, subtitle_color, icon, icon_color): (String, [u8; 4], &str, [u8; 4]) =
        match ringtone_native::service_status() {
            ringtone_native::ServiceStatus::Armed(Some(folder)) => (
                format!("{folder} · audio.rpf"),
                [173, 225, 192, 255],
                "✓",
                [173, 225, 192, 255],
            ),
            ringtone_native::ServiceStatus::Armed(None) => (
                tr("audio.rpf ready").to_owned(),
                [173, 225, 192, 255],
                "✓",
                [173, 225, 192, 255],
            ),
            ringtone_native::ServiceStatus::Picking => (
                tr("Selecting folder...").to_owned(),
                LAVENDER,
                "…",
                LAVENDER,
            ),
            ringtone_native::ServiceStatus::MissingGameFolder => (
                tr("Select folder (audio.rpf)").to_owned(),
                UPDATE_AMBER,
                "↗",
                UPDATE_AMBER,
            ),
            ringtone_native::ServiceStatus::InvalidFolder => (
                tr("audio.rpf not found").to_owned(),
                UPDATE_AMBER,
                "!",
                UPDATE_AMBER,
            ),
            ringtone_native::ServiceStatus::HookUnavailable => (
                tr("Audio hook unavailable").to_owned(),
                [156, 144, 175, 255],
                "!",
                [156, 144, 175, 255],
            ),
            ringtone_native::ServiceStatus::Initializing => (
                tr("Checking audio.rpf...").to_owned(),
                LAVENDER,
                "⟳",
                LAVENDER,
            ),
        };
    panel(
        pixels,
        19,
        816,
        474,
        72,
        13,
        if focused { LAVENDER } else { [61, 57, 73, 255] },
    );
    panel(
        pixels,
        22,
        819,
        468,
        66,
        10,
        if focused {
            [51, 43, 67, 255]
        } else {
            [38, 38, 48, 255]
        },
    );
    centered_row_text(pixels, 38, 840, 380, tr("Game folder"), 24, [247; 4]);
    centered_row_text(pixels, 38, 865, 380, &subtitle, 20, subtitle_color);
    centered_row_text(pixels, 442, 852, 39, icon, 26, icon_color);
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
    let warning = |pixels: &mut [u8], x, top| paint_indicator(pixels, x, top, RED_WARNING);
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
                let simulation = cfg!(feature = "simulate-update");
                let title = if simulation {
                    "Simulation complete"
                } else {
                    "Download complete"
                };
                let description: &[&str] = if simulation {
                    &["No files were changed."]
                } else {
                    &["Close and reopen the game", "to finish updating."]
                };
                ringtone_text(&mut pixels, 42, y + 63, 428, tr(title), UPDATE_AMBER, true);
                for (index, line) in description.iter().enumerate() {
                    ringtone_text(
                        &mut pixels,
                        42,
                        y + 100 + index * 31,
                        428,
                        tr(line),
                        [247; 4],
                        true,
                    );
                }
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

fn crop_icon(pixels: &mut [u8], y: usize) {
    panel(pixels, 48, y + 19, 3, 20, 0, LAVENDER);
    panel(pixels, 48, y + 36, 19, 3, 0, LAVENDER);
    panel(pixels, 52, y + 23, 15, 3, 0, LAVENDER);
    panel(pixels, 64, y + 23, 3, 20, 0, LAVENDER);
}

fn draw_wallpaper_actions(
    base: Arc<Frame>,
    item: Option<&Wallpaper>,
    action: ContextAction,
    error: Option<&str>,
) -> Arc<Frame> {
    let pixels = base.rgba.clone();
    if let ContextAction::Delete(focus) = action {
        return draw_delete_confirmation(pixels, "Delete wallpaper?", focus);
    }
    let ContextAction::Menu(selected) = action else {
        return finish_frame(pixels);
    };
    let favorite = if item.is_some_and(wallpaper::is_favorite) {
        "Remove from favorites"
    } else {
        "Add to favorites"
    };
    let title = item.map_or("", |item| item.name.as_str());
    draw_context_menu(
        pixels,
        error.map(tr).unwrap_or(title),
        &[
            ("Adjust crop", ContextIcon::Crop),
            (favorite, ContextIcon::Favorite),
            ("Delete", ContextIcon::Delete),
        ],
        selected,
    )
}

fn draw_delete_confirmation(mut pixels: Vec<u8>, title: &str, focus: bool) -> Arc<Frame> {
    dim_wallpaper_background(&mut pixels);
    panel(&mut pixels, 16, 385, 480, 236, 15, [52, 47, 69, 255]);
    ringtone_text(&mut pixels, 30, 407, 452, tr(title), [247; 4], true);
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
    finish_frame(pixels)
}

#[derive(Clone, Copy)]
enum ContextIcon {
    Crop,
    Clip,
    Favorite,
    Delete,
    Back,
    Folder,
    Reload,
}

fn dim_wallpaper_background(pixels: &mut [u8]) {
    for pixel in pixels.chunks_exact_mut(4) {
        for channel in &mut pixel[..3] {
            *channel /= 2;
        }
    }
}

fn draw_context_menu(
    mut pixels: Vec<u8>,
    title: &str,
    rows: &[(&str, ContextIcon)],
    selected: usize,
) -> Arc<Frame> {
    dim_wallpaper_background(&mut pixels);
    let height = 68 + rows.len() * 71;
    let top = 1024 - height;
    panel(&mut pixels, 0, top, 512, height, 12, [29, 28, 37, 255]);
    ringtone_text(&mut pixels, 25, top + 12, 462, title, [247; 4], true);
    for (index, &(text, icon)) in rows.iter().enumerate() {
        let y = top + 55 + index * 71;
        let focused = index == selected;
        let outline = if focused { LAVENDER } else { [79, 75, 92, 255] };
        let fill = if focused {
            [70, 53, 94, 255]
        } else {
            [43, 41, 53, 255]
        };
        panel(&mut pixels, 22, y, 468, 62, 12, outline);
        panel(&mut pixels, 24, y + 2, 464, 58, 10, fill);
        panel(&mut pixels, 37, y + 10, 42, 42, 21, [28, 26, 37, 255]);
        use ContextIcon::*;
        match icon {
            Crop => crop_icon(&mut pixels, y),
            Clip => {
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
            }
            Favorite => menu_icon(&mut pixels, 46, y + 19, 1, LAVENDER),
            Delete => menu_icon(&mut pixels, 46, y + 19, 2, [245, 122, 147, 255]),
            Back => menu_icon(&mut pixels, 46, y + 19, 3, LAVENDER),
            Reload => menu_icon(&mut pixels, 46, y + 19, 4, LAVENDER),
            Folder => menu_icon(&mut pixels, 46, y + 19, 5, LAVENDER),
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
    label(
        &mut pixels,
        256,
        398,
        tr("to a PNG, JPEG, GIF or WebP."),
        28,
    );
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
    quality: ImageQuality,
    frame: Option<&[u8]>,
) {
    let thumbnail = item.thumbnail();
    if let Some(source) = frame {
        let [width, height] = quality.gif_size().map(usize::from);
        photo(pixels, source, width, height, x);
    } else if let Some(thumbnail) = &thumbnail {
        photo(
            pixels,
            &thumbnail.pixels,
            wallpaper::THUMB_WIDTH,
            wallpaper::THUMB_HEIGHT,
            x,
        );
    } else {
        panel(pixels, x, 0, CARD_WIDTH, CARD_HEIGHT, 16, [40, 39, 53, 255]);
        if !item.needs_thumbnail() {
            label(pixels, x + CARD_WIDTH / 2, 184, tr("Unavailable"), 13);
        }
    }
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
        item.has_large_animation(quality).then_some(RED_WARNING),
        (thumbnail.is_some_and(|thumb| thumb.warning) && item.crop.is_none())
            .then_some(CROP_WARNING),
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

const GALLERY_LB: u16 = 0x0100;
const GALLERY_RB: u16 = 0x0200;
const CONTEXT_BUTTON: u16 = 0x4000; // XINPUT_GAMEPAD_X

fn directions() -> u16 {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut process) };
    if process != std::process::id() {
        return 0;
    }
    let mut buttons = 0;
    for (key, mask) in [
        (0x26, 1),
        (0x28, 2),
        (0x25, 4),
        (0x27, 8),
        (b'Q' as i32, GALLERY_LB),
        (b'B' as i32, CONTEXT_BUTTON),
        (0x09, GALLERY_RB),
    ] {
        if unsafe { GetAsyncKeyState(key) } < 0 {
            buttons |= mask;
        }
    }
    for index in 0..4 {
        let mut state = ControllerState::default();
        if unsafe { XInputGetState(index, &mut state) } == 0 {
            buttons |= state.buttons & (15 | GALLERY_LB | GALLERY_RB | CONTEXT_BUTTON);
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
    let mut previous = u16::MAX;
    let mut tab_was_down = false;
    let mut keys = [0; 256];
    loop {
        std::thread::sleep(std::time::Duration::from_millis(16));
        if !found() {
            previous = u16::MAX;
            SHORTCUT_DISPLAY.store(0, Ordering::Release);
            continue;
        }

        let buttons = directions();
        let edges = buttons & !previous;
        let pressed = edges & 15;
        previous = buttons;

        let mut display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
        let update = update::status();
        let install = match update::install_status() {
            update::Install::Downloading(percent) => {
                update::Install::Downloading(percent / 10 * 10)
            }
            state => state,
        };
        if update != display.update || install != display.install {
            display.update = update;
            display.install = install;
            if display.screen == Screen::Settings(SETTINGS_UPDATE)
                && !matches!(display.update, UpdateStatus::Available(_))
                && !display.install.in_progress()
            {
                display.screen = Screen::Settings(SETTINGS_GAME_FOLDER);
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
        if (display.screen == Screen::Home || matches!(display.screen, Screen::Gallery { .. }))
            && wallpaper::take_refresh_request()
        {
            let current = display.screen;
            let selected_key = if let Screen::Gallery { selected, .. } = current {
                wallpaper::gallery(display.gallery_filter)
                    .0
                    .get(selected)
                    .map(|item| item.preference.clone())
            } else {
                None
            };
            display.refreshing = true;
            drop(display);
            wallpaper::refresh_catalog();
            display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
            display.refreshing = false;
            if display.screen == current && found() {
                let (files, active) = wallpaper::gallery(display.gallery_filter);
                if !LOGGED_CATALOG_READY.swap(true, Ordering::AcqRel) {
                    log_event(&format!(
                        "BSVI: initial wallpaper catalog ready ({} items)",
                        files.len()
                    ));
                }
                let screen = if let Screen::Gallery { selected, scroll } = current {
                    let selected = gallery_index(&files, selected_key.as_deref(), selected);
                    Screen::Gallery {
                        selected,
                        scroll: follow_focus(selected, scroll, files.len() + 1),
                    }
                } else {
                    current
                };
                show(&mut display, screen, &files, active.as_deref());
            }
        }
        if display.editor.is_some() {
            let needs_job = display.editor.as_ref().is_some_and(|editor| {
                editor.save_requested || (editor.image.is_none() && editor.status.is_none())
            });
            if needs_job {
                let editor = display.editor.as_ref().unwrap();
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
                let (files, active) = wallpaper::gallery(display.gallery_filter);
                show(&mut display, screen, &files, active.as_deref());
                continue;
            }
            drop(display);
            let now = std::time::Instant::now();
            let (x, y, zoom, left, right) = editor_controls();
            let tab = unsafe { GetAsyncKeyState(9) } < 0;
            display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
            let Some(editor) = display.editor.as_mut() else {
                continue;
            };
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
                let (files, active) = wallpaper::gallery(display.gallery_filter);
                show(&mut display, screen, &files, active.as_deref());
            }
            continue;
        }
        tab_was_down = false;
        if let Some(action) = display.actions {
            let next = action.navigate(pressed, 3);
            if next != action {
                display.wallpaper_error = None;
                display.actions = Some(next);
                let screen = display.screen;
                let (files, active) = wallpaper::gallery(display.gallery_filter);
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
                display.gallery_filter = wallpaper::Filter::All;
                display.gallery_filter.save();
                let (files, active) = wallpaper::gallery(display.gallery_filter);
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
                let (files, active) = wallpaper::gallery(display.gallery_filter);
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
            let (files, active) = wallpaper::gallery(display.gallery_filter);
            let screen = display.screen;
            show(&mut display, screen, &files, active.as_deref());
        }
        if let Some(ringtones) = &mut display.ringtones {
            let changed = ringtones.update(pressed, buttons);
            let open_options = edges & CONTEXT_BUTTON != 0
                && (1..=ringtones.files.len()).contains(&ringtones.selected)
                && ringtones.trim.is_none()
                && ringtones.pending.is_none()
                && ringtones.actions.is_none();
            if open_options {
                ringtones.actions = Some(ContextAction::Menu(0));
                ringtones.status = None;
            }
            if changed || open_options {
                display.frame = Some(draw_ringtones(ringtones));
                publish_snapshot(&display);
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
            if let Some(focus) = display.settings_focus
                && let Some(menu) = SettingsSelect::for_row(row)
            {
                let next = match pressed {
                    1 => focus.saturating_sub(1),
                    2 => (focus + 1).min(menu.len() - 1),
                    _ => focus,
                };
                if next != focus {
                    display.settings_focus = Some(next);
                    show(&mut display, Screen::Settings(row), &[], None);
                }
                continue;
            }
            let next = match pressed {
                1 => row.saturating_sub(1),
                2 => (row + 1).min(
                    if matches!(display.update, UpdateStatus::Available(_))
                        || display.install.in_progress()
                    {
                        SETTINGS_UPDATE
                    } else {
                        SETTINGS_GAME_FOLDER
                    },
                ),
                _ => row,
            };
            let folder_rev = ringtone_native::status_revision();
            let folder_changed = folder_rev != display.game_folder_rev;
            display.game_folder_rev = folder_rev;
            let mut changed = next != row || folder_changed;
            if row == SETTINGS_PREVIEW && matches!(pressed, 4 | 8) {
                let current = ringtone_preview::volume();
                let value = if pressed == 4 {
                    current.saturating_sub(5)
                } else {
                    (current + 5).min(100)
                };
                if value != current {
                    match ringtone_preview::set_volume(value) {
                        Ok(()) => changed = true,
                        Err(error) => {
                            log_event(&format!("BSVI: could not save preview volume ({error})"))
                        }
                    }
                }
            }
            if row == SETTINGS_BLUR && matches!(pressed, 4 | 8) {
                let current = wallpaper::settings().blur;
                let value = if pressed == 4 {
                    current.saturating_sub(wallpaper::BLUR_STEP)
                } else {
                    (current + wallpaper::BLUR_STEP).min(100)
                };
                if value != current {
                    match wallpaper::change_setting(wallpaper::Setting::Blur(value)) {
                        Ok(()) => changed = true,
                        Err(error) => {
                            log_event(&format!("BSVI: could not save blur ({error})"))
                        }
                    }
                }
            }
            if changed {
                let (files, active) = wallpaper::gallery(display.gallery_filter);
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
                let (files, active) = wallpaper::gallery(display.gallery_filter);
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
        let (files, active) = wallpaper::gallery(display.gallery_filter);
        let count = files.len() + 1;
        if !display.refreshing
            && display.gallery_menu.is_none()
            && let Some(filter) = gallery_tab_for_input(display.gallery_filter, edges)
        {
            display.gallery_header = None;
            switch_gallery_filter(&mut display, filter, &files, index, scroll);
            continue;
        }
        if let Some(menu) = display.gallery_menu {
            let next = match pressed {
                1 => menu.saturating_sub(1),
                2 => (menu + 1).min(2),
                _ => menu,
            };
            if next != menu {
                display.gallery_menu = Some(next);
                let screen = display.screen;
                show(&mut display, screen, &files, active.as_deref());
            }
            continue;
        }
        if let Some(header) = display.gallery_header {
            let next = match pressed {
                2 => None,
                4 => Some(header.saturating_sub(1)),
                8 => Some((header + 1).min(3)),
                _ => Some(header),
            };
            if next != Some(header) {
                display.gallery_header = next;
                let screen = display.screen;
                show(&mut display, screen, &files, active.as_deref());
            }
            if next.is_some() {
                // Still warm the visible cards, even when a header control has focus.
                prepare_gallery_media(&mut display, &files);
            }
            continue;
        }
        if edges & CONTEXT_BUTTON != 0 && !display.refreshing && files.get(index).is_some() {
            display.wallpaper_error = None;
            display.actions = Some(ContextAction::Menu(0));
            let screen = display.screen;
            show(&mut display, screen, &files, active.as_deref());
            continue;
        }
        if pressed == 1 && index < 2 {
            display.gallery_header = Some(3);
            let screen = display.screen;
            show(&mut display, screen, &files, active.as_deref());
            continue;
        }
        let next = match pressed {
            1 if index >= 2 => index - 2,
            2 if index / 2 + 1 < count.div_ceil(2) => (index + 2).min(count - 1),
            4 if index % 2 == 1 => index - 1,
            8 if index % 2 == 0 && index + 1 < count => index + 1,
            _ => index,
        };
        if next == index {
            let preview_updated = display
                .preview
                .as_mut()
                .is_some_and(|preview| preview.update());
            if preview_updated {
                publish_snapshot(&display);
            }
            prepare_gallery_media(&mut display, &files);
            continue;
        }
        display.wallpaper_error = None;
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

enum GalleryMedia {
    Thumbnail(Arc<Wallpaper>),
    Animation(Arc<Wallpaper>, ImageQuality),
}

static GALLERY_MEDIA: std::sync::OnceLock<Option<std::sync::mpsc::SyncSender<GalleryMedia>>> =
    std::sync::OnceLock::new();

fn prepare_gallery_media(display: &mut Display, files: &[Arc<Wallpaper>]) {
    let Screen::Gallery { scroll, .. } = display.screen else {
        return;
    };
    if display.refreshing || display.media_pending {
        return;
    }
    let first = (scroll / ROW_PITCH * 2).min(files.len());
    let last = ((scroll + VIEW_HEIGHT).div_ceil(ROW_PITCH) * 2).min(files.len());
    let thumbnail = |files: &[Arc<Wallpaper>]| {
        files
            .iter()
            .find(|item| item.needs_thumbnail())
            .map(|item| GalleryMedia::Thumbnail(item.clone()))
    };
    let quality = wallpaper::settings().quality;
    let job = thumbnail(&files[first..last])
        .or_else(|| {
            gallery_preview_target(display, files)
                .filter(|item| display.preview_attempt != Some((item.id, quality)))
                .map(|item| GalleryMedia::Animation(item.clone(), quality))
        })
        .or_else(|| thumbnail(&files[last..(last + 2).min(files.len())]))
        .or_else(|| thumbnail(&files[first.saturating_sub(2)..first]));
    let Some(job) = job else {
        return;
    };
    let worker = GALLERY_MEDIA.get_or_init(|| {
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("BSVI gallery media".into())
            .spawn(move || {
                while let Ok(job) = receiver.recv() {
                    load_gallery_media(job);
                }
            })
            .ok()?;
        Some(sender)
    });
    if let Some(sender) = worker
        && sender.try_send(job).is_ok()
    {
        display.media_pending = true;
    }
}

fn load_gallery_media(job: GalleryMedia) {
    let (item, frames, quality) = match job {
        GalleryMedia::Thumbnail(item) => {
            item.prepare_thumbnail();
            (item, None, None)
        }
        GalleryMedia::Animation(item, quality) => {
            let frames = item.prepare_animation(quality);
            (item, frames, Some(quality))
        }
    };
    let mut display = DISPLAY.lock().unwrap_or_else(|e| e.into_inner());
    display.media_pending = false;
    let screen = display.screen;
    let Screen::Gallery { selected, scroll } = screen else {
        return;
    };
    if !found() || display.refreshing {
        return;
    }
    let (files, active) = wallpaper::gallery(display.gallery_filter);
    if quality.is_none() {
        let first = (scroll / ROW_PITCH * 2).min(files.len());
        let last = ((scroll + VIEW_HEIGHT).div_ceil(ROW_PITCH) * 2).min(files.len());
        if files[first..last]
            .iter()
            .any(|visible| visible.id == item.id)
        {
            show(&mut display, screen, &files, active.as_deref());
        }
    } else if let Some(quality) = quality
        && let settings = wallpaper::settings()
        && quality == settings.quality
        && let Some(interval) = settings.animation_fps.interval()
        && gallery_preview_target(&display, &files).is_some_and(|focused| focused.id == item.id)
    {
        display.preview_attempt = Some((item.id, quality));
        if let Some(frames) = frames {
            let now = std::time::Instant::now();
            display.preview = Some(GalleryPreview {
                applied: wallpaper::is_selected(&item, active.as_deref()),
                item,
                frames,
                quality,
                interval,
                origin: gallery_card_origin(selected, scroll),
                started: now,
                next: now,
                card: None,
            });
            publish_snapshot(&display);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gallery_menu_and_preview_volume_render_with_keyboard_style_focus() {
        let mut display = DISPLAY.lock().unwrap_or_else(|error| error.into_inner());
        display.gallery_header = Some(3);
        let screen = Screen::Gallery {
            selected: 0,
            scroll: 0,
        };
        let gallery = render(&display, screen, &[], None);
        let menu = draw_gallery_menu(gallery.clone(), 0);
        let settings = draw_settings(
            SETTINGS_PREVIEW,
            None,
            &UpdateStatus::Current,
            update::Install::Idle,
        );
        let color = |frame: &Frame, x, y| {
            let offset = (y * WIDTH + x) * 4;
            <[u8; 4]>::try_from(&frame.rgba[offset..offset + 4]).unwrap()
        };
        assert_eq!(color(&gallery, 450, 21), LAVENDER);
        let wallpaper_menu =
            draw_wallpaper_actions(gallery.clone(), None, ContextAction::Menu(0), None);
        assert_eq!(color(&gallery, 80, 128), LAVENDER);
        assert_eq!(color(&gallery, 235, 128), [61, 57, 73, 255]);
        assert_eq!(color(&menu, 45, 799), LAVENDER);
        assert_eq!(color(&menu, 45, 799), color(&wallpaper_menu, 45, 799));
        assert_eq!(color(&menu, 120, 845), color(&wallpaper_menu, 120, 845));
        assert_eq!(color(&settings, 46, 609), LAVENDER);
        display.screen = screen;
        drop(display);
        confirm();
        let display = DISPLAY.lock().unwrap_or_else(|error| error.into_inner());
        assert_eq!(display.gallery_menu, Some(0));
        drop(display);
        assert!(back());
        let mut display = DISPLAY.lock().unwrap_or_else(|error| error.into_inner());
        assert!(display.gallery_menu.is_none());
        assert_eq!(display.gallery_header, Some(3));
        display.gallery_header = None;
        display.screen = Screen::Home;
    }

    #[test]
    fn all_settings_selects_draw_the_same_radio_states_as_language() {
        let mut pixels = BACKGROUND.repeat(WIDTH * 1024);
        for menu in [
            SettingsSelect::Fps,
            SettingsSelect::Quality,
            SettingsSelect::Random,
            SettingsSelect::Language,
        ] {
            draw_settings_select(&mut pixels, menu, 224, 0, Some(1));
            let center = |choice: usize| ((224 + 71 + choice * 52 + 25) * WIDTH + 450) * 4;
            let active = center(0);
            let focused_inactive = center(1);
            assert_eq!(&pixels[active..active + 4], &LAVENDER);
            assert_eq!(
                &pixels[focused_inactive..focused_inactive + 4],
                &[51, 43, 67, 255]
            );
        }
    }

    #[test]
    fn tab_inputs_wrap_without_affecting_directional_navigation() {
        use wallpaper::Filter::{All, Animated, Favorites};
        assert!(gallery_tab_for_input(All, GALLERY_RB | 2) == Some(Favorites));
        assert!(gallery_tab_for_input(Favorites, GALLERY_RB) == Some(Animated));
        assert!(gallery_tab_for_input(Animated, GALLERY_RB) == Some(All));
        assert!(gallery_tab_for_input(All, GALLERY_LB) == Some(Animated));
        assert!(gallery_tab_for_input(All, 8).is_none());
        assert!(gallery_tab_for_input(All, GALLERY_LB | GALLERY_RB).is_none());
    }

    #[test]
    fn gallery_scroll_reaches_beyond_old_limit_and_clamps_when_library_shrinks() {
        assert_eq!(follow_focus(0, 0, 232), 0);
        let tail = follow_focus(231, 0, 232);
        assert_eq!(tail, content_height(232) - VIEW_HEIGHT);
        assert_eq!(follow_focus(0, tail, 1), 0);
    }
}
