//! Image viewer core: decoders for `.tga` and `.png`, the pure image transforms of the viewer (greyscale, flip,
//! rotate by 90 degrees) and the zoom/pan arithmetic. `.TgPcDx` and `.dds` come from [`crate::textures`].
//!
//! * `.tga`: own decoder for the types 1/2/3 (colour-mapped, true colour, grey) and their RLE forms 9/10/11, depth 8,
//!   15/16 (5-5-5), 24 and 32 bit. The image is returned top row first whatever the origin flag says.
//! * `.png`: the `png` crate (already part of the dependency tree through the UI toolkit), everything expanded to RGBA8.
//! * All transforms work on RGBA8 and return a new [`Image`].
use std::fs;
use std::io;
use std::path::Path;

use crate::error::{Error, Result};

/// RGBA8 image, row by row, top row first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

fn bad(msg: &str) -> Error {
    Error::Io(io::Error::other(msg.to_string()))
}

/// Largest image the viewer decodes (pixels), so a damaged header cannot ask for gigabytes.
const MAX_PIXELS: usize = 1 << 27;

impl Image {
    pub fn new(w: usize, h: usize, rgba: Vec<u8>) -> Result<Image> {
        if w == 0 || h == 0 || w.checked_mul(h).is_none_or(|n| n > MAX_PIXELS) || rgba.len() != w * h * 4 {
            return Err(bad("ungueltige Bildgroesse"));
        }
        Ok(Image { w, h, rgba })
    }

    /// Luma (Rec. 601) in all three colour channels, alpha kept.
    pub fn greyscale(&self) -> Image {
        let mut rgba = self.rgba.clone();
        for p in rgba.chunks_exact_mut(4) {
            let y = ((299 * p[0] as u32 + 587 * p[1] as u32 + 114 * p[2] as u32 + 500) / 1000) as u8;
            p[0] = y;
            p[1] = y;
            p[2] = y;
        }
        Image { w: self.w, h: self.h, rgba }
    }

    /// Mirror left to right.
    pub fn flip_h(&self) -> Image {
        let mut rgba = Vec::with_capacity(self.rgba.len());
        for row in self.rgba.chunks_exact(self.w * 4) {
            for px in row.chunks_exact(4).rev() {
                rgba.extend_from_slice(px);
            }
        }
        Image { w: self.w, h: self.h, rgba }
    }

    /// Mirror top to bottom.
    pub fn flip_v(&self) -> Image {
        let mut rgba = Vec::with_capacity(self.rgba.len());
        for row in self.rgba.chunks_exact(self.w * 4).rev() {
            rgba.extend_from_slice(row);
        }
        Image { w: self.w, h: self.h, rgba }
    }

    /// Rotate by 90 degrees clockwise (width and height swap).
    pub fn rotate_cw(&self) -> Image {
        let (w, h) = (self.w, self.h);
        let mut rgba = vec![0u8; self.rgba.len()];
        for y in 0..h {
            for x in 0..w {
                // source (x, y) lands at (h - 1 - y, x) of the new h-wide, w-high image
                let d = (x * h + (h - 1 - y)) * 4;
                let s = (y * w + x) * 4;
                rgba[d..d + 4].copy_from_slice(&self.rgba[s..s + 4]);
            }
        }
        Image { w: h, h: w, rgba }
    }
}

/// What the viewer controls ask for. Applied in a fixed order: flips (in the image's own orientation), rotation, greyscale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Transform {
    pub grey: bool,
    pub flip_h: bool,
    pub flip_v: bool,
    /// Clockwise quarter turns, 0..=3.
    pub turns: u8,
}

impl Transform {
    /// One more clockwise quarter turn.
    pub fn rotate(&mut self) {
        self.turns = (self.turns + 1) % 4;
    }

    pub fn is_identity(&self) -> bool {
        *self == Transform::default()
    }

    pub fn apply(&self, src: &Image) -> Image {
        let mut img = src.clone();
        if self.flip_h {
            img = img.flip_h();
        }
        if self.flip_v {
            img = img.flip_v();
        }
        for _ in 0..self.turns % 4 {
            img = img.rotate_cw();
        }
        if self.grey {
            img = img.greyscale();
        }
        img
    }
}

// ---------------------------------------------------------------- TGA

/// Reads a little-endian u16 at `at`.
fn le16(b: &[u8], at: usize) -> usize {
    b[at] as usize | (b[at + 1] as usize) << 8
}

