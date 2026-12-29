//! Reads blueprint references straight out of a binary SERZ file (`.bin`), without `serz64.exe` and without
//! writing XML. Layout found by inspecting real files (see `Analyse_Rohdaten\agenten_2026-12-05\BERICHT_Ladezeit.md`):
//!
//! * header `SERZ` + 4 bytes; then a stream of lines;
//! * a line starts with `0xFF` + kind (`P` open element: name, u32 id, u32 children; `p` close: name; `V` value:
//!   name, type, value; `A` array: name, type, u8 count, values; `R`: name, u32; `N` nil; `C`: 5 bytes), or with a
//!   single byte < 0xFF that repeats the line stored in that slot of a 255-entry line cache (`line number % 255`);
//! * strings are `FF FF` + u32 length in characters + UTF-8, or a u16 index into the strings seen so far.
//!
//! Anything unexpected is an `Err`; the caller then falls back to `serz64`.

use std::collections::BTreeSet;

use crate::route::{fix_serz_text, BlueprintRef};

#[derive(Clone, Default)]
struct Line {
    kind: u8,
    name: String,
    ty: String,
}

struct Reader<'a> {
    d: &'a [u8],
    p: usize,
    strings: Vec<String>,
    cache: Vec<Line>,
    line_no: usize,
}

type R<T> = Result<T, String>;

impl<'a> Reader<'a> {
    fn need(&self, n: usize) -> R<()> {
        if self.p + n > self.d.len() {
            Err(format!("unexpected end at {}", self.p))
        } else {
            Ok(())
        }
    }

    fn u32(&mut self) -> R<u32> {
        self.need(4)?;
        let v = u32::from_le_bytes(self.d[self.p..self.p + 4].try_into().unwrap());
        self.p += 4;
        Ok(v)
    }

    fn string(&mut self) -> R<String> {
        self.need(2)?;
        if self.d[self.p] == 0xFF && self.d[self.p + 1] == 0xFF {
            self.p += 2;
            let len = self.u32()? as usize;
            let start = self.p;
            for _ in 0..len {
                self.need(1)?;
                let b = self.d[self.p];
                self.p += if b < 0x80 {
                    1
                } else if b < 0xE0 {
                    2
                } else if b < 0xF0 {
                    3
                } else {
                    4
                };
            }
            if self.p > self.d.len() {
                return Err("string runs past the end".into());
            }
            let s = String::from_utf8_lossy(&self.d[start..self.p]).into_owned();
            self.strings.push(s.clone());
            Ok(s)
        } else {
            let idx = u16::from_le_bytes([self.d[self.p], self.d[self.p + 1]]) as usize;
            self.p += 2;
            self.strings.get(idx).cloned().ok_or_else(|| format!("bad string index {idx}"))
        }
    }

    /// Skips or reads one value of `ty`; strings are returned.
    fn value(&mut self, ty: &str) -> R<Option<String>> {
        let skip = match ty {
            "bool" | "sInt8" | "sUInt8" => 1,
            "sInt16" | "sUInt16" => 2,
            "sInt32" | "sUInt32" | "sFloat32" => 4,
            "sInt64" | "sUInt64" | "sFloat64" => 8,
            "cDeltaString" => return self.string().map(Some),
            other => return Err(format!("unknown value type {other}")),
        };
        self.need(skip)?;
        self.p += skip;
        Ok(None)
    }

