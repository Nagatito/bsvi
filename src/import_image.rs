use crate::wallpaper::ImageQuality;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::Win32::{
    Foundation::GENERIC_READ,
    Graphics::Imaging::*,
    System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
        StructuredStorage::{PROPVARIANT, PropVariantClear, PropVariantToUInt32},
    },
};
use windows::core::{Interface, PCWSTR, w};

mod webp;
pub use self::webp::{is_webp_bytes, validate_webp};

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crop {
    pub x: u16,
    pub y: u16,
    pub zoom: u16,
}
impl Default for Crop {
    fn default() -> Self {
        Self {
            x: 500,
            y: 500,
            zoom: 100,
        }
    }
}
impl Crop {
    pub fn rectangle(self, width: u32, height: u32) -> [u32; 4] {
        let h = (height.min(width.saturating_mul(2)) * 100 / u32::from(self.zoom.clamp(100, 300)))
            .max(1);
        let w = (h / 2).max(1);
        [
            (width - w) * u32::from(self.x.min(1000)) / 1000,
            (height - h) * u32::from(self.y.min(1000)) / 1000,
            w,
            h,
        ]
    }
}
pub struct Image {
    pub pixels: Box<[u8]>,
    pub width: u32,
    pub height: u32,
}
pub fn decode(path: &Path) -> Result<(Box<[u8]>, bool), String> {
    decode_crop(path, Crop::default(), ImageQuality::Standard.still_size())
}
pub fn decode_crop(path: &Path, crop: Crop, size: [u16; 2]) -> Result<(Box<[u8]>, bool), String> {
    if webp::is_webp(path) {
        return webp::first_frame(path, Some((crop, size)))
            .map(|(image, warning)| (image.pixels, warning));
    }
    let [width, height] = size.map(u32::from);
    load_image(path, Some(crop), (width, height)).map(|(image, warning)| (image.pixels, warning))
}
pub fn editor_image(path: &Path) -> Result<Image, String> {
    if webp::is_webp(path) {
        return webp::first_frame(path, None).map(|(image, _)| image);
    }
    if is_gif(path) {
        let (mut frames, width, height, _) =
            compose_gif(path, None, ImageQuality::Standard, false)?;
        return Ok(Image {
            pixels: frames.remove(0).0,
            width: width as u32,
            height: height as u32,
        });
    }
    load_image(path, None, (256, 512)).map(|(image, _)| image)
}
pub fn thumbnail(path: &Path, crop: Crop) -> Result<(Box<[u8]>, bool), String> {
    let width = crate::wallpaper::THUMB_WIDTH;
    let height = crate::wallpaper::THUMB_HEIGHT;
    if is_gif(path) {
        let (pixels, warning) = gif_first_frame(path, crop, ImageQuality::Standard)?;
        return Ok((
            resize_gif_frame(
                &pixels,
                ImageQuality::Standard.gif_size(),
                [width as u16, height as u16],
            ),
            warning,
        ));
    }
    decode_crop(path, crop, [width as u16, height as u16])
}

