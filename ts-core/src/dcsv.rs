//! `.dcsv` (curve tables of rolling stock, e.g. `TractiveEffortVsThrottle.dcsv`) <-> `.csv`.
//!
//! A `.dcsv` is plain XML: a `cCSVArray` whose `CSVItem` list holds `cCSVItem` rows with
//! `X`, `Y` (float32) and `Name` (text). The CSV has the header `X,Y,Name`.

use std::fs;
use std::io;
use std::path::Path;

use crate::error::{Error, Result};

fn bad(msg: impl Into<String>) -> Error {
    Error::Io(io::Error::other(msg.into()))
}

/// Reads a `.dcsv` file. About one in nine is binary SERZ instead of XML; those go through `serz64`
/// (`work` is a scratch folder).
pub fn read_dcsv_file(path: &Path, serz: &Path, work: &Path) -> Result<Vec<Row>> {
    let bytes = fs::read(path)?;
    if bytes.starts_with(b"SERZ") {
        fs::create_dir_all(work)?;
        let xml = crate::editor::convert_to_xml(serz, path, &work.join("dcsv.xml"))?;
        parse_dcsv(&String::from_utf8_lossy(&fs::read(xml)?))
    } else {
        parse_dcsv(&String::from_utf8_lossy(&bytes))
    }
}

/// One row of a table.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub x: f32,
    pub y: f32,
    pub name: String,
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn unescape_xml(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn body<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = xml.find(&format!("<{tag}"))?;
    let gt = xml[open..].find('>')? + open;
    if xml.as_bytes()[gt - 1] == b'/' {
        return Some("");
    }
    let end = xml[gt..].find(&format!("</{tag}>"))? + gt;
    Some(&xml[gt + 1..end])
}

/// The longest numeric prefix of `text` as a number: shipped files contain things like
/// `49.67853,` that the game accepts.
fn lenient_f32(text: &str) -> Option<f32> {
    let t = text.trim();
    (1..=t.len())
        .rev()
        .filter(|n| t.is_char_boundary(*n))
        .find_map(|n| t[..n].parse::<f32>().ok())
}

/// Reads the rows of a `.dcsv` document. Tolerant like the game: a row ends where the next
/// `<cCSVItem` starts (some shipped files close a row with `</CSVItem>`), numbers may carry
/// trailing junk.
pub fn parse_dcsv(xml: &str) -> Result<Vec<Row>> {
    if !xml.contains("<cCSVArray") {
        return Err(bad("keine .dcsv-Datei (cCSVArray fehlt)"));
    }
    // Start positions of every `<cCSVItem>` / `<cCSVItem ...>` (not `<cCSVItems`).
    let mut starts = Vec::new();
    let mut at = 0;
    while let Some(i) = xml[at..].find("<cCSVItem") {
        let pos = at + i;
        let next = pos + "<cCSVItem".len();
        if matches!(xml.as_bytes().get(next), Some(b' ' | b'>')) {
            starts.push(pos);
        }
        at = next;
    }
    let mut rows = Vec::new();
    for (k, &pos) in starts.iter().enumerate() {
        let end = starts.get(k + 1).copied().unwrap_or(xml.len());
        let item = &xml[pos..end];
        let num = |tag: &str| -> Result<f32> {
            body(item, tag)
                .and_then(lenient_f32)
                .ok_or_else(|| bad(format!("Zeile {}: {tag} fehlt oder ist keine Zahl", k + 1)))
        };
        rows.push(Row { x: num("X")?, y: num("Y")?, name: unescape_xml(body(item, "Name").unwrap_or("").trim()) });
    }
    Ok(rows)
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// CSV text (header `X,Y,Name`) for the rows.
pub fn rows_to_csv(rows: &[Row]) -> String {
    let mut out = String::from("X,Y,Name\r\n");
    for r in rows {
        out.push_str(&format!("{},{},{}\r\n", r.x, r.y, csv_field(&r.name)));
    }
    out
}

/// Splits one CSV line (quotes and doubled quotes supported).
fn split_csv_line(line: &str) -> Vec<String> {
    let (mut fields, mut cur, mut quoted) = (Vec::new(), String::new(), false);
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            ('"', _) => quoted = !quoted,
            (',', false) => fields.push(std::mem::take(&mut cur)),
            (c, _) => cur.push(c),
        }
    }
    fields.push(cur);
    fields
}

/// Reads CSV text. A first line that is not numeric (a header) is skipped; empty lines are ignored.
pub fn parse_csv(text: &str) -> Result<Vec<Row>> {
    let mut rows = Vec::new();
    for (n, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let f = split_csv_line(line);
        let x = f.first().and_then(|v| v.trim().parse::<f32>().ok());
        let y = f.get(1).and_then(|v| v.trim().parse::<f32>().ok());
        match (x, y) {
            (Some(x), Some(y)) => rows.push(Row { x, y, name: f.get(2).cloned().unwrap_or_default() }),
            _ if n == 0 => continue,
            _ => return Err(bad(format!("Zeile {}: X und Y müssen Zahlen sein", n + 1))),
        }
    }
    Ok(rows)
}

/// The `.dcsv` XML for the rows.
pub fn rows_to_dcsv(rows: &[Row]) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<cCSVArray xmlns:d=\"http://www.kuju.com/TnT/2003/Delta\" d:version=\"1.0\" d:id=\"1\">\r\n\t<CSVItem>",
    );
    for (i, r) in rows.iter().enumerate() {
        out.push_str(&format!(
            "\r\n\t\t<cCSVItem d:id=\"{}\">\r\n\t\t\t<X d:type=\"sFloat32\">{}</X>\r\n\t\t\t<Y d:type=\"sFloat32\">{}</Y>\r\n\t\t\t<Name d:type=\"cDeltaString\">{}</Name>\r\n\t\t</cCSVItem>",
            i + 2,
            r.x,
            r.y,
            escape_xml(&r.name)
        ));
    }
    out.push_str("\r\n\t</CSVItem>\r\n</cCSVArray>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_and_dcsv_round_trip_with_awkward_names() {
        let rows = vec![
            Row { x: 0.0, y: 12.5, name: String::new() },
            Row { x: 100.0, y: -3.25, name: "a, \"b\" & <c>".into() },
        ];
        let dcsv = rows_to_dcsv(&rows);
        assert_eq!(parse_dcsv(&dcsv).unwrap(), rows);
        let csv = rows_to_csv(&rows);
        assert_eq!(parse_csv(&csv).unwrap(), rows);
        assert!(parse_csv("X,Y\n1,2\nfoo,3").is_err());
        assert!(parse_dcsv("<x/>").is_err());
    }
}
