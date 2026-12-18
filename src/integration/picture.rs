use super::observer::cell;
use super::{hooks::HookSpec, pe_scan};
use crate::wallpaper::{self, ImageQuality};
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const KEY: u64 = 0x4253_5649_5048_4F4E;

fn details(key: u64) -> Option<(u32, u16, u16)> {
    match key {
        KEY if READY.load(Ordering::Acquire) => Some((HASH, 512, 512)),
        _ if (GIF_KEY..GIF_KEY + u64::from(GIF_KEY_SPACE)).contains(&key) => GIF_TEXTURES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|frame| frame.key == key)
            .map(|frame| {
                let [width, height] = frame.variant.2.gif_size();
                (GIF_HASH + (key - GIF_KEY) as u32, width, height)
            }),
        _ if is_bsvi_wallpaper(key) => {
            let variant = (key - WALLPAPER_KEY) as usize;
            let id = variant / WALLPAPER_VARIANTS;
            let quality = ImageQuality::OPTIONS[variant % WALLPAPER_VARIANTS / BLUR_VARIANTS];
            let level = variant % BLUR_VARIANTS;
            REGISTERED
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&id)
                .filter(|item| {
                    let textures = item.textures(quality);
                    level == 0 && textures.ready.load(Ordering::Acquire)
                        || level > 0 && textures.blurred[level - 1].ready.load(Ordering::Acquire)
                })
                .map(|_| {
                    let [width, height] = quality.still_size();
                    (WALLPAPER_HASH + variant as u32, width, height)
                })
        }
        _ => None,
    }
}
const HASH: u32 = 0x4253_5649;
pub const LABEL_HASH: u32 = 0xEE42_0C71;
const PIXELS: &[u8; 512 * 512 * 4] = include_bytes!(concat!(env!("OUT_DIR"), "/bsvi.rgba"));
static IMAGE: AtomicUsize = AtomicUsize::new(0);
static READY: AtomicBool = AtomicBool::new(false);
static ATTEMPTED: AtomicBool = AtomicBool::new(false);
static ORIGINAL: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

type Ptr = *mut c_void;
macro_rules! at {
    ($image:expr, $rva:expr, $ty:ty) => {
        std::mem::transmute::<usize, $ty>($image + $rva)
    };
}

pub fn specs(image: usize) -> [HookSpec; 4] {
    IMAGE.store(image, Ordering::Release);
    [
        HookSpec {
            name: "picture resolver",
            rva: 0x0403_7A10,
            stolen: 9,
            expected: &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x58],
            replacement: resolve as *const () as usize,
        },
        HookSpec {
            name: "picture ready",
            rva: 0x013B_8A20,
            stolen: 6,
            expected: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54],
            replacement: ready as *const () as usize,
        },
        HookSpec {
            name: "picture size",
            rva: 0x015B_E960,
            stolen: 5,
            expected: &[0x56, 0x48, 0x83, 0xEC, 0x20, 0x48, 0xC7, 0x01],
            replacement: size as *const () as usize,
        },
        HookSpec {
            name: "label lookup",
            rva: 0x0375_80D0,
            stolen: 6,
            expected: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54],
            replacement: label as *const () as usize,
        },
    ]
}
pub fn publish(originals: &[usize]) {
    for (slot, address) in ORIGINAL.iter().zip(originals) {
        slot.store(*address, Ordering::Release);
    }
}

#[repr(C, align(16))]
struct Aligned([u8; 16]);

