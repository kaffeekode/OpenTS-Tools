//! `.TgPcDx` <-> `.dds`.
//!
//! A `.TgPcDx` is a SERZ file (like a `.bin`). `serz64` turns it into XML with a
//! `cHcTexture`: width, height and a list of `cHcImageDx` mips, each with its pixel
//! data as a hex blob. The pixel data are plain DXT blocks, so a DDS is those
//! blocks behind a DDS header.
//!
//! The XML does not say DXT3 or DXT5, only `HC_IMAGE_FORMAT_COMPRESSED`. The block size
//! tells DXT1 (8 bytes per 4x4 block) from the 16-byte formats; those are written as DXT5.

use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;

use crate::error::{Error, Result};

/// One mip level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mip {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// How the pixels are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    Dxt1,
    /// 16-byte blocks, written as DXT5.
    Dxt5,
    /// 32 bit BGRA.
    Argb8,
}

fn xml_error(msg: &str) -> Error {
    Error::Io(io::Error::other(msg.to_string()))
}

/// The text between `<tag ...>` and `</tag>` starting at `from`, plus the end position.
fn element<'a>(xml: &'a str, tag: &str, from: usize) -> Option<(&'a str, usize)> {
    let open = xml[from..].find(&format!("<{tag}"))? + from;
    let start = xml[open..].find('>')? + open + 1;
    let end = xml[start..].find(&format!("</{tag}>"))? + start;
    Some((&xml[start..end], end + tag.len() + 3))
}

fn number(xml: &str, tag: &str) -> Option<u32> {
    element(xml, tag, 0)?.0.trim().parse().ok()
}

/// Reads the mips out of the converted XML of a `.TgPcDx`.
pub fn mips_from_xml(xml: &str) -> Result<Vec<Mip>> {
    let mut mips = Vec::new();
    let mut pos = 0;
    while let Some((body, next)) = element(xml, "cHcImageDx", pos) {
        pos = next;
        let width = number(body, "Width").ok_or_else(|| xml_error("Mip ohne Width"))?;
        let height = number(body, "Height").ok_or_else(|| xml_error("Mip ohne Height"))?;
        let (blob, _) = element(body, "d:blob", 0).ok_or_else(|| xml_error("Mip ohne Pixeldaten"))?;
        let hex: Vec<u8> = blob.bytes().filter(|b| b.is_ascii_hexdigit()).collect();
        if hex.len() % 2 != 0 {
            return Err(xml_error("ungerade Hexlänge"));
        }
        let data = hex
            .chunks(2)
            .map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap_or("0"), 16).unwrap_or(0))
            .collect();
        mips.push(Mip { width, height, data });
    }
    if mips.is_empty() {
        return Err(xml_error("keine Mips gefunden (keine .TgPcDx-Textur?)"));
    }
    Ok(mips)
}

fn block_bytes(w: u32, h: u32, per_block: usize) -> usize {
    (w.div_ceil(4).max(1) as usize) * (h.div_ceil(4).max(1) as usize) * per_block
}

/// Works out the pixel format from the size of the largest mip.
pub fn detect_format(top: &Mip) -> Result<PixelFormat> {
    let n = top.data.len();
    if n == block_bytes(top.width, top.height, 8) {
        Ok(PixelFormat::Dxt1)
    } else if n == block_bytes(top.width, top.height, 16) {
        Ok(PixelFormat::Dxt5)
    } else if n == (top.width * top.height * 4) as usize {
        Ok(PixelFormat::Argb8)
    } else {
        Err(xml_error("unbekanntes Pixelformat"))
    }
}