fn load_image(path: &Path, crop: Option<Crop>, size: (u32, u32)) -> Result<(Image, bool), String> {
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() }.map_err(|e| e.to_string())?;
    let _apartment = Apartment;
    let name: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    (|| -> windows::core::Result<_> {
        unsafe {
            let factory: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let decoder = factory.CreateDecoderFromFilename(
                PCWSTR(name.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )?;
            let frame = decoder.GetFrame(0)?;
            let source: IWICBitmapSource = frame.cast()?;
            let (mut width, mut height) = (0, 0);
            source.GetSize(&mut width, &mut height)?;
            if width == 0 || height == 0 || u64::from(width) * u64::from(height) > 40_000_000 {
                return Err(windows::core::Error::new(
                    windows::core::HRESULT(0x80070057u32 as i32),
                    "image exceeds the 40 megapixel limit",
                ));
            }
            let rotation = match orientation(&frame) {
                2 => WICBitmapTransformFlipHorizontal,
                3 => WICBitmapTransformRotate180,
                4 => WICBitmapTransformFlipVertical,
                5 => WICBitmapTransformOptions(
                    WICBitmapTransformRotate90.0 | WICBitmapTransformFlipHorizontal.0,
                ),
                6 => WICBitmapTransformRotate90,
                7 => WICBitmapTransformOptions(
                    WICBitmapTransformRotate270.0 | WICBitmapTransformFlipHorizontal.0,
                ),
                8 => WICBitmapTransformRotate270,
                _ => WICBitmapTransformRotate0,
            };
            let source = if rotation == WICBitmapTransformRotate0 {
                source
            } else {
                let rotate = factory.CreateBitmapFlipRotator()?;
                rotate.Initialize(&source, rotation)?;
                rotate.cast::<IWICBitmapSource>()?
            };
            source.GetSize(&mut width, &mut height)?;
            let warning = width >= height;
            let (source, output_width, output_height) = if let Some(crop) = crop {
                let [x, y, w, h] = crop.rectangle(width, height);
                let rect = WICRect {
                    X: x as i32,
                    Y: y as i32,
                    Width: w as i32,
                    Height: h as i32,
                };
                let clip = factory.CreateBitmapClipper()?;
                clip.Initialize(&source, &rect)?;
                (clip.cast::<IWICBitmapSource>()?, size.0, size.1)
            } else {
                let largest = width.max(height);
                let scale = largest.min(1024);
                (
                    source,
                    ((u64::from(width) * u64::from(scale) / u64::from(largest)) as u32).max(1),
                    ((u64::from(height) * u64::from(scale) / u64::from(largest)) as u32).max(1),
                )
            };
            let scale = factory.CreateBitmapScaler()?;
            scale.Initialize(
                &source,
                output_width,
                output_height,
                WICBitmapInterpolationModeFant,
            )?;
            let rgba = factory.CreateFormatConverter()?;
            rgba.Initialize(
                &scale,
                &GUID_WICPixelFormat32bppRGBA,
                WICBitmapDitherTypeNone,
                None::<&IWICPalette>,
                0.0,
                WICBitmapPaletteTypeCustom,
            )?;
            let mut pixels =
                vec![0; (output_width * output_height * 4) as usize].into_boxed_slice();
            rgba.CopyPixels(std::ptr::null(), output_width * 4, &mut pixels)?;
            for pixel in pixels.chunks_exact_mut(4) {
                let alpha = u16::from(pixel[3]);
                for channel in &mut pixel[..3] {
                    *channel = ((u16::from(*channel) * alpha + 26 * (255 - alpha)) / 255) as u8;
                }
                pixel[3] = 255;
            }
            Ok((
                Image {
                    pixels,
                    width: output_width,
                    height: output_height,
                },
                warning,
            ))
        }
    })()
    .map_err(|error| error.to_string())
}

unsafe fn orientation(frame: &IWICBitmapFrameDecode) -> u32 {
    unsafe {
        let Ok(reader) = frame.GetMetadataQueryReader() else {
            return 1;
        };
        for key in [w!("/app1/ifd/{ushort=274}"), w!("/ifd/{ushort=274}")] {
            let mut value = PROPVARIANT::default();
            let read = reader.GetMetadataByName(key, &mut value);
            let orientation = read.and_then(|_| PropVariantToUInt32(&value));
            let _ = PropVariantClear(&mut value);
            if let Ok(value) = orientation {
                return value;
            }
        }
        1
    }
}
const GIF_PLAYBACK_FRAMES: u32 = 48;
pub type GifFrame = (Box<[u8]>, u32);

/// Advance the scheduled deadline without accumulating time lost to render polling.
pub fn next_gif_tick(
    now: std::time::Instant,
    deadline: std::time::Instant,
    interval: std::time::Duration,
) -> std::time::Instant {
    let late = now.saturating_duration_since(deadline).as_nanos() % interval.as_nanos();
    now + (interval - std::time::Duration::from_nanos(late as u64))
}

pub fn gif_frame_at(frames: &[GifFrame], elapsed_ms: u64) -> usize {
    let cycle: u64 = frames.iter().map(|frame| u64::from(frame.1)).sum();
    let mut offset = elapsed_ms % cycle;
    frames
        .iter()
        .position(|frame| {
            let duration = u64::from(frame.1);
            if offset < duration {
                return true;
            }
            offset -= duration;
            false
        })
        .expect("GIF frame durations cover the cycle")
}

#[cfg(test)]
mod tests {
    use super::gif_frame_at;