    /// Reads one value of `ty` as text: numbers in plain decimal form, `bool` as `0`/`1`; for floats also the
    /// `alt_encoding` (the little-endian bytes of the value as a 64-bit float, in hex, as `serz64` writes it).
    fn value_text(&mut self, ty: &str) -> R<(String, Option<String>)> {
        let n = match ty {
            "bool" | "sInt8" | "sUInt8" => 1,
            "sInt16" | "sUInt16" => 2,
            "sInt32" | "sUInt32" | "sFloat32" => 4,
            "sInt64" | "sUInt64" | "sFloat64" => 8,
            "cDeltaString" => return Ok((fix_serz_text(&self.string()?), None)),
            other => return Err(format!("unknown value type {other}")),
        };
        self.need(n)?;
        let b = &self.d[self.p..self.p + n];
        self.p += n;
        let alt = |f: f64| f.to_le_bytes().iter().map(|x| format!("{x:02X}")).collect::<String>();
        Ok(match ty {
            "bool" | "sUInt8" => (b[0].to_string(), None),
            "sInt8" => ((b[0] as i8).to_string(), None),
            "sInt16" => (i16::from_le_bytes([b[0], b[1]]).to_string(), None),
            "sUInt16" => (u16::from_le_bytes([b[0], b[1]]).to_string(), None),
            "sInt32" => (i32::from_le_bytes(b.try_into().unwrap()).to_string(), None),
            "sUInt32" => (u32::from_le_bytes(b.try_into().unwrap()).to_string(), None),
            "sInt64" => (i64::from_le_bytes(b.try_into().unwrap()).to_string(), None),
            "sUInt64" => (u64::from_le_bytes(b.try_into().unwrap()).to_string(), None),
            "sFloat32" => {
                let f = f32::from_le_bytes(b.try_into().unwrap());
                (f.to_string(), Some(alt(f as f64)))
            }
            _ => {
                let f = f64::from_le_bytes(b.try_into().unwrap());
                (f.to_string(), Some(alt(f)))
            }
        })
    }

    fn remember(&mut self, l: Line) {
        let slot = self.line_no % 255;
        if self.cache.len() <= slot {
            self.cache.resize(slot + 1, Line::default());
        }
        self.cache[slot] = l;
        self.line_no += 1;
    }
}

const ABS: &str = "iBlueprintLibrary::cAbsoluteBlueprintID";

/// The distinct `(Provider, Product, BlueprintID)` triples with a non-empty id, the same set
/// [`crate::route::extract_blueprints`] finds in the XML that `serz64` writes for this file.
pub fn blueprint_refs(data: &[u8]) -> Result<Vec<BlueprintRef>, String> {
    let mut out = BTreeSet::new();
    walk(data, |ev| {
        if let Event::Ref(_, bp) = ev {
            out.insert(bp);
        }
    })?;
    Ok(out.into_iter().collect())
}

/// The rail vehicles of a `Scenario.bin`, one entry per vehicle: (consist number starting at 1, blueprint). Like
/// `scenario_consists::parse_scenario_consists`, a vehicle is a `cOwnedEntity` inside the `RailVehicles` of a
/// `cConsist`, and its blueprint is the first non-empty blueprint id in that entity.
pub fn consist_vehicle_refs(data: &[u8]) -> Result<Vec<(usize, BlueprintRef)>, String> {
    let mut out = Vec::new();
    let (mut consists, mut entities, mut taken) = (0usize, 0usize, 0usize);
    walk(data, |ev| match ev {
        Event::Open("cConsist") => consists += 1,
        Event::Open("cOwnedEntity") => entities += 1,
        Event::Open(_) => {}
        Event::Ref(stack, bp) => {
            let at = |n: &str| stack.iter().rposition(|s| s == n);
            if let (Some(c), Some(rv), Some(e)) = (at("cConsist"), at("RailVehicles"), at("cOwnedEntity")) {
                if c < rv && rv < e && taken != entities {
                    taken = entities;
                    out.push((consists, bp));
                }
            }
        }
    })?;
    Ok(out)
}