unsafe extern "system" fn resolve(context: Ptr, data: Ptr, key: u64, place: Ptr) -> Ptr {
    unsafe {
        if let Some((hash, _, _)) = details(key).filter(|_| !context.is_null() && !data.is_null()) {
            let mut rect = Aligned([0; 16]);
            if pe_scan::read_memory(place as usize, &mut rect.0) {
                if let Some(renderer) = cell(context as u64 + 0x18).filter(|value| *value != 0) {
                    let mut flags = [0; 4];
                    if pe_scan::read_memory(data as usize + 0x10, &mut flags) {
                        let lookup = at!(
                            IMAGE.load(Ordering::Acquire),
                            0x01A2_FED0,
                            unsafe extern "system" fn(u64, u32, u64, u32, *const Aligned) -> Ptr
                        );
                        return lookup(renderer, u32::from_le_bytes(flags), key, hash, &rect);
                    }
                }
            }
        }
        at!(
            ORIGINAL[0].load(Ordering::Acquire),
            0,
            unsafe extern "system" fn(Ptr, Ptr, u64, Ptr) -> Ptr
        )(context, data, key, place)
    }
}

unsafe extern "system" fn ready(reference: Ptr) -> u8 {
    unsafe {
        if !reference.is_null() && cell(reference as u64 + 8).and_then(details).is_some() {
            return 1;
        }
        at!(
            ORIGINAL[1].load(Ordering::Acquire),
            0,
            unsafe extern "system" fn(Ptr) -> u8
        )(reference)
    }
}

unsafe extern "system" fn size(out: *mut [f32; 2], key: u64) {
    unsafe {
        if let Some((_, width, height)) = details(key).filter(|_| !out.is_null()) {
            out.write([width.into(), height.into()]);
        } else {
            at!(
                ORIGINAL[2].load(Ordering::Acquire),
                0,
                unsafe extern "system" fn(*mut [f32; 2], u64)
            )(out, key);
        }
    }
}

type Method = unsafe extern "system" fn(Ptr, i32, Ptr) -> bool;
#[repr(C)]
struct Label {
    methods: &'static [Method; 6],
    text: &'static u8,
}
static LABEL: Label = Label {
    methods: &[empty, words, empty, empty, empty, empty],
    text: &b"BSVI\0"[0],
};
unsafe extern "system" fn empty(_: Ptr, _: i32, _: Ptr) -> bool {
    false
}
unsafe extern "system" fn words(_: Ptr, _: i32, record: Ptr) -> bool {
    if record.is_null() {
        return false;
    }
    unsafe {
        record
            .cast::<u8>()
            .add(0x18)
            .cast::<*const u8>()
            .write_unaligned(LABEL.text);
    }
    super::observer::log_event("Phone label: renderer requested BSVI text");
    true
}
unsafe extern "system" fn label(
    table: *mut u64,
    hash: u32,
    exact: u8,
    found: *mut u64,
) -> *const c_void {
    unsafe {
        if hash == LABEL_HASH && READY.load(Ordering::Acquire) {
            for output in [table, found] {
                if !output.is_null() {
                    output.write_unaligned(0xFFFF_FFFE_A5B6_7FD4);
                }
            }
            return (&LABEL as *const Label).cast();
        }
        at!(
            ORIGINAL[3].load(Ordering::Acquire),
            0,
            unsafe extern "system" fn(*mut u64, u32, u8, *mut u64) -> *const c_void
        )(table, hash, exact, found)
    }
}

pub unsafe fn register(image: usize) -> Result<u64, &'static str> {
    unsafe { register_texture(image, KEY, HASH, [512, 512], PIXELS, &READY, &ATTEMPTED) }
        .map(|_| KEY)
}

pub fn is_bsvi_wallpaper(key: u64) -> bool {
    (GIF_KEY..GIF_KEY + u64::from(GIF_KEY_SPACE)).contains(&key)
        || (WALLPAPER_KEY..WALLPAPER_KEY + u64::from(WALLPAPER_HASH_SPACE)).contains(&key)
}

const GIF_KEY: u64 = 0x4253_5649_4749_0000;
const GIF_HASH: u32 = 0x5400_0000;
const GIF_KEY_SPACE: u32 = 0x0100_0000;
const GIF_SLOTS: usize = 128;
// A full 48-frame high-quality animation needs 24 MiB of texture pixels.
const GIF_TEXTURE_BYTES: usize = 64 * 1024 * 1024;
const RETIRE_AFTER: Duration = Duration::from_millis(250);
pub const TEXTURES_BUSY: &str = "animation textures still in use";