/// Converts one stored pixel (`bpp` bytes) to RGBA; `map` is the colour map (RGBA entries) for indexed images.
fn tga_pixel(px: &[u8], bpp: usize, map: Option<&[[u8; 4]]>, grey: bool, opaque: bool) -> [u8; 4] {
    if let Some(m) = map {
        let i = if bpp == 2 { le16(px, 0) } else { px[0] as usize };
        return m.get(i).copied().unwrap_or([0, 0, 0, 255]);
    }
    match bpp {
        1 => [px[0], px[0], px[0], 255],
        2 if grey => [px[0], px[0], px[0], px[1]],
        2 => {
            let v = le16(px, 0);
            let c = |s: usize| {
                let f = ((v >> s) & 31) as u8;
                (f << 3) | (f >> 2)
            };
            [c(10), c(5), c(0), if opaque || v & 0x8000 != 0 { 255 } else { 0 }]
        }
        3 => [px[2], px[1], px[0], 255],
        _ => [px[2], px[1], px[0], if opaque { 255 } else { px[3] }],
    }
}

/// Decodes a `.tga` file (see the module docs for the supported types).
pub fn decode_tga(b: &[u8]) -> Result<Image> {
    if b.len() < 18 {
        return Err(bad("TGA: Datei zu kurz"));
    }
    let (id_len, cmap_type, kind) = (b[0] as usize, b[1], b[2]);
    let (cmap_first, cmap_len, cmap_depth) = (le16(b, 3), le16(b, 5), b[7] as usize);
    let (w, h, depth, desc) = (le16(b, 12), le16(b, 14), b[16] as usize, b[17]);
    if !matches!(kind, 1 | 2 | 3 | 9 | 10 | 11) {
        return Err(bad("TGA: Typ nicht unterstuetzt"));
    }
    if w == 0 || h == 0 || w * h > MAX_PIXELS {
        return Err(bad("TGA: ungueltige Bildgroesse"));
    }
    let indexed = matches!(kind, 1 | 9);
    let grey = matches!(kind, 3 | 11);
    let rle = kind >= 9;
    let ok_depth = if indexed { matches!(depth, 8 | 16) } else if grey { matches!(depth, 8 | 16) } else { matches!(depth, 15 | 16 | 24 | 32) };
    if !ok_depth {
        return Err(bad("TGA: Farbtiefe nicht unterstuetzt"));
    }
    let bpp = depth.div_ceil(8);
    let mut at = 18 + id_len;
    let mut map: Option<Vec<[u8; 4]>> = None;
    if cmap_type == 1 {
        let ebytes = cmap_depth.div_ceil(8);
        if !matches!(cmap_depth, 15 | 16 | 24 | 32) {
            return Err(bad("TGA: Farbtabelle nicht unterstuetzt"));
        }
        let end = at + cmap_len * ebytes;
        if b.len() < end {
            return Err(bad("TGA: Farbtabelle abgeschnitten"));
        }
        let mut m = vec![[0, 0, 0, 255]; cmap_first + cmap_len];
        for i in 0..cmap_len {
            m[cmap_first + i] = tga_pixel(&b[at + i * ebytes..at + (i + 1) * ebytes], ebytes, None, false, true);
        }
        map = Some(m);
        at = end;
    } else if indexed {
        return Err(bad("TGA: Farbtabelle fehlt"));
    }
    let opaque = desc & 0x0f == 0;
    let total = w * h;
    let mut pixels: Vec<[u8; 4]> = Vec::with_capacity(total);
    let data = &b[at.min(b.len())..];
    let mut p = 0;
    if rle {
        while pixels.len() < total {
            let head = *data.get(p).ok_or_else(|| bad("TGA: Daten abgeschnitten"))?;
            p += 1;
            let n = (head & 0x7f) as usize + 1;
            if head & 0x80 != 0 {
                let px = data.get(p..p + bpp).ok_or_else(|| bad("TGA: Daten abgeschnitten"))?;
                p += bpp;
                let c = tga_pixel(px, bpp, map.as_deref(), grey, opaque);
                pixels.extend(std::iter::repeat_n(c, n.min(total - pixels.len())));
            } else {
                for _ in 0..n.min(total - pixels.len()) {
                    let px = data.get(p..p + bpp).ok_or_else(|| bad("TGA: Daten abgeschnitten"))?;
                    p += bpp;
                    pixels.push(tga_pixel(px, bpp, map.as_deref(), grey, opaque));
                }
            }
        }
    } else {
        if data.len() < total * bpp {
            return Err(bad("TGA: Daten abgeschnitten"));
        }
        pixels.extend(data.chunks_exact(bpp).take(total).map(|px| tga_pixel(px, bpp, map.as_deref(), grey, opaque)));
    }
    let (top_first, right_first) = (desc & 0x20 != 0, desc & 0x10 != 0);
    let mut rgba = vec![0u8; total * 4];
    for y in 0..h {
        let sy = if top_first { y } else { h - 1 - y };
        for x in 0..w {
            let sx = if right_first { w - 1 - x } else { x };
            rgba[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&pixels[sy * w + sx]);
        }
    }
    Image::new(w, h, rgba)
}