/// The whole file as XML text in the layout `serz64` writes (element names with `-` instead of `::`, values with
/// their `d:type`, floats with `d:alt_encoding`), close enough for the readers that work on converted text (e.g.
/// `swap_fixup::parse_blueprint_info`). Used for reading many blueprints quickly; anything unexpected is an `Err`
/// and the caller falls back to `serz64`.
pub fn to_xml(data: &[u8]) -> Result<String, String> {
    use crate::scenario_fields::escape;
    if data.len() < 8 || &data[..4] != b"SERZ" {
        return Err("no SERZ header".into());
    }
    let mut r = Reader { d: data, p: 8, strings: Vec::new(), cache: Vec::new(), line_no: 0 };
    let mut out = String::with_capacity(data.len() * 3);
    out.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n");
    let mut stack: Vec<String> = Vec::new();
    while r.p < data.len() {
        let line = if data[r.p] == 0xFF {
            r.need(2)?;
            let kind = data[r.p + 1];
            r.p += 2;
            let mut l = Line { kind, ..Default::default() };
            match kind {
                b'C' | b'N' => {}
                b'P' | b'p' | b'R' => l.name = r.string()?,
                b'V' | b'A' => {
                    l.name = r.string()?;
                    l.ty = r.string()?;
                }
                other => return Err(format!("unknown token FF {other:#x} at {}", r.p - 2)),
            }
            r.remember(l.clone());
            l
        } else {
            let slot = data[r.p] as usize;
            r.p += 1;
            r.cache.get(slot).cloned().filter(|l| l.kind != 0).ok_or_else(|| format!("empty cache slot {slot}"))?
        };
        // List elements have no name; `serz64` writes them as `e`.
        let tag = if line.name.is_empty() { "e".to_string() } else { line.name.replace("::", "-") };
        match line.kind {
            b'P' => {
                let id = r.u32()?;
                r.u32()?;
                if id == 0 {
                    out.push_str(&format!("<{tag}>"));
                } else {
                    out.push_str(&format!("<{tag} d:id=\"{id}\">"));
                }
                stack.push(line.name.clone());
            }
            b'p' => {
                if stack.pop().as_ref() != Some(&line.name) {
                    return Err(format!("close mismatch {}", line.name));
                }
                out.push_str(&format!("</{tag}>\n"));
            }
            b'V' => {
                let (v, alt) = r.value_text(&line.ty)?;
                match alt {
                    Some(a) => out.push_str(&format!("<{tag} d:type=\"{}\" d:alt_encoding=\"{a}\" d:precision=\"string\">{v}</{tag}>", line.ty)),
                    None => out.push_str(&format!("<{tag} d:type=\"{}\">{}</{tag}>", line.ty, escape(&v))),
                }
            }
            b'A' => {
                r.need(1)?;
                let n = data[r.p] as usize;
                r.p += 1;
                let mut vals = Vec::with_capacity(n);
                for _ in 0..n {
                    vals.push(r.value_text(&line.ty)?.0);
                }
                out.push_str(&format!("<{tag} d:numElements=\"{n}\" d:elementType=\"{}\" d:precision=\"string\">{}</{tag}>", line.ty, escape(&vals.join(" "))));
            }
            b'R' => {
                let v = r.u32()?;
                out.push_str(&format!("<{tag} d:type=\"ref\">{v}</{tag}>"));
            }
            b'C' => {
                r.need(5)?;
                r.p += 5;
            }
            _ => {}
        }
    }
    if !stack.is_empty() {
        return Err(format!("{} elements left open", stack.len()));
    }
    Ok(out)
}