/// Builds a DDS file from mips (largest first).
pub fn mips_to_dds(mips: &[Mip]) -> Result<Vec<u8>> {
    let top = mips.first().ok_or_else(|| xml_error("keine Mips"))?;
    let format = detect_format(top)?;
    let mut out = Vec::new();
    let push = |out: &mut Vec<u8>, v: u32| out.extend_from_slice(&v.to_le_bytes());
    out.extend_from_slice(b"DDS ");
    push(&mut out, 124);
    // CAPS | HEIGHT | WIDTH | PIXELFORMAT | MIPMAPCOUNT | LINEARSIZE (or PITCH)
    let flags: u32 = 0x1 | 0x2 | 0x4 | 0x1000 | 0x20000 | if format == PixelFormat::Argb8 { 0x8 } else { 0x80000 };
    push(&mut out, flags);
    push(&mut out, top.height);
    push(&mut out, top.width);
    push(&mut out, if format == PixelFormat::Argb8 { top.width * 4 } else { top.data.len() as u32 });
    push(&mut out, 0); // depth
    push(&mut out, mips.len() as u32);
    for _ in 0..11 {
        push(&mut out, 0);
    }
    // DDS_PIXELFORMAT
    push(&mut out, 32);
    match format {
        PixelFormat::Dxt1 | PixelFormat::Dxt5 => {
            push(&mut out, 0x4); // FOURCC
            out.extend_from_slice(if format == PixelFormat::Dxt1 { b"DXT1" } else { b"DXT5" });
            for _ in 0..5 {
                push(&mut out, 0);
            }
        }
        PixelFormat::Argb8 => {
            push(&mut out, 0x1 | 0x40); // ALPHAPIXELS | RGB
            push(&mut out, 0);
            push(&mut out, 32);
            push(&mut out, 0x00ff_0000);
            push(&mut out, 0x0000_ff00);
            push(&mut out, 0x0000_00ff);
            push(&mut out, 0xff00_0000);
        }
    }
    push(&mut out, 0x1000 | 0x8 | 0x400000); // TEXTURE | COMPLEX | MIPMAP
    for _ in 0..4 {
        push(&mut out, 0);
    }
    for m in mips {
        out.extend_from_slice(&m.data);
    }
    Ok(out)
}

/// Reads the mips of a DDS file (DXT1, DXT3/5 and 32 bit ARGB). Width, height and mip count
/// come from the header; a missing mip chain counts as one level.
pub fn dds_to_mips(dds: &[u8]) -> Result<Vec<Mip>> {
    if dds.len() < 128 || &dds[0..4] != b"DDS " {
        return Err(xml_error("keine DDS-Datei"));
    }
    let rd = |o: usize| u32::from_le_bytes([dds[o], dds[o + 1], dds[o + 2], dds[o + 3]]);
    let (height, width, count) = (rd(12), rd(16), rd(28).max(1));
    let pf_flags = rd(80);
    let per_block = if pf_flags & 0x4 != 0 {
        match &dds[84..88] {
            b"DXT1" => 8,
            b"DXT3" | b"DXT5" => 16,
            _ => return Err(xml_error("DDS-Format nicht unterstützt (nur DXT1, DXT3, DXT5, ARGB)")),
        }
    } else if pf_flags & 0x40 != 0 && rd(88) == 32 {
        0
    } else {
        return Err(xml_error("DDS-Format nicht unterstützt (nur DXT1, DXT3, DXT5, ARGB)"));
    };
    let mut mips = Vec::new();
    let (mut w, mut h, mut at) = (width, height, 128usize);
    for _ in 0..count {
        let size = if per_block == 0 { (w * h * 4) as usize } else { block_bytes(w, h, per_block) };
        if at + size > dds.len() {
            return Err(xml_error("DDS-Datei ist zu kurz"));
        }
        mips.push(Mip { width: w, height: h, data: dds[at..at + size].to_vec() });
        at += size;
        w = (w / 2).max(1);
        h = (h / 2).max(1);
    }
    Ok(mips)
}

fn hex_blob(data: &[u8]) -> String {
    let mut s = String::new();
    for (i, chunk) in data.chunks(8).enumerate() {
        if i > 0 {
            s.push(if i % 4 == 0 { '\n' } else { ' ' });
        }
        for b in chunk {
            s.push_str(&format!("{b:02X}"));
        }
    }
    s
}