#[derive(Clone, Copy)]
struct NativeTexture {
    slot: u32,
    dictionary: usize,
}

type AnimationVariant = (usize, u8, ImageQuality);

struct GifTexture {
    key: u64,
    frame: usize,
    variant: AnimationVariant,
    pixels: Box<[u8]>,
    native: NativeTexture,
    last_used: Instant,
}

static GIF_TEXTURES: Mutex<Vec<GifTexture>> = Mutex::new(Vec::new());
static NEXT_GIF_KEY: AtomicUsize = AtomicUsize::new(0);

/// Call while holding the game's UI lock, as for the still wallpaper.
pub unsafe fn register_gif_frame(
    image: usize,
    wallpaper: &crate::wallpaper::Wallpaper,
    index: usize,
    blur: u8,
    quality: ImageQuality,
    previous: u64,
) -> Result<u64, &'static str> {
    let now = Instant::now();
    let variant = (wallpaper.id, blur, quality);
    {
        let mut textures = GIF_TEXTURES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(texture) = textures.iter_mut().find(|texture| texture.key == previous) {
            texture.last_used = now;
        }
        if let Some(texture) = textures
            .iter_mut()
            .find(|texture| texture.variant == variant && texture.frame == index)
        {
            texture.last_used = now;
            return Ok(texture.key);
        }
    }

    let dimensions = quality.gif_size();
    let [width, height] = dimensions.map(usize::from);
    reserve_animation_texture(
        &GIF_TEXTURES,
        variant,
        previous,
        width * height * 4,
        now,
        |key, native| {
            if !supports_texture_removal(image) {
                return Err("animation texture removal unavailable for this game build");
            }
            Ok(unsafe { retire_texture(image, key, native) })
        },
    )?;
    let animation = wallpaper
        .animation(quality)
        .ok_or("animation unavailable")?;
    let pixels = &animation.get(index).ok_or("missing animation frame")?.0;
    let pixels = if blur == 0 {
        pixels.clone()
    } else {
        wallpaper::blur_image(
            pixels,
            width,
            height,
            (usize::from(blur) * (width / 128) * 6).div_ceil(100),
        )
    };
    let id = NEXT_GIF_KEY.fetch_add(1, Ordering::Relaxed);
    let id = u32::try_from(id)
        .ok()
        .filter(|id| *id < GIF_KEY_SPACE)
        .ok_or("animation texture identifiers exhausted")?;
    let key = GIF_KEY + u64::from(id);
    let native = unsafe {
        register_texture(
            image,
            key,
            GIF_HASH + id,
            dimensions,
            &pixels,
            &AtomicBool::new(false),
            &AtomicBool::new(false),
        )?
    }
    .ok_or("animation texture was not registered")?;

    GIF_TEXTURES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(GifTexture {
            key,
            frame: index,
            variant,
            pixels,
            native,
            last_used: now,
        });
    Ok(key)
}

fn animation_texture_fits(count: usize, bytes: usize, additional: usize) -> bool {
    count < GIF_SLOTS && bytes + additional <= GIF_TEXTURE_BYTES
}