    #[test]
    fn gif_deadlines_keep_the_selected_cadence_when_polls_are_late() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let interval = Duration::from_millis(40);
        let next = super::next_gif_tick(start, start, interval);
        assert_eq!(next, start + Duration::from_millis(40));
        let late = start + Duration::from_millis(54);
        assert_eq!(
            super::next_gif_tick(late, next, interval),
            start + Duration::from_millis(80)
        );
        let much_later = start + Duration::from_millis(146);
        assert_eq!(
            super::next_gif_tick(much_later, next, interval),
            start + Duration::from_millis(160)
        );
    }

    #[test]
    fn gif_timing_keeps_variable_delays_when_updates_skip_frames() {
        let frames = [40, 40, 160].map(|delay| (Vec::new().into_boxed_slice(), delay));
        assert_eq!(gif_frame_at(&frames, 0), 0);
        assert_eq!(gif_frame_at(&frames, 40), 1);
        assert_eq!(gif_frame_at(&frames, 134), 2);
        assert_eq!(gif_frame_at(&frames, 239), 2);
        assert_eq!(gif_frame_at(&frames, 240), 0);
        assert_eq!(gif_frame_at(&frames, 320), 2);
    }
}

pub fn is_gif(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"))
}

pub fn animation_frame_count(path: &Path) -> u32 {
    let count = if webp::is_webp(path) {
        webp::frame_count(path)
    } else if is_gif(path) {
        gif_frame_count(path).unwrap_or(0)
    } else {
        0
    };
    count.min(GIF_PLAYBACK_FRAMES)
}

fn gif_frame_count(path: &Path) -> windows::core::Result<u32> {
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    let _apartment = Apartment;
    let name: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = factory.CreateDecoderFromFilename(
            PCWSTR(name.as_ptr()),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )?;
        let count = decoder.GetFrameCount()?;
        let metadata = decoder.GetMetadataQueryReader()?;
        let width = gif_value(&metadata, w!("/logscrdesc/Width")).unwrap_or(0);
        let height = gif_value(&metadata, w!("/logscrdesc/Height")).unwrap_or(0);
        Ok(if valid_gif(width, height, count) {
            count
        } else {
            0
        })
    }
}

fn valid_gif(width: u32, height: u32, count: u32) -> bool {
    (1..=4_194_304).contains(&(u64::from(width) * u64::from(height))) && (1..=240).contains(&count)
}

pub fn animation_frames(
    path: &Path,
    crop: Crop,
    quality: ImageQuality,
) -> Result<Vec<GifFrame>, String> {
    if webp::is_webp(path) {
        webp::animation_frames(path, crop, quality)
    } else {
        gif_frames(path, crop, quality).map(|(frames, _)| frames)
    }
}

fn gif_value(reader: &IWICMetadataQueryReader, key: PCWSTR) -> Option<u32> {
    unsafe {
        let mut value = PROPVARIANT::default();
        let result = reader
            .GetMetadataByName(key, &mut value)
            .and_then(|_| PropVariantToUInt32(&value))
            .ok();
        let _ = PropVariantClear(&mut value);
        result
    }
}

/// Compose partial GIF frames on the cropped output canvas before publication.
pub fn gif_frames(
    path: &Path,
    crop: Crop,
    quality: ImageQuality,
) -> Result<(Vec<GifFrame>, bool), String> {
    compose_gif(path, Some(crop), quality, true).map(|(frames, _, _, warning)| (frames, warning))
}

pub fn gif_first_frame(
    path: &Path,
    crop: Crop,
    quality: ImageQuality,
) -> Result<(Box<[u8]>, bool), String> {
    let (mut frames, _, _, warning) = compose_gif(path, Some(crop), quality, false)?;
    Ok((frames.remove(0).0, warning))
}

pub fn resize_gif_frame(source: &[u8], source_size: [u16; 2], size: [u16; 2]) -> Box<[u8]> {
    let [source_width, source_height] = source_size.map(usize::from);
    let [width, height] = size.map(usize::from);
    let mut pixels = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        let row = y * source_height / height * source_width;
        for x in 0..width {
            let index = (row + x * source_width / width) * 4;
            pixels.extend_from_slice(&source[index..index + 4]);
        }
    }
    pixels.into_boxed_slice()
}