/// Replaces the pixel data of a texture XML (taken from an existing `.TgPcDx`) with `mips`.
/// Name, format string and everything else of the template stay as they are.
pub fn xml_with_mips(template: &str, mips: &[Mip]) -> Result<String> {
    let top = mips.first().ok_or_else(|| xml_error("keine Mips"))?;
    let mip_open = template.find("<Mip>").ok_or_else(|| xml_error("Vorlage ohne <Mip>"))?;
    let mip_close = template.rfind("</Mip>").ok_or_else(|| xml_error("Vorlage ohne </Mip>"))?;
    // The first mip of the template is the pattern for every new one.
    let (first, _) = element(template, "cHcImageDx", mip_open).ok_or_else(|| xml_error("Vorlage ohne Mip"))?;
    let format_name = element(first, "Format", 0).map(|(f, _)| f.trim().to_string()).unwrap_or_else(|| "HC_IMAGE_FORMAT_COMPRESSED".into());
    let swizzled = element(first, "IsSwizzled", 0).map(|(f, _)| f.trim().to_string()).unwrap_or_else(|| "0".into());
    let mut body = String::from("<Mip>");
    for (i, m) in mips.iter().enumerate() {
        body.push_str(&format!(
            "\n\t\t\t\t\t\t<cHcImageDx d:id=\"{}\">\n\t\t\t\t\t\t\t<Format d:type=\"cDeltaString\">{format_name}</Format>\n\t\t\t\t\t\t\t<IsSwizzled d:type=\"bool\">{swizzled}</IsSwizzled>\n\t\t\t\t\t\t\t<Width d:type=\"sUInt16\">{}</Width>\n\t\t\t\t\t\t\t<Height d:type=\"sUInt16\">{}</Height>\n\t\t\t\t\t\t\t<d:blob d:size=\"{}\">{}</d:blob>\n\t\t\t\t\t\t</cHcImageDx>",
            90_000_000 + i * 64,
            m.width,
            m.height,
            m.data.len(),
            hex_blob(&m.data)
        ));
    }
    body.push_str("\n\t\t\t\t\t");
    let mut xml = format!("{}{}{}", &template[..mip_open], body, &template[mip_close..]);
    // Texture size: the first `Width`/`Height` with type sUInt32.
    for (tag, value) in [("Width", top.width), ("Height", top.height)] {
        let marker = format!("<{tag} d:type=\"sUInt32\">");
        if let Some(at) = xml.find(&marker) {
            let from = at + marker.len();
            if let Some(len) = xml[from..].find('<') {
                xml.replace_range(from..from + len, &value.to_string());
            }
        }
    }
    Ok(xml)
}

