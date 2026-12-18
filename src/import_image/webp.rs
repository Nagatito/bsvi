use super::{Crop, GIF_PLAYBACK_FRAMES, GifFrame, Image};
use crate::wallpaper::ImageQuality;
use image_webp::WebPDecoder;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek};
use std::path::Path;

pub(super) fn is_webp(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("webp"))
}

pub fn is_webp_bytes(bytes: &[u8]) -> bool {
    bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")
}

pub(super) fn frame_count(path: &Path) -> u32 {
    open(path).map_or(0, |decoder| decoder.num_frames())
}

fn open(path: &Path) -> Result<WebPDecoder<BufReader<File>>, String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let mut decoder = WebPDecoder::new(BufReader::new(file)).map_err(|error| error.to_string())?;
    let (width, height) = decoder.dimensions();
    let pixels = u64::from(width) * u64::from(height);
    if decoder.is_animated() {
        if !(1..=240).contains(&decoder.num_frames()) || !(1..=4_194_304).contains(&pixels) {
            return Err("WebP exceeds the animation limits.".into());
        }
    } else if !(1..=40_000_000).contains(&pixels) {
        return Err("Image exceeds 40 megapixels.".into());
    }
    decoder.set_memory_limit(64 * 1024 * 1024);
    Ok(decoder)
}

fn buffer<R: BufRead + Seek>(decoder: &WebPDecoder<R>) -> Result<Vec<u8>, String> {
    decoder
        .output_buffer_size()
        .map(|size| vec![0; size])
        .ok_or_else(|| "WebP frame is too large.".into())
}

pub fn validate_webp(path: &Path) -> Result<(), String> {
    let mut decoder = open(path)?;
    let mut source = buffer(&decoder)?;
    if decoder.is_animated() {
        for _ in 0..decoder.num_frames() {
            decoder
                .read_frame(&mut source)
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    } else {
        decoder
            .read_image(&mut source)
            .map_err(|error| error.to_string())
    }
}

pub(super) fn first_frame(
    path: &Path,
    crop: Option<(Crop, [u16; 2])>,
) -> Result<(Image, bool), String> {
    let mut decoder = open(path)?;
    let (width, height) = decoder.dimensions();
    let mut source = buffer(&decoder)?;
    decoder
        .read_image(&mut source)
        .map_err(|error| error.to_string())?;
    let (rect, [out_width, out_height]) = if let Some((crop, size)) = crop {
        (crop.rectangle(width, height), size.map(u32::from))
    } else {
        let largest = width.max(height);
        let scale = largest.min(512);
        (
            [0, 0, width, height],
            [
                (width * scale / largest).max(1),
                (height * scale / largest).max(1),
            ],
        )
    };
    Ok((
        Image {
            pixels: sample(
                &source,
                width,
                decoder.has_alpha(),
                rect,
                [out_width, out_height],
            ),
            width: out_width,
            height: out_height,
        },
        width >= height,
    ))
}

pub(super) fn animation_frames(
    path: &Path,
    crop: Crop,
    quality: ImageQuality,
) -> Result<Vec<GifFrame>, String> {
    let mut decoder = open(path)?;
    if !decoder.is_animated() {
        return Ok(Vec::new());
    }
    let mut source = buffer(&decoder)?;
    let (width, height) = decoder.dimensions();
    let rect = crop.rectangle(width, height);
    let size = quality.gif_size().map(u32::from);
    let count = decoder.num_frames();
    let sampled_count = count.min(GIF_PLAYBACK_FRAMES);
    let mut frames = Vec::with_capacity(sampled_count as usize);
    for index in 0..count {
        let delay = decoder
            .read_frame(&mut source)
            .map_err(|error| error.to_string())?
            .clamp(40, 60_000);
        let group = (index * sampled_count / count) as usize;
        if group == frames.len() {
            frames.push((
                sample(&source, width, decoder.has_alpha(), rect, size),
                delay,
            ));
        } else {
            frames[group].1 += delay;
        }
    }
    Ok(frames)
}

fn sample(
    source: &[u8],
    width: u32,
    has_alpha: bool,
    [x, y, w, h]: [u32; 4],
    [out_width, out_height]: [u32; 2],
) -> Box<[u8]> {
    let channels = if has_alpha { 4 } else { 3 };
    let mut pixels = Vec::with_capacity((out_width * out_height * 4) as usize);
    for row in 0..out_height {
        let start = (y + row * h / out_height) * width + x;
        for column in 0..out_width {
            let offset = (start + column * w / out_width) as usize * channels;
            let alpha = if has_alpha {
                u16::from(source[offset + 3])
            } else {
                255
            };
            for &channel in &source[offset..offset + 3] {
                pixels.push(((u16::from(channel) * alpha + 26 * (255 - alpha)) / 255) as u8);
            }
            pixels.push(255);
        }
    }
    pixels.into_boxed_slice()
}