fn reserve_animation_texture(
    cache: &Mutex<Vec<GifTexture>>,
    variant: AnimationVariant,
    previous: u64,
    additional: usize,
    now: Instant,
    mut retire: impl FnMut(u64, NativeTexture) -> Result<bool, &'static str>,
) -> Result<(), &'static str> {
    let (mut count, mut bytes, mut candidates) = {
        let textures = cache.lock().unwrap_or_else(|e| e.into_inner());
        let count = textures.len();
        let bytes = textures.iter().map(|texture| texture.pixels.len()).sum();
        if animation_texture_fits(count, bytes, additional) {
            return Ok(());
        }
        let candidates = textures
            .iter()
            .filter(|texture| {
                texture.variant != variant
                    && texture.key != previous
                    && now.duration_since(texture.last_used) >= RETIRE_AFTER
            })
            .map(|texture| {
                (
                    texture.last_used,
                    texture.key,
                    texture.native,
                    texture.pixels.len(),
                )
            })
            .collect::<Vec<_>>();
        (count, bytes, candidates)
    };
    candidates.sort_unstable_by_key(|candidate| candidate.0);
    for (_, key, native, size) in candidates {
        if retire(key, native)? {
            cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|texture| texture.key != key);
            count -= 1;
            bytes -= size;
            if animation_texture_fits(count, bytes, additional) {
                return Ok(());
            }
        }
    }
    Err(TEXTURES_BUSY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_quality_animations_reclaim_inactive_textures_across_switches() {
        let cache = Mutex::new(Vec::new());
        let start = Instant::now();
        let bytes_per_frame = 256 * 512 * 4;
        let mut previous = 0;
        let mut retired = 0;
        for wallpaper in 0..3 {
            let variant = (wallpaper, 0, ImageQuality::High);
            let now = start + Duration::from_secs(wallpaper as u64);
            for frame in 0..48 {
                reserve_animation_texture(
                    &cache,
                    variant,
                    previous,
                    bytes_per_frame,
                    now,
                    |key, _| {
                        assert_ne!(key, previous);
                        retired += 1;
                        Ok(true)
                    },
                )
                .unwrap();
                let key = GIF_KEY + (wallpaper * 48 + frame) as u64;
                cache.lock().unwrap().push(GifTexture {
                    key,
                    frame,
                    variant,
                    pixels: vec![0; bytes_per_frame].into_boxed_slice(),
                    native: NativeTexture {
                        slot: 0,
                        dictionary: 0,
                    },
                    last_used: now,
                });
                previous = key;
            }
        }
        let textures = cache.lock().unwrap();
        assert_eq!(
            textures
                .iter()
                .filter(|texture| texture.variant.0 == 2)
                .count(),
            48
        );
        assert_eq!(retired, 144 - GIF_TEXTURE_BYTES / bytes_per_frame);
        assert_eq!(textures.len() * bytes_per_frame, GIF_TEXTURE_BYTES);
    }
}

const PICTURE_STORE: usize = 0x0AB4_2E88;
const PICTURE_STORE_VTABLE: usize = 0x061C_F7C0;
const STORE_SLOT: usize = 0x0003_B530;
const STREAMING_ID: usize = 0x04D9_EDB0;
const STREAMING_REFERENCES: usize = 0x0503_F4F0;
const STREAMING_BUSY: usize = 0x04E5_1F40;
const STREAMING_REMOVE: usize = 0x0259_68D0;
const STORE_REMOVE: usize = 0x0222_6DA0;
const PICTURE_EXISTS: usize = 0x01D5_A310;

fn supports_texture_removal(image: usize) -> bool {
    static SUPPORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        [
            (STORE_SLOT, [0x81, 0xe2, 0xff, 0xff, 0x3f, 0x00, 0x41, 0xb8]),
            (
                STREAMING_ID,
                [0x41, 0x81, 0xe0, 0xff, 0xff, 0x3f, 0x00, 0x41],
            ),
            (
                STREAMING_REFERENCES,
                [0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec],
            ),
            (
                STREAMING_BUSY,
                [0x56, 0x48, 0x83, 0xec, 0x20, 0x89, 0xce, 0xe8],
            ),
            (
                STREAMING_REMOVE,
                [0x56, 0x48, 0x83, 0xec, 0x20, 0x89, 0xce, 0xe8],
            ),
            (
                STORE_REMOVE,
                [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x89],
            ),
        ]
        .into_iter()
        .all(|(rva, expected)| {
            let mut bytes = [0; 8];
            pe_scan::read_memory(image + rva, &mut bytes) && bytes == expected
        })
    })
}