// ---------------------------------------------------------------- PNG

/// Decodes a `.png` file to RGBA8 (palettes, grey, 16 bit and interlacing handled by the `png` crate).
pub fn decode_png(b: &[u8]) -> Result<Image> {
    let mut dec = png::Decoder::new(io::Cursor::new(b));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().map_err(|e| bad(&format!("PNG: {e}")))?;
    let size = reader.output_buffer_size().ok_or_else(|| bad("PNG: Bild zu gross"))?;
    let mut buf = vec![0u8; size];
    let info = reader.next_frame(&mut buf).map_err(|e| bad(&format!("PNG: {e}")))?;
    let (w, h) = (info.width as usize, info.height as usize);
    let src = &buf[..info.buffer_size()];
    let mut rgba = Vec::with_capacity(w.saturating_mul(h).saturating_mul(4));
    match info.color_type {
        png::ColorType::Rgba => rgba.extend_from_slice(src),
        png::ColorType::Rgb => src.chunks_exact(3).for_each(|p| rgba.extend_from_slice(&[p[0], p[1], p[2], 255])),
        png::ColorType::GrayscaleAlpha => src.chunks_exact(2).for_each(|p| rgba.extend_from_slice(&[p[0], p[0], p[0], p[1]])),
        png::ColorType::Grayscale => src.iter().for_each(|&g| rgba.extend_from_slice(&[g, g, g, 255])),
        png::ColorType::Indexed => return Err(bad("PNG: Palette nicht aufgeloest")),
    }
    Image::new(w, h, rgba)
}

/// Loads any viewer format: `.tga` and `.png` here, `.TgPcDx` (through `serz`) and `.dds` via [`crate::textures::load_preview`].
pub fn load_image(path: &Path, serz: &Path, work: &Path) -> Result<Image> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "tga" => decode_tga(&fs::read(path)?),
        "png" => decode_png(&fs::read(path)?),
        _ => {
            let (w, h, rgba) = crate::textures::load_preview(path, serz, work)?;
            Image::new(w, h, rgba)
        }
    }
}

// ---------------------------------------------------------------- zoom / pan

pub const ZOOM_MIN: f32 = 0.02;
pub const ZOOM_MAX: f32 = 32.0;

/// Zoom that shows the whole image inside the view, never above 100 %.
pub fn fit_zoom(img: (f32, f32), view: (f32, f32)) -> f32 {
    if img.0 <= 0.0 || img.1 <= 0.0 {
        return 1.0;
    }
    (view.0 / img.0).min(view.1 / img.1).clamp(ZOOM_MIN, 1.0)
}

/// Keeps the image from being dragged out of the view: at least 24 px of it stay visible.
/// `pan` is the offset of the image centre from the view centre.
pub fn clamp_pan(pan: (f32, f32), img: (f32, f32), zoom: f32, view: (f32, f32)) -> (f32, f32) {
    let lim = |i: f32, v: f32| ((i * zoom + v) / 2.0 - 24.0).max(0.0);
    let (lx, ly) = (lim(img.0, view.0), lim(img.1, view.1));
    (pan.0.clamp(-lx, lx), pan.1.clamp(-ly, ly))
}