fn run_serz(serz: &Path, src: &Path, dest: &Path, kind: &str) -> Result<()> {
    let back = |p: &Path| std::path::PathBuf::from(p.to_string_lossy().replace('/', "\\"));
    let (serz, src, dest) = (back(serz), back(src), back(dest));
    let _ = fs::remove_file(&dest);
    let mut cmd = Command::new(&serz);
    cmd.arg(&src).arg(format!("/{kind}:{}", dest.display()));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let out = cmd.output()?;
    if !out.status.success() || fs::metadata(&dest).map(|m| m.len() == 0).unwrap_or(true) {
        return Err(xml_error(&format!(
            "serz failed for {}: {}{}",
            src.display(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    Ok(())
}

fn rgb565(c: u16) -> [u8; 3] {
    let (r, g, b) = ((c >> 11) & 31, (c >> 5) & 63, c & 31);
    [((r * 255 + 15) / 31) as u8, ((g * 255 + 31) / 63) as u8, ((b * 255 + 15) / 31) as u8]
}

/// Decodes one mip to RGBA8 (width*height*4 bytes). DXT1 uses its 1 bit alpha; the 16-byte formats
/// are decoded from their colour half only (alpha is shown opaque, since DXT3 and DXT5 cannot be
/// told apart in `.TgPcDx`).
pub fn decode_rgba(mip: &Mip) -> Result<Vec<u8>> {
    let format = detect_format(mip)?;
    let (w, h) = (mip.width as usize, mip.height as usize);
    let mut out = vec![255u8; w * h * 4];
    if format == PixelFormat::Argb8 {
        for (i, px) in mip.data.chunks_exact(4).enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
        return Ok(out);
    }
    let size = if format == PixelFormat::Dxt1 { 8 } else { 16 };
    let bw = w.div_ceil(4);
    for (bi, block) in mip.data.chunks_exact(size).enumerate() {
        let c = &block[size - 8..];
        let (c0, c1) = (u16::from_le_bytes([c[0], c[1]]), u16::from_le_bytes([c[2], c[3]]));
        let (a, b) = (rgb565(c0), rgb565(c1));
        let mut pal = [[a[0], a[1], a[2], 255], [b[0], b[1], b[2], 255], [0; 4], [0; 4]];
        let mix = |x: u8, y: u8, wx: u32, wy: u32, d: u32| ((x as u32 * wx + y as u32 * wy) / d) as u8;
        if c0 > c1 || format != PixelFormat::Dxt1 {
            for k in 0..3 {
                pal[2][k] = mix(a[k], b[k], 2, 1, 3);
                pal[3][k] = mix(a[k], b[k], 1, 2, 3);
            }
            pal[2][3] = 255;
            pal[3][3] = 255;
        } else {
            for k in 0..3 {
                pal[2][k] = mix(a[k], b[k], 1, 1, 2);
            }
            pal[2][3] = 255;
            pal[3] = [0, 0, 0, 0];
        }
        let bits = u32::from_le_bytes([c[4], c[5], c[6], c[7]]);
        let (bx, by) = ((bi % bw) * 4, (bi / bw) * 4);
        for py in 0..4 {
            for px in 0..4 {
                let (x, y) = (bx + px, by + py);
                if x < w && y < h {
                    let idx = ((bits >> (2 * (py * 4 + px))) & 3) as usize;
                    out[(y * w + x) * 4..(y * w + x) * 4 + 4].copy_from_slice(&pal[idx]);
                }
            }
        }
    }
    Ok(out)
}

/// Loads the largest mip of a `.dds` or `.TgPcDx` as `(width, height, RGBA8)` for display.
pub fn load_preview(path: &Path, serz: &Path, work: &Path) -> Result<(usize, usize, Vec<u8>)> {
    let mips = if path.extension().map(|e| e.eq_ignore_ascii_case("dds")).unwrap_or(false) {
        dds_to_mips(&fs::read(path)?)?
    } else {
        fs::create_dir_all(work)?;
        let xml_path = work.join("preview.xml");
        run_serz(serz, path, &xml_path, "xml")?;
        mips_from_xml(&String::from_utf8_lossy(&fs::read(&xml_path)?))?
    };
    let top = mips.iter().max_by_key(|m| m.width * m.height).ok_or_else(|| xml_error("keine Mips"))?;
    Ok((top.width as usize, top.height as usize, decode_rgba(top)?))
}

#[cfg(test)]
mod decode_tests {
    use super::*;

    #[test]
    fn decodes_a_solid_dxt1_block() {
        // c0 = pure red (0xF800), c1 = 0, all indices 0 -> red everywhere.
        let mip = Mip { width: 4, height: 4, data: vec![0x00, 0xF8, 0, 0, 0, 0, 0, 0] };
        let px = decode_rgba(&mip).unwrap();
        assert_eq!(px.len(), 64);
        assert!(px.chunks(4).all(|p| p == [255, 0, 0, 255]));
    }

    #[test]
    fn decodes_argb() {
        let mip = Mip { width: 1, height: 1, data: vec![1, 2, 3, 4] }; // B G R A
        assert_eq!(decode_rgba(&mip).unwrap(), vec![3, 2, 1, 4]);
    }
}

/// Converts a `.TgPcDx` to a `.dds` file. Returns the number of mips.
pub fn tgpcdx_to_dds(src: &Path, dest: &Path, serz: &Path, work: &Path) -> Result<usize> {
    fs::create_dir_all(work)?;
    let xml_path = work.join("tex.xml");
    run_serz(serz, src, &xml_path, "xml")?;
    let xml = String::from_utf8_lossy(&fs::read(&xml_path)?).into_owned();
    let mips = mips_from_xml(&xml)?;
    fs::write(dest, mips_to_dds(&mips)?)?;
    Ok(mips.len())
}

/// Converts a `.dds` to a `.TgPcDx`, using an existing `.TgPcDx` as the template for everything
/// but the pixels (name, format string). Returns the number of mips.
pub fn dds_to_tgpcdx(dds: &Path, template: &Path, dest: &Path, serz: &Path, work: &Path) -> Result<usize> {
    fs::create_dir_all(work)?;
    let template_xml = work.join("template.xml");
    run_serz(serz, template, &template_xml, "xml")?;
    let template_text = String::from_utf8_lossy(&fs::read(&template_xml)?).into_owned();
    let mips = dds_to_mips(&fs::read(dds)?)?;
    let xml = xml_with_mips(&template_text, &mips)?;
    let new_xml = work.join("new.xml");
    fs::write(&new_xml, xml)?;
    // serz64 only writes to names it knows (.bin); the result is copied to the wanted name.
    let out = work.join("new.bin");
    run_serz(serz, &new_xml, &out, "bin")?;
    fs::copy(&out, dest)?;
    Ok(mips.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dxt1_mips() -> Vec<Mip> {
        vec![
            Mip { width: 8, height: 8, data: (0..32).collect() },
            Mip { width: 4, height: 4, data: (100..108).collect() },
            Mip { width: 2, height: 2, data: (200..208).collect() },
        ]
    }

    #[test]
    fn dds_round_trip_keeps_every_mip() {
        let mips = dxt1_mips();
        let dds = mips_to_dds(&mips).unwrap();
        assert_eq!(&dds[0..4], b"DDS ");
        assert_eq!(&dds[84..88], b"DXT1");
        assert_eq!(dds_to_mips(&dds).unwrap(), mips);
    }

    #[test]
    fn detects_the_format_from_the_block_size() {
        let m = |n| Mip { width: 8, height: 8, data: vec![0; n] };
        assert_eq!(detect_format(&m(32)).unwrap(), PixelFormat::Dxt1);
        assert_eq!(detect_format(&m(64)).unwrap(), PixelFormat::Dxt5);
        assert_eq!(detect_format(&m(256)).unwrap(), PixelFormat::Argb8);
        assert!(detect_format(&m(7)).is_err());
    }

    #[test]
    fn xml_mips_round_trip_through_the_template() {
        let template = "<c><Width d:type=\"sUInt32\">512</Width><Height d:type=\"sUInt32\">512</Height><Mip><cHcImageDx d:id=\"1\"><Format d:type=\"cDeltaString\">HC_IMAGE_FORMAT_COMPRESSED</Format><IsSwizzled d:type=\"bool\">0</IsSwizzled><Width d:type=\"sUInt16\">512</Width><Height d:type=\"sUInt16\">512</Height><d:blob d:size=\"1\">00</d:blob></cHcImageDx></Mip></c>";
        let mips = dxt1_mips();
        let xml = xml_with_mips(template, &mips).unwrap();
        assert!(xml.contains("<Width d:type=\"sUInt32\">8</Width>"));
        assert_eq!(mips_from_xml(&xml).unwrap(), mips);
    }
}
