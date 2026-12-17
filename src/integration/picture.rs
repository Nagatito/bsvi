use super::observer::cell;
use super::{hooks::HookSpec, pe_scan};
use crate::wallpaper::{self, ImageQuality};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const KEY: u64 = 0x4253_5649_5048_4F4E;

fn details(key: u64) -> Option<(u32, u16, u16)> {
    match key {
        KEY if READY.load(Ordering::Acquire) => Some((HASH, 512, 512)),
        _ if (GIF_KEY..GIF_KEY + GIF_SLOTS as u64).contains(&key) => GIF_TEXTURES
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get((key - GIF_KEY) as usize)
            .filter(|frame| frame.ready.load(Ordering::Acquire))
            .map(|frame| {
                let [width, height] = frame.variant.3.gif_size();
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
}

pub fn is_bsvi_wallpaper(key: u64) -> bool {
    (GIF_KEY..GIF_KEY + GIF_SLOTS as u64).contains(&key)
        || (WALLPAPER_KEY..WALLPAPER_KEY + u64::from(WALLPAPER_HASH_SPACE)).contains(&key)
}

const GIF_KEY: u64 = 0x4253_5649_4749_0000;
const GIF_HASH: u32 = 0x4253_9000;
const GIF_SLOTS: usize = 128;
// A full 48-frame high-quality GIF needs 24 MiB of texture pixels.
const GIF_TEXTURE_BYTES: usize = 32 * 1024 * 1024;
struct GifTexture {
    variant: (usize, usize, u8, ImageQuality),
    pixels: Box<[u8]>,
    attempted: AtomicBool,
    ready: AtomicBool,
}
static GIF_TEXTURES: std::sync::Mutex<Vec<std::sync::Arc<GifTexture>>> =
    std::sync::Mutex::new(Vec::new());

pub unsafe fn register_gif_frame(
    image: usize,
    wallpaper: &crate::wallpaper::Wallpaper,
    index: usize,
    blur: u8,
    quality: ImageQuality,
) -> Result<u64, &'static str> {
    let dimensions = quality.gif_size();
    let [width, height] = dimensions.map(usize::from);
    let variant = (wallpaper.id, index, blur, quality);
    let (slot, texture) = {
        let mut frames = GIF_TEXTURES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((slot, frame)) = frames
            .iter()
            .enumerate()
            .find(|(_, frame)| frame.variant == variant)
        {
            (slot, frame.clone())
        } else {
            let bytes_in_use = frames.iter().map(|frame| frame.pixels.len()).sum::<usize>();
            if frames.len() >= GIF_SLOTS || bytes_in_use + width * height * 4 > GIF_TEXTURE_BYTES {
                return Err("GIF texture budget reached");
            }
            let animation = wallpaper
                .animation(quality)
                .ok_or("GIF animation unavailable")?;
            let pixels = &animation.get(index).ok_or("missing GIF frame")?.0;
            let texture = std::sync::Arc::new(GifTexture {
                variant,
                pixels: if blur == 0 {
                    pixels.clone()
                } else {
                    crate::wallpaper::blur_image(
                        pixels,
                        width,
                        height,
                        (usize::from(blur) * (width / 128) * 6).div_ceil(100),
                    )
                },
                attempted: AtomicBool::new(false),
                ready: AtomicBool::new(false),
            });
            let slot = frames.len();
            frames.push(texture.clone());
            (slot, texture)
        }
    };
    unsafe {
        register_texture(
            image,
            GIF_KEY + slot as u64,
            GIF_HASH + slot as u32,
            dimensions,
            &texture.pixels,
            &texture.ready,
            &texture.attempted,
        )
    }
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
    result
}

unsafe fn register_texture(
    image: usize,
    key: u64,
    hash: u32,
    dimensions: [u16; 2],
    pixels: &[u8],
    ready: &AtomicBool,
    attempted: &AtomicBool,
) -> Result<u64, &'static str> {
    if ready.load(Ordering::Acquire) {
        return Ok(key);
    }
    let store = image + 0x0AB4_2E88;
    if cell(store as u64) != Some((image + 0x061C_F7C0) as u64) {
        return Err("picture store unavailable");
    }
    if attempted.swap(true, Ordering::AcqRel) {
        return Err("picture registration already attempted");
    }
    unsafe {
        let exists = at!(
            image,
            0x01D5_A310,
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
    }
    ready.store(true, Ordering::Release);
    Ok(key)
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
