use std::ffi::c_void;

#[repr(C)]
struct BitmapInfoHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bits: u16,
    compression: u32,
    image_size: u32,
    x_resolution: i32,
    y_resolution: i32,
    colors_used: u32,
    colors_important: u32,
}

#[repr(C)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(dc: usize) -> usize;
    fn DeleteDC(dc: usize) -> i32;
    fn CreateDIBSection(
        dc: usize,
        info: *const BitmapInfoHeader,
        usage: u32,
        bits: *mut *mut c_void,
        section: usize,
        offset: u32,
    ) -> usize;
    fn SelectObject(dc: usize, object: usize) -> usize;
    fn DeleteObject(object: usize) -> i32;
    fn CreateFontW(
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strikeout: u32,
        charset: u32,
        output_precision: u32,
        clip_precision: u32,
        quality: u32,
        family: u32,
        face: *const u16,
    ) -> usize;
    fn SetBkMode(dc: usize, mode: i32) -> i32;
    fn SetTextColor(dc: usize, color: u32) -> u32;
    fn GdiFlush() -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn DrawTextW(dc: usize, text: *const u16, length: i32, rect: *mut Rect, flags: u32) -> i32;
}

/// Renders a single line of text with Windows font fallback and ellipsis.
pub fn mask(text: &str, width: usize, centered: bool) -> Option<Vec<u8>> {
    rasterize(text, width, centered, 24, 28, 400)
}

pub fn mask_sized(text: &str, width: usize, centered: bool, size: usize) -> Option<Vec<u8>> {
    rasterize(text, width, centered, size, size + 16, 400)
}

pub fn mask_sized_bold(text: &str, width: usize, size: usize) -> Option<Vec<u8>> {
    rasterize(text, width, false, size, size + 16, 700)
}

fn rasterize(
    text: &str,
    width: usize,
    centered: bool,
    size: usize,
    height: usize,
    weight: i32,
) -> Option<Vec<u8>> {
    if text.is_empty() || width == 0 || width > 512 {
        return None;
    }
    let info = BitmapInfoHeader {
        size: size_of::<BitmapInfoHeader>() as u32,
        width: width as i32,
        height: -(height as i32),
        planes: 1,
        bits: 32,
        compression: 0,
        image_size: 0,
        x_resolution: 0,
        y_resolution: 0,
        colors_used: 0,
        colors_important: 0,
    };
    let text: Vec<u16> = text.encode_utf16().collect();
    let face: Vec<u16> = "Segoe UI".encode_utf16().chain(Some(0)).collect();
    unsafe {
        let dc = CreateCompatibleDC(0);
        if dc == 0 {
            return None;
        }
        let mut bits = std::ptr::null_mut();
        let dib = CreateDIBSection(dc, &info, 0, &mut bits, 0, 0);
        let font = CreateFontW(
            -(size as i32),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            1,
            0,
            0,
            4,
            0,
            face.as_ptr(),
        );
        let mut result = None;
        if dib != 0 && font != 0 && !bits.is_null() {
            let old_dib = SelectObject(dc, dib);
            let old_font = SelectObject(dc, font);
            if old_dib != 0 && old_font != 0 && old_dib != usize::MAX && old_font != usize::MAX {
                std::ptr::write_bytes(bits.cast::<u8>(), 0, width * height * 4);
                SetBkMode(dc, 1);
                SetTextColor(dc, 0x00ff_ffff);
                let mut rect = Rect {
                    left: 0,
                    top: 0,
                    right: width as i32,
                    bottom: height as i32,
                };
                let drawn = DrawTextW(
                    dc,
                    text.as_ptr(),
                    text.len() as i32,
                    &mut rect,
                    u32::from(centered) | 0x0004 | 0x0020 | 0x0800 | 0x8000,
                ); // alignment, middle, single line, no prefix, ellipsis
                GdiFlush();
                if drawn > 0 {
                    result = Some(
                        std::slice::from_raw_parts(bits.cast::<u8>(), width * height * 4)
                            .chunks_exact(4)
                            .map(|pixel| pixel[0])
                            .collect(),
                    );
                }
            }
            if old_font != 0 && old_font != usize::MAX {
                SelectObject(dc, old_font);
            }
            if old_dib != 0 && old_dib != usize::MAX {
                SelectObject(dc, old_dib);
            }
        }
        DeleteDC(dc);
        if font != 0 {
            DeleteObject(font);
        }
        if dib != 0 {
            DeleteObject(dib);
        }
        result
    }
}