fn compose_gif(
    path: &Path,
    crop: Option<Crop>,
    quality: ImageQuality,
    animate: bool,
) -> Result<(Vec<GifFrame>, usize, usize, bool), String> {
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() }.map_err(|e| e.to_string())?;
    let _apartment = Apartment;
    let name: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    (|| -> windows::core::Result<_> {
        unsafe {
            let invalid = || {
                windows::core::Error::new(
                    windows::core::HRESULT(0x80070057u32 as i32),
                    "GIF exceeds the animation limits or is malformed",
                )
            };
            let factory: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let decoder = factory.CreateDecoderFromFilename(
                PCWSTR(name.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )?;
            let meta = decoder.GetMetadataQueryReader()?;
            let width = gif_value(&meta, w!("/logscrdesc/Width")).ok_or_else(invalid)?;
            let height = gif_value(&meta, w!("/logscrdesc/Height")).ok_or_else(invalid)?;
            let count = decoder.GetFrameCount()?;
            if !valid_gif(width, height, count) {
                return Err(invalid());
            }
            let ([x, y, w, h], output_width, output_height) = if let Some(crop) = crop {
                {
                    let [out_width, out_height] = quality.gif_size().map(usize::from);
                    (crop.rectangle(width, height), out_width, out_height)
                }
            } else {
                let largest = width.max(height);
                let scale = largest.min(512);
                (
                    [0, 0, width, height],
                    (width * scale / largest).max(1) as usize,
                    (height * scale / largest).max(1) as usize,
                )
            };
            let xs: Vec<_> = (0..output_width)
                .map(|i| x + i as u32 * w / output_width as u32)
                .collect();
            let ys: Vec<_> = (0..output_height)
                .map(|i| y + i as u32 * h / output_height as u32)
                .collect();
            let mut canvas = [26, 26, 26, 255].repeat(output_width * output_height);
            let mut frames: Vec<GifFrame> = Vec::new();
            let sampled_count = count.min(GIF_PLAYBACK_FRAMES);
            let mut last_sample = None;
            for index in 0..if animate { count } else { 1 } {
                let frame = decoder.GetFrame(index)?;
                let info = frame.GetMetadataQueryReader()?;
                let left = gif_value(&info, w!("/imgdesc/Left")).unwrap_or(0);
                let top = gif_value(&info, w!("/imgdesc/Top")).unwrap_or(0);
                let disposal = gif_value(&info, w!("/grctlext/Disposal")).unwrap_or(0);
                let delay = gif_value(&info, w!("/grctlext/Delay")).unwrap_or(10);
                let (mut fw, mut fh) = (0, 0);
                frame.GetSize(&mut fw, &mut fh)?;
                if fw == 0
                    || fh == 0
                    || left.saturating_add(fw) > width
                    || top.saturating_add(fh) > height
                {
                    return Err(invalid());
                }
                let rgba = factory.CreateFormatConverter()?;
                rgba.Initialize(
                    &frame,
                    &GUID_WICPixelFormat32bppRGBA,
                    WICBitmapDitherTypeNone,
                    None::<&IWICPalette>,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )?;
                let mut source = vec![0; (fw * fh * 4) as usize];
                rgba.CopyPixels(std::ptr::null(), fw * 4, &mut source)?;
                let saved = (disposal == 3).then(|| canvas.clone());
                for (row, &sy) in ys.iter().enumerate() {
                    if !(top..top + fh).contains(&sy) {
                        continue;
                    }
                    for (column, &sx) in xs.iter().enumerate() {
                        if !(left..left + fw).contains(&sx) {
                            continue;
                        }
                        let src = (((sy - top) * fw + sx - left) * 4) as usize;
                        let dst = (row * output_width + column) * 4;
                        if source[src + 3] != 0 {
                            canvas[dst..dst + 4].copy_from_slice(&source[src..src + 4]);
                        }
                    }
                }
                let duration = delay.saturating_mul(10).clamp(40, 60_000);
                let sample = index * sampled_count / count;
                if last_sample != Some(sample) {
                    frames.push((canvas.clone().into_boxed_slice(), duration));
                    last_sample = Some(sample);
                } else if let Some((_, held_duration)) = frames.last_mut() {
                    *held_duration += duration;
                }
                if let Some(saved) = saved {
                    canvas = saved;
                } else if disposal == 2 {
                    for (row, &sy) in ys.iter().enumerate() {
                        if !(top..top + fh).contains(&sy) {
                            continue;
                        }
                        for (column, &sx) in xs.iter().enumerate() {
                            if (left..left + fw).contains(&sx) {
                                let dst = (row * output_width + column) * 4;
                                canvas[dst..dst + 4].copy_from_slice(&[26, 26, 26, 255]);
                            }
                        }
                    }
                }
            }
            Ok((frames, output_width, output_height, width >= height))
        }
    })()
    .map_err(|error| error.to_string())
}
