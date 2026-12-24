//! "Raise or Lower Track": shifts the height of every track ribbon point in `Networks\tracks.bin`
//! by a fixed amount in metres. The ribbon heights are `<_height>`; with `objects` the positions of the track-side
//! objects stored in the same file (switch stands and the like, `<Height>` inside `cFarMatrix`) move as well.

use std::path::Path;

use crate::error::{Error, Result};

/// Shifts every `<_height ... alt_encoding="HEX" ...>value</_height>` by `delta` metres and keeps the
/// exact-encoding attribute (the f32 value as little-endian f64) in step with the text.
/// Returns the new XML and the number of heights changed.
pub fn shift_heights(xml: &str, delta: f32) -> (String, usize) {
    shift(xml, "<_height ", "</_height>", delta)
}

/// The same for the positions of the objects on the track (`<Height d:type=...>`; the `<Height>` list of a ribbon
/// has no attributes and is not matched).
pub fn shift_object_heights(xml: &str, delta: f32) -> (String, usize) {
    shift(xml, "<Height d:type=", "</Height>", delta)
}

#[allow(non_snake_case)]
fn shift(xml: &str, OPEN: &str, CLOSE: &str, delta: f32) -> (String, usize) {
    let mut out = String::with_capacity(xml.len());
    let (mut pos, mut n) = (0, 0);
    while let Some(i) = xml[pos..].find(OPEN) {
        let start = pos + i;
        let Some(gt) = xml[start..].find('>').map(|g| start + g) else { break };
        let Some(end) = xml[gt..].find(CLOSE).map(|e| gt + e) else { break };
        let tag = &xml[start..gt];
        let Ok(value) = xml[gt + 1..end].trim().parse::<f32>() else {
            out.push_str(&xml[pos..end + CLOSE.len()]);
            pos = end + CLOSE.len();
            continue;
        };
        let new = value + delta;
        let text = trim_number(new);
        let enc: String = (new as f64).to_le_bytes().iter().map(|b| format!("{b:02X}")).collect();
        let new_tag = match tag.find("alt_encoding=\"") {
            Some(a) => {
                let from = start + a + "alt_encoding=\"".len() - start;
                let to = tag[from..].find('"').map(|q| from + q).unwrap_or(tag.len());
                format!("{}{}{}", &tag[..from], enc, &tag[to..])
            }
            None => tag.to_string(),
        };
        out.push_str(&xml[pos..start]);
        out.push_str(&new_tag);
        out.push('>');
        out.push_str(&text);
        out.push_str(CLOSE);
        pos = end + CLOSE.len();
        n += 1;
    }
    out.push_str(&xml[pos..]);
    (out, n)
}

fn trim_number(v: f32) -> String {
    let s = format!("{:.4}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-" || s == "-0" { "0".to_string() } else { s.to_string() }
}

/// Applies [`shift_heights`] to `<route>\Networks\tracks.bin` (a loose file; one-time `.bak`).
/// Returns the number of track heights and of object positions changed.
pub fn raise_lower_track(route_dir: &Path, serz: &Path, work: &Path, delta: f32, objects: bool) -> Result<(usize, usize)> {
    let file = ["tracks.bin", "Tracks.bin"]
        .iter()
        .map(|n| route_dir.join("Networks").join(n))
        .find(|p| p.is_file())
        .ok_or_else(|| Error::Io(std::io::Error::other("Networks\tracks.bin liegt nicht lose in der Strecke")))?;
    let text = crate::editor::open_document(&file, serz, work)?;
    let (mut new, n) = shift_heights(&text, delta);
    let mut moved = 0;
    if objects {
        (new, moved) = shift_object_heights(&new, delta);
    }
    if n + moved > 0 {
        crate::editor::save_document(&file, &new, serz, work)?;
    }
    Ok((n, moved))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn objects_move_without_touching_the_height_list() {
        let xml = r#"<Height><_height d:type="sFloat32">1</_height></Height><Height d:type="sFloat32" d:alt_encoding="00" d:precision="string">43.5</Height>"#;
        let (out, n) = shift_object_heights(xml, 0.5);
        assert_eq!(n, 1);
        assert!(out.contains(">44</Height>") && out.contains(">1</_height>"));
    }

    #[test]
    fn shifts_text_and_exact_encoding_together() {
        let xml = r#"<a><_height d:type="sFloat32" d:alt_encoding="000000C0F528DC3F" d:precision="string">0.44</_height><x/><_height d:type="sFloat32" d:alt_encoding="0000000000000000" d:precision="string">0</_height></a>"#;
        let (out, n) = shift_heights(xml, -0.2);
        assert_eq!(n, 2);
        assert!(out.contains(">0.24</_height>"));
        assert!(out.contains(">-0.2</_height>"));
        let enc: String = (0.24f32 as f64).to_le_bytes().iter().map(|b| format!("{b:02X}")).collect();
        assert!(out.contains(&format!("alt_encoding=\"{enc}\"")));
        assert_eq!(shift_heights(&out, 0.2).1, 2);
    }
}