/// Matches the game's picture retirement sequence. The caller holds the UI lock.
unsafe fn retire_texture(image: usize, key: u64, texture: NativeTexture) -> bool {
    let store = image + PICTURE_STORE;
    let vtable = image + PICTURE_STORE_VTABLE;
    if cell(store as u64) != Some(vtable as u64)
        || cell((vtable + 0xe8) as u64) != Some((image + STORE_REMOVE) as u64)
    {
        return false;
    }
    let mut module = [0; 4];
    if !pe_scan::read_memory(store + 8, &mut module) {
        return false;
    }
    let module = u32::from_le_bytes(module);
    let NativeTexture { slot, dictionary } = texture;
    unsafe {
        let exists = at!(
            image,
            PICTURE_EXISTS,
            unsafe extern "system" fn(usize, u64) -> bool
        );
        if !exists(store, key) {
            return false;
        }
        let slot_entry = at!(
            image,
            STORE_SLOT,
            unsafe extern "system" fn(usize, u32) -> *mut usize
        )(store, slot);
        if cell(slot_entry as u64) != Some(dictionary as u64) {
            return false;
        }
        let references = at!(
            image,
            STREAMING_REFERENCES,
            unsafe extern "system" fn(u32, u32) -> i32
        );
        if references(module, slot) > 1 {
            return false;
        }
        let mut streaming = 0;
        at!(
            image,
            STREAMING_ID,
            unsafe extern "system" fn(u32, *mut u32, u32)
        )(module, &mut streaming, slot);
        if at!(
            image,
            STREAMING_BUSY,
            unsafe extern "system" fn(u32) -> bool
        )(streaming)
        {
            return false;
        }
        drop_dictionary(dictionary as Ptr);
        at!(image, STREAMING_REMOVE, unsafe extern "system" fn(u32))(streaming);
        slot_entry.write(0);
        at!(image, STORE_REMOVE, unsafe extern "system" fn(usize, u32))(store, slot);
    }
    true
}

const BLUR_VARIANTS: usize = wallpaper::BLUR_LEVELS + 1;
const WALLPAPER_VARIANTS: usize = BLUR_VARIANTS * ImageQuality::OPTIONS.len();
const WALLPAPER_HASH_SPACE: u32 = 0x0100_0000;
const WALLPAPER_KEY: u64 = 0x4253_5750_0000_0000;
const WALLPAPER_HASH: u32 = 0x5300_0000;
static REGISTERED: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<usize, std::sync::Arc<crate::wallpaper::Wallpaper>>>,
> = std::sync::LazyLock::new(Default::default);

/// Call while holding the game's UI lock, as for the icon.
pub unsafe fn register_wallpaper(
    image: usize,
    wallpaper: &std::sync::Arc<crate::wallpaper::Wallpaper>,
    blur: u8,
    quality: ImageQuality,
) -> Result<u64, &'static str> {
    let level = usize::from(blur / wallpaper::BLUR_STEP);
    let variant = wallpaper
        .id
        .checked_mul(WALLPAPER_VARIANTS)
        .and_then(|value| value.checked_add(quality as usize * BLUR_VARIANTS + level))
        .filter(|&value| value < WALLPAPER_HASH_SPACE as usize)
        .ok_or("wallpaper texture identifiers exhausted")? as u32;
    let key = WALLPAPER_KEY + u64::from(variant);
    let textures = wallpaper.textures(quality);
    let (ready, attempted) = if level > 0 {
        let texture = &textures.blurred[level - 1];
        (&texture.ready, &texture.attempted)
    } else {
        (&textures.ready, &textures.attempted)
    };
    let result = unsafe {
        register_texture(
            image,
            key,
            WALLPAPER_HASH + variant,
            quality.still_size(),
            wallpaper.pixels_for(blur, quality)?,
            ready,
            attempted,
        )
    };
    if result.is_ok() {
        let mut registered = REGISTERED.lock().unwrap_or_else(|e| e.into_inner());
        registered
            .entry(wallpaper.id)
            .or_insert_with(|| wallpaper.clone());
    }
    result.map(|_| key)
}