enum Event<'a> {
    /// An element was opened.
    Open(&'a str),
    /// A blueprint triple with a non-empty id closed; the element stack it closed in (innermost last).
    Ref(&'a [String], BlueprintRef),
}

fn walk(data: &[u8], mut on: impl FnMut(Event)) -> Result<(), String> {
    if data.len() < 8 || &data[..4] != b"SERZ" {
        return Err("no SERZ header".into());
    }
    let mut r = Reader { d: data, p: 8, strings: Vec::new(), cache: Vec::new(), line_no: 0 };
    let mut stack: Vec<String> = Vec::new();
    let (mut in_abs, mut abs_depth) = (false, 0usize);
    let (mut provider, mut product, mut id) = (String::new(), String::new(), String::new());

    while r.p < data.len() {
        let line = if data[r.p] == 0xFF {
            r.need(2)?;
            let kind = data[r.p + 1];
            r.p += 2;
            let mut l = Line { kind, ..Default::default() };
            match kind {
                b'C' => r.need(5)?,
                b'N' => {}
                b'P' | b'p' | b'R' => l.name = r.string()?,
                b'V' | b'A' => {
                    l.name = r.string()?;
                    l.ty = r.string()?;
                }
                other => return Err(format!("unknown token FF {other:#x} at {}", r.p - 2)),
            }
            r.remember(l.clone());
            l
        } else {
            let slot = data[r.p] as usize;
            r.p += 1;
            r.cache.get(slot).cloned().filter(|l| l.kind != 0).ok_or_else(|| format!("empty cache slot {slot}"))?
        };
        match line.kind {
            b'P' => {
                r.need(8)?;
                r.p += 8;
                on(Event::Open(&line.name));
                stack.push(line.name.clone());
                if line.name == ABS {
                    in_abs = true;
                    abs_depth = stack.len();
                    provider.clear();
                    product.clear();
                    id.clear();
                }
            }
            b'p' => {
                if stack.last() != Some(&line.name) {
                    return Err(format!("close mismatch {}", line.name));
                }
                if in_abs && abs_depth == stack.len() {
                    in_abs = false;
                    let id_t = fix_serz_text(&id).trim().to_string();
                    if !id_t.is_empty() {
                        let bp = BlueprintRef {
                            provider: fix_serz_text(&provider).trim().to_string(),
                            product: fix_serz_text(&product).trim().to_string(),
                            id: id_t,
                        };
                        on(Event::Ref(&stack, bp));
                    }
                }
                stack.pop();
            }
            b'V' => {
                if let Some(v) = r.value(&line.ty)? {
                    if in_abs {
                        match line.name.as_str() {
                            "Provider" => provider = v,
                            "Product" => product = v,
                            "BlueprintID" => id = v,
                            _ => {}
                        }
                    }
                }
            }
            b'A' => {
                r.need(1)?;
                let n = data[r.p] as usize;
                r.p += 1;
                for _ in 0..n {
                    r.value(&line.ty)?;
                }
            }
            b'R' => {
                r.need(4)?;
                r.p += 4;
            }
            b'C' => {
                r.need(5)?;
                r.p += 5;
            }
            _ => {}
        }
    }
    if !stack.is_empty() {
        return Err(format!("{} elements left open", stack.len()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(out: &mut Vec<u8>, t: &str) {
        out.extend([0xFF, 0xFF]);
        out.extend((t.chars().count() as u32).to_le_bytes());
        out.extend(t.as_bytes());
    }

    #[test]
    fn reads_a_blueprint_triple() {
        let mut b = b"SERZ\0\0\x01\0".to_vec();
        b.extend([0xFF, b'P']);
        s(&mut b, ABS);
        b.extend([0u8; 8]);
        for (k, v) in [("Provider", "RSC"), ("Product", "Pack"), ("BlueprintID", "Scenery\\a.xml")] {
            b.extend([0xFF, b'V']);
            s(&mut b, k);
            s(&mut b, "cDeltaString");
            s(&mut b, v);
        }
        b.extend([0xFF, b'p']);
        s(&mut b, ABS);
        let refs = blueprint_refs(&b).unwrap();
        assert_eq!(refs, vec![BlueprintRef { provider: "RSC".into(), product: "Pack".into(), id: "Scenery\\a.xml".into() }]);
        assert!(blueprint_refs(b"nope").is_err());
        assert!(blueprint_refs(&b[..b.len() - 3]).is_err());
    }

    fn open(b: &mut Vec<u8>, name: &str) {
        b.extend([0xFF, b'P']);
        s(b, name);
        b.extend([0u8; 8]);
    }

    fn close(b: &mut Vec<u8>, name: &str) {
        b.extend([0xFF, b'p']);
        s(b, name);
    }

    fn abs(b: &mut Vec<u8>, id: &str) {
        open(b, ABS);
        for (k, v) in [("Provider", "P"), ("Product", "Q"), ("BlueprintID", id)] {
            b.extend([0xFF, b'V']);
            s(b, k);
            s(b, "cDeltaString");
            s(b, v);
        }
        close(b, ABS);
    }

    #[test]
    fn converts_to_xml_like_serz() {
        let mut b = b"SERZ\0\0\x01\0".to_vec();
        open(&mut b, "cWagonBlueprint");
        abs(&mut b, "RV\\a & b.xml");
        b.extend([0xFF, b'V']);
        s(&mut b, "Mass");
        s(&mut b, "sFloat32");
        b.extend(5.0f32.to_le_bytes());
        b.extend([0xFF, b'A']);
        s(&mut b, "Pos");
        s(&mut b, "sInt32");
        b.push(2);
        b.extend(3i32.to_le_bytes());
        b.extend((-4i32).to_le_bytes());
        close(&mut b, "cWagonBlueprint");
        let x = to_xml(&b).unwrap();
        assert!(x.contains("<cWagonBlueprint>") && x.contains("</cWagonBlueprint>"));
        assert!(x.contains("<iBlueprintLibrary-cAbsoluteBlueprintID><Provider d:type=\"cDeltaString\">P</Provider>"));
        assert!(x.contains(">RV\\a &amp; b.xml</BlueprintID>"));
        assert!(x.contains("<Mass d:type=\"sFloat32\" d:alt_encoding=\"0000000000001440\" d:precision=\"string\">5</Mass>"));
        assert!(x.contains("d:elementType=\"sInt32\" d:precision=\"string\">3 -4</Pos>"));
        assert_eq!(crate::swap_fixup::parse_blueprint_info(&x).mass, Some(5.0));
        assert!(to_xml(&b[..b.len() - 2]).is_err());
    }

    #[test]
    fn lists_one_blueprint_per_vehicle_and_consist() {
        let mut b = b"SERZ\0\0\x01\0".to_vec();
        open(&mut b, "cRecordSet");
        for vehicles in [&["RailVehicles\\a.xml", "RailVehicles\\a.xml"][..], &["RailVehicles\\b.xml"][..]] {
            open(&mut b, "cConsist");
            open(&mut b, "RailVehicles");
            for v in vehicles {
                open(&mut b, "cOwnedEntity");
                abs(&mut b, v);
                abs(&mut b, ""); // empty reskin slot
                abs(&mut b, "RailVehicles\\other.xml"); // a later id of the same entity is not the vehicle
                close(&mut b, "cOwnedEntity");
            }
            close(&mut b, "RailVehicles");
            close(&mut b, "cConsist");
        }
        abs(&mut b, "Scenery\\outside.xml");
        close(&mut b, "cRecordSet");
        let got: Vec<(usize, String)> = consist_vehicle_refs(&b).unwrap().into_iter().map(|(c, r)| (c, r.id)).collect();
        assert_eq!(got, vec![(1, "RailVehicles\\a.xml".into()), (1, "RailVehicles\\a.xml".into()), (2, "RailVehicles\\b.xml".into())]);
        assert_eq!(blueprint_refs(&b).unwrap().len(), 4, "the distinct set is unchanged");
    }

    #[test]
    fn names_unnamed_elements_e_as_serz64_does() {
        let mut b = b"SERZ\0\0\x01\0".to_vec();
        open(&mut b, "Element");
        b.extend([0xFF, b'V']);
        s(&mut b, "");
        s(&mut b, "sInt32");
        b.extend(7i32.to_le_bytes());
        close(&mut b, "Element");
        let xml = to_xml(&b).unwrap();
        assert!(xml.contains("<Element><e d:type=\"sInt32\">7</e></Element>"), "{xml}");
    }
}