/// New `(zoom, pan)` after zooming by `factor` so that the image point under the cursor stays under it.
/// `cursor` is relative to the view centre.
pub fn zoom_at(zoom: f32, pan: (f32, f32), cursor: (f32, f32), factor: f32) -> (f32, (f32, f32)) {
    let nz = (zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
    let k = nz / zoom;
    (nz, (cursor.0 - (cursor.0 - pan.0) * k, cursor.1 - (cursor.1 - pan.1) * k))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2 x 1 image: red, blue.
    fn rb() -> Image {
        Image::new(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255]).unwrap()
    }

    /// 2 x 2: 1 2 / 3 4 (value in the red channel).
    fn grid() -> Image {
        let mut v = Vec::new();
        for r in [1u8, 2, 3, 4] {
            v.extend_from_slice(&[r, 0, 0, 255]);
        }
        Image::new(2, 2, v).unwrap()
    }

    fn reds(i: &Image) -> Vec<u8> {
        i.rgba.chunks(4).map(|p| p[0]).collect()
    }

    #[test]
    fn flips() {
        assert_eq!(reds(&grid().flip_h()), vec![2, 1, 4, 3]);
        assert_eq!(reds(&grid().flip_v()), vec![3, 4, 1, 2]);
        assert_eq!(rb().flip_h().rgba, vec![0, 0, 255, 255, 255, 0, 0, 255]);
    }

    #[test]
    fn rotation_clockwise_swaps_size() {
        // 1 2 / 3 4 turned clockwise is 3 1 / 4 2
        assert_eq!(reds(&grid().rotate_cw()), vec![3, 1, 4, 2]);
        let r = rb().rotate_cw();
        assert_eq!((r.w, r.h), (1, 2));
        assert_eq!(&r.rgba[..4], &[255, 0, 0, 255]); // red is now on top
        let mut t = grid();
        for _ in 0..4 {
            t = t.rotate_cw();
        }
        assert_eq!(t, grid());
    }

    #[test]
    fn greyscale_keeps_alpha_and_white() {
        let i = Image::new(2, 1, vec![255, 255, 255, 7, 255, 0, 0, 255]).unwrap();
        let g = i.greyscale();
        assert_eq!(&g.rgba[..4], &[255, 255, 255, 7]);
        assert_eq!(&g.rgba[4..], &[76, 76, 76, 255]);
    }

    #[test]
    fn transform_order_and_identity() {
        let mut t = Transform::default();
        assert!(t.is_identity());
        assert_eq!(t.apply(&grid()), grid());
        t.flip_h = true;
        t.rotate();
        // flip_h: 2 1 / 4 3, then clockwise: 4 2 / 3 1
        assert_eq!(reds(&t.apply(&grid())), vec![4, 2, 3, 1]);
        t.turns = 3;
        t.rotate();
        assert_eq!(t.turns, 0);
    }

    #[test]
    fn tga_uncompressed_bgr_bottom_up() {
        // 2 x 1, 24 bit, bottom-left origin: blue-green-red order
        let mut f = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 1, 0, 24, 0];
        f.extend_from_slice(&[0, 0, 255, 0, 255, 0]); // red, green
        let i = decode_tga(&f).unwrap();
        assert_eq!((i.w, i.h), (2, 1));
        assert_eq!(i.rgba, vec![255, 0, 0, 255, 0, 255, 0, 255]);
    }

    #[test]
    fn tga_origin_flag_decides_row_order() {
        let mut f = vec![0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 2, 0, 8, 0x00];
        f.extend_from_slice(&[10, 20]); // bottom row first
        assert_eq!(reds(&decode_tga(&f).unwrap()), vec![20, 10]);
        f[17] = 0x20; // top-left origin
        assert_eq!(reds(&decode_tga(&f).unwrap()), vec![10, 20]);
    }

    #[test]
    fn tga_rle_runs_and_raw_packets() {
        // 4 x 1, 8 bit grey, top-left: run of 3 x 9, then raw packet of 1 pixel (200)
        let mut f = vec![0, 0, 11, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 0, 1, 0, 8, 0x20];
        f.extend_from_slice(&[0x82, 9, 0x00, 200]);
        assert_eq!(reds(&decode_tga(&f).unwrap()), vec![9, 9, 9, 200]);
    }

    #[test]
    fn tga_32_bit_without_alpha_bits_is_opaque() {
        let mut f = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 32, 0x20];
        f.extend_from_slice(&[1, 2, 3, 0]);
        assert_eq!(decode_tga(&f).unwrap().rgba, vec![3, 2, 1, 255]);
        f[17] = 0x28; // 8 alpha bits
        assert_eq!(decode_tga(&f).unwrap().rgba, vec![3, 2, 1, 0]);
    }

    #[test]
    fn tga_colour_mapped() {
        // 2 x 1, indexed, 2 entries of 24 bit
        let mut f = vec![0, 1, 1, 0, 0, 2, 0, 24, 0, 0, 0, 0, 2, 0, 1, 0, 8, 0x20];
        f.extend_from_slice(&[0, 0, 255, 255, 0, 0]); // entry 0 red, entry 1 blue (BGR)
        f.extend_from_slice(&[1, 0]);
        assert_eq!(decode_tga(&f).unwrap().rgba, vec![0, 0, 255, 255, 255, 0, 0, 255]);
    }

    #[test]
    fn tga_errors() {
        assert!(decode_tga(&[0; 5]).is_err());
        let f = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 2, 0, 24, 0];
        assert!(decode_tga(&f).is_err(), "pixel data missing");
        let mut g = f.clone();
        g[2] = 0;
        assert!(decode_tga(&g).is_err(), "no image");
    }

    fn png_bytes(color: png::ColorType, w: u32, h: u32, data: &[u8], palette: Option<&[u8]>) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(color);
        enc.set_depth(png::BitDepth::Eight);
        if let Some(p) = palette {
            enc.set_palette(p.to_vec());
        }
        let mut wr = enc.write_header().unwrap();
        wr.write_image_data(data).unwrap();
        wr.finish().unwrap();
        out
    }

    #[test]
    fn png_rgb_rgba_grey_and_palette() {
        let rgb = png_bytes(png::ColorType::Rgb, 2, 1, &[1, 2, 3, 4, 5, 6], None);
        assert_eq!(decode_png(&rgb).unwrap().rgba, vec![1, 2, 3, 255, 4, 5, 6, 255]);
        let rgba = png_bytes(png::ColorType::Rgba, 1, 1, &[1, 2, 3, 4], None);
        assert_eq!(decode_png(&rgba).unwrap().rgba, vec![1, 2, 3, 4]);
        let g = png_bytes(png::ColorType::Grayscale, 2, 1, &[7, 8], None);
        assert_eq!(decode_png(&g).unwrap().rgba, vec![7, 7, 7, 255, 8, 8, 8, 255]);
        let ga = png_bytes(png::ColorType::GrayscaleAlpha, 1, 1, &[7, 9], None);
        assert_eq!(decode_png(&ga).unwrap().rgba, vec![7, 7, 7, 9]);
        let pal = png_bytes(png::ColorType::Indexed, 2, 1, &[1, 0], Some(&[10, 20, 30, 40, 50, 60]));
        assert_eq!(decode_png(&pal).unwrap().rgba, vec![40, 50, 60, 255, 10, 20, 30, 255]);
        assert!(decode_png(b"not a png").is_err());
    }

    #[test]
    fn load_image_dispatches_on_extension() {
        let dir = std::env::temp_dir().join(format!("ts_imgview_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.PNG");
        std::fs::write(&p, png_bytes(png::ColorType::Rgb, 1, 1, &[9, 8, 7], None)).unwrap();
        let none = Path::new("none.exe");
        assert_eq!(load_image(&p, none, &dir).unwrap().rgba, vec![9, 8, 7, 255]);
        let t = dir.join("b.tga");
        std::fs::write(&t, [0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 8, 0x20, 5]).unwrap();
        assert_eq!(load_image(&t, none, &dir).unwrap().rgba, vec![5, 5, 5, 255]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn zoom_arithmetic() {
        assert_eq!(fit_zoom((1000.0, 500.0), (500.0, 500.0)), 0.5);
        assert_eq!(fit_zoom((100.0, 100.0), (500.0, 500.0)), 1.0, "no upscaling");
        // zooming at the view centre leaves the pan alone, at a cursor the point under it stays put
        let (z, p) = zoom_at(1.0, (0.0, 0.0), (0.0, 0.0), 2.0);
        assert_eq!((z, p), (2.0, (0.0, 0.0)));
        let (z2, p2) = zoom_at(1.0, (10.0, 0.0), (50.0, 0.0), 2.0);
        // image point under the cursor before: (50 - 10) / 1 = 40; after: (50 - p2.0) / z2
        assert_eq!(z2, 2.0);
        assert!(((50.0 - p2.0) / z2 - 40.0).abs() < 1e-4);
        assert_eq!(zoom_at(ZOOM_MAX, (0.0, 0.0), (3.0, 3.0), 2.0).0, ZOOM_MAX);
        assert_eq!(zoom_at(ZOOM_MIN, (0.0, 0.0), (3.0, 3.0), 0.5).0, ZOOM_MIN);
    }

    #[test]
    fn pan_cannot_leave_the_view() {
        let p = clamp_pan((10_000.0, -10_000.0), (100.0, 100.0), 1.0, (200.0, 200.0));
        assert_eq!(p, (126.0, -126.0));
        assert_eq!(clamp_pan((5.0, 5.0), (100.0, 100.0), 1.0, (200.0, 200.0)), (5.0, 5.0));
    }
}