unsafe fn register_texture(
    image: usize,
    key: u64,
    hash: u32,
    dimensions: [u16; 2],
    pixels: &[u8],
    ready: &AtomicBool,
    attempted: &AtomicBool,
) -> Result<Option<NativeTexture>, &'static str> {
    if ready.load(Ordering::Acquire) {
        return Ok(None);
    }
    let store = image + PICTURE_STORE;
    if cell(store as u64) != Some((image + PICTURE_STORE_VTABLE) as u64) {
        return Err("picture store unavailable");
    }
    if attempted.swap(true, Ordering::AcqRel) {
        return Err("picture registration already attempted");
    }
    let native = unsafe {
        let exists = at!(
            image,
            PICTURE_EXISTS,
            unsafe extern "system" fn(usize, u64) -> bool
        );
        if exists(store, key) {
            return Err("picture key collision");
        }
        let [w0, w1] = dimensions[0].to_le_bytes();
        let [h0, h1] = dimensions[1].to_le_bytes();
        let desc: [u8; 16] = [w0, w1, h0, h1, 1, 0, 1, 0x1c, 0xff, 0, 1, 0, 0, 0, 0, 0];
        let source = [pixels.as_ptr() as u64, pixels.len() as u64, 0, 0, 0];
        let mut extra = [0u8; 0x30];
        let create = at!(
            image,
            0x0034_BEB0,
            unsafe extern "system" fn(
                u64,
                *const u8,
                u32,
                u32,
                *const u64,
                u32,
                u8,
                *mut u8,
                u64,
                Ptr,
            ) -> Ptr
        );
        let texture = create(
            0,
            desc.as_ptr(),
            0,
            2,
            source.as_ptr(),
            8,
            0,
            extra.as_mut_ptr(),
            0,
            std::ptr::null_mut(),
        );
        if texture.is_null() {
            return Err("texture creation failed");
        }
        let allocate = at!(image, 0x04F9_7130, unsafe extern "system" fn(usize) -> Ptr);
        let dictionary = allocate(0x40);
        let release = at!(image, 0x04FB_0380, unsafe extern "system" fn(Ptr));
        if dictionary.is_null() {
            release(texture);
            return Err("dictionary allocation failed");
        }
        at!(image, 0x01D5_A370, unsafe extern "system" fn(Ptr) -> Ptr)(dictionary);
        if !at!(
            image,
            0x05C0_61F0,
            unsafe extern "system" fn(Ptr, u32, Ptr) -> bool
        )(dictionary, hash, texture)
        {
            drop_dictionary(dictionary);
            release(texture);
            return Err("dictionary rejected texture");
        }
        let mut store = store;
        let mut slot = 0x3f_ffff;
        at!(
            image,
            0x01D5_A3E0,
            unsafe extern "system" fn(*mut usize, *mut u32, u64, Ptr)
        )(&mut store, &mut slot, key, dictionary);
        if slot == 0x3f_ffff {
            drop_dictionary(dictionary);
            return Err("picture store rejected dictionary");
        }
        NativeTexture {
            slot,
            dictionary: dictionary as usize,
        }
    };
    ready.store(true, Ordering::Release);
    Ok(Some(native))
}

unsafe fn drop_dictionary(dictionary: Ptr) {
    unsafe {
        use std::sync::atomic::AtomicU32;
        let refs = &*dictionary.cast::<u8>().add(0x18).cast::<AtomicU32>();
        if refs.fetch_sub(1, Ordering::AcqRel) == 1 {
            let vtable = dictionary.cast::<*const usize>().read();
            at!(vtable.read(), 0, unsafe extern "system" fn(Ptr, i32))(dictionary, 1);
        }
    }
}
