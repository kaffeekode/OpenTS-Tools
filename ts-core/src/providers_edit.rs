//! "Edit Providers", "Untick Providers from Editor" and "Correct Provider".
//!
//! STATUS: behaviour not verified against a real RailWorks run. The "ticked providers" of the World Editor are the
//! `<RBlueprintSetPreLoad>` list of the route's `RouteProperties.xml`; entries are generated from a built-in skeleton with
//! placeholders `xxxxxxxx` id, `aaaaaa` provider, `bbbbbb` product, and an empty `<RBlueprintSetPreLoad/>` is expanded into a
//! list. ASSUMED: that "Untick" empties the list (written as `<RBlueprintSetPreLoad/>`), what the form's list shows, and that
//! "Correct Provider" replaces the `Provider` text of every blueprint set id in a blueprint file. Ids are generated.
use std::path::Path;

use crate::consist_build::Rng;
use crate::editor;
use crate::error::{Error, Result};
use crate::providers::add_missing_preloads;
use crate::route::extract_blueprints;

pub const NOTE_KUJU: &str = "Your rolling-stock has been modified, ensure Kuju is ticked as Provider.";
pub const NO_PROVIDER: &str = "You do not appear to have selected a Provider?";

const OPEN: &str = "<RBlueprintSetPreLoad>";
const CLOSE: &str = "</RBlueprintSetPreLoad>";
const EMPTY: &str = "<RBlueprintSetPreLoad/>";

fn block(xml: &str) -> Option<&str> {
    let a = xml.find(OPEN)?;
    let b = xml[a..].find(CLOSE)? + a;
    Some(&xml[a..b])
}

/// The ticked `(Provider, Product)` pairs of a `RouteProperties.xml` text, in file order.
pub fn ticked(xml: &str) -> Vec<(String, String)> {
    let Some(b) = block(xml) else { return Vec::new() };
    b.split("<iBlueprintLibrary-cBlueprintSetID")
        .skip(1)
        .filter_map(|e| {
            let tag = |t: &str| {
                let a = e.find(&format!("<{t} "))?;
                let from = e[a..].find('>')? + a + 1;
                let to = e[from..].find('<')? + from;
                Some(e[from..to].trim().replace("&amp;", "&"))
            };
            Some((tag("Provider")?, tag("Product")?))
        })
        .collect()
}

/// Every distinct `(Provider, Product)` the route's blueprints use (what "Show Providers" can offer to tick).
pub fn used_by_route(xml: &str) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = extract_blueprints(xml).map(|b| b.into_iter().map(|r| (r.provider, r.product)).collect()).unwrap_or_default();
    v.sort_by_key(|(a, b)| (a.to_lowercase(), b.to_lowercase()));
    v.dedup_by(|a, b| a.0.eq_ignore_ascii_case(&b.0) && a.1.eq_ignore_ascii_case(&b.1));
    v.retain(|(a, b)| !a.is_empty() && !b.is_empty());
    v
}

/// Ticks `sets`: adds those not yet in the list (case-insensitive), expanding `<RBlueprintSetPreLoad/>` first.
/// Returns the new text and the number of added entries; text without the element is returned unchanged.
pub fn tick(xml: &str, sets: &[(String, String)]) -> (String, usize) {
    let src = if xml.contains(EMPTY) && !xml.contains(OPEN) {
        xml.replacen(EMPTY, &format!("{OPEN}\n\t{CLOSE}"), 1)
    } else {
        xml.to_string()
    };
    let (out, n) = add_missing_preloads(&src, sets);
    if n == 0 { (xml.to_string(), 0) } else { (out, n) }
}

/// Unticks: removes the pairs in `only` (case-insensitive), or all entries if `only` is `None` (then the element is
/// written as `<RBlueprintSetPreLoad/>`). Returns the new text and the number of removed entries.
pub fn untick(xml: &str, only: Option<&[(String, String)]>) -> (String, usize) {
    let (Some(a), Some(_)) = (xml.find(OPEN), block(xml)) else { return (xml.to_string(), 0) };
    let b = xml[a..].find(CLOSE).unwrap() + a;
    let inner = &xml[a + OPEN.len()..b];
    // Entries are the `<iBlueprintLibrary-cBlueprintSetID ...>...</iBlueprintLibrary-cBlueprintSetID>` blocks.
    const E_OPEN: &str = "<iBlueprintLibrary-cBlueprintSetID";
    const E_CLOSE: &str = "</iBlueprintLibrary-cBlueprintSetID>";
    let mut kept = String::new();
    let mut removed = 0;
    let mut rest = inner;
    while let Some(i) = rest.find(E_OPEN) {
        let Some(j) = rest[i..].find(E_CLOSE).map(|j| i + j + E_CLOSE.len()) else { break };
        let entry = &rest[i..j];
        let key = ticked(&format!("{OPEN}{entry}{CLOSE}")).into_iter().next();
        let drop = match (only, key) {
            (None, _) => true,
            (Some(list), Some((p, q))) => list.iter().any(|(lp, lq)| lp.eq_ignore_ascii_case(&p) && lq.eq_ignore_ascii_case(&q)),
            _ => false,
        };
        if drop {
            removed += 1;
            // also the white space in front of the dropped entry
            kept.push_str(rest[..i].trim_end_matches([' ', '\t']));
        } else {
            kept.push_str(&rest[..j]);
        }
        rest = &rest[j..];
        rest = rest.strip_prefix('\t').unwrap_or(rest);
    }
    kept.push_str(rest);
    if removed == 0 {
        return (xml.to_string(), 0);
    }
    let remaining = kept.contains(E_OPEN);
    let end = b + CLOSE.len();
    if remaining {
        (format!("{}{}{}{}{}", &xml[..a], OPEN, kept, CLOSE, &xml[end..]), removed)
    } else {
        (format!("{}{}{}", &xml[..a], EMPTY, &xml[end..]), removed)
    }
}

/// "Correct Provider" on a blueprint's XML text: every `Provider` leaf equal (case-sensitive) to `old` becomes `new`.
pub fn correct_provider(xml: &str, old: &str, new: &str) -> (String, usize) {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let from = format!("<Provider d:type=\"cDeltaString\">{}</Provider>", esc(old));
    let to = format!("<Provider d:type=\"cDeltaString\">{}</Provider>", esc(new));
    if old.is_empty() || new.is_empty() {
        return (xml.to_string(), 0);
    }
    let n = xml.matches(&from).count();
    (xml.replace(&from, &to), n)
}

/// File wrapper: `RouteProperties.xml` of a route folder (plain XML, `.bak` once).
fn edit_route(route_dir: &Path, serz: &Path, work: &Path, f: impl FnOnce(&str) -> (String, usize)) -> Result<usize> {
    let p = route_dir.join("RouteProperties.xml");
    let xml = editor::open_document(&p, serz, work)?;
    let (out, n) = f(&xml);
    if n > 0 {
        editor::save_document(&p, &out, serz, work)?;
    }
    Ok(n)
}

pub fn tick_in_route(route_dir: &Path, sets: &[(String, String)], serz: &Path, work: &Path) -> Result<usize> {
    edit_route(route_dir, serz, work, |x| tick(x, sets))
}

pub fn untick_in_route(route_dir: &Path, only: Option<&[(String, String)]>, serz: &Path, work: &Path) -> Result<usize> {
    edit_route(route_dir, serz, work, |x| untick(x, only))
}

/// "Correct Provider" for a list of blueprint files (`.bin` or `.xml`); returns files changed with their counts.
pub fn correct_provider_in_files(files: &[std::path::PathBuf], old: &str, new: &str, serz: &Path, work: &Path) -> Result<Vec<(std::path::PathBuf, usize)>> {
    if old.trim().is_empty() || new.trim().is_empty() {
        return Err(Error::Io(std::io::Error::other(NO_PROVIDER)));
    }
    let mut out = Vec::new();
    for f in files {
        let xml = editor::open_document(f, serz, work)?;
        let (text, n) = correct_provider(&xml, old.trim(), new.trim());
        if n > 0 {
            editor::save_document(f, &text, serz, work)?;
            out.push((f.clone(), n));
        }
    }
    Ok(out)
}

/// Writes `RouteProperties.xml` of a route with `f` applied: numbered backup (`.bak`, `.bak1` .. `.bak50`), atomic
/// write, read-back (the bytes and `check` on the ticked list of the written file), the `.MD5` next to it is deleted.
/// The original bytes are put back when a step fails. Returns the number of changed entries and the backup (`None` when
/// nothing had to change: nothing is written then).
fn edit_numbered(route_dir: &Path, f: impl FnOnce(&str) -> (String, usize), check: impl Fn(&[(String, String)]) -> bool) -> Result<(usize, Option<std::path::PathBuf>)> {
    let io = |s: String| Error::Io(std::io::Error::other(s));
    let p = route_dir.join("RouteProperties.xml");
    let orig = std::fs::read(&p)?;
    let text = String::from_utf8_lossy(&orig).into_owned();
    let (out, n) = f(&text);
    if n == 0 {
        return Ok((0, None));
    }
    let backup = (0..=50)
        .map(|i| {
            let mut s = p.as_os_str().to_owned();
            s.push(if i == 0 { ".bak".to_string() } else { format!(".bak{i}") });
            std::path::PathBuf::from(s)
        })
        .find(|b| !b.exists())
        .ok_or_else(|| io("Alle Sicherungen .bak..bak50 sind belegt".into()))?;
    std::fs::copy(&p, &backup)?;
    let put_back = |why: String| {
        let ok = editor::write_atomic(&p, &orig).is_ok() && std::fs::read(&p).ok().as_deref() == Some(orig.as_slice());
        io(if ok { why } else { format!("{why}; Wiederherstellen fehlgeschlagen, Sicherung: {}", backup.display()) })
    };
    if let Err(e) = editor::write_atomic(&p, out.as_bytes()) {
        return Err(put_back(e.to_string()));
    }
    match std::fs::read(&p) {
        Ok(b) if b == out.as_bytes() && check(&ticked(&String::from_utf8_lossy(&b))) => {}
        _ => return Err(put_back("Die geschriebene Datei zeigt die Änderung nicht".into())),
    }
    let mut md5 = p.as_os_str().to_owned();
    md5.push(".MD5");
    let _ = std::fs::remove_file(std::path::PathBuf::from(md5));
    Ok((n, Some(backup)))
}

fn has(list: &[(String, String)], p: &str, q: &str) -> bool {
    list.iter().any(|(a, b)| a.eq_ignore_ascii_case(p) && b.eq_ignore_ascii_case(q))
}

/// Ticks `sets` in `RouteProperties.xml` with a numbered backup and read-back. Returns entries added and the backup.
pub fn tick_numbered(route_dir: &Path, sets: &[(String, String)]) -> Result<(usize, Option<std::path::PathBuf>)> {
    edit_numbered(route_dir, |x| tick(x, sets), |t| sets.iter().all(|(p, q)| has(t, p.trim(), q.trim())))
}

/// Unticks the pairs of `only` in `RouteProperties.xml` with a numbered backup and read-back. Returns entries removed and
/// the backup.
pub fn untick_numbered(route_dir: &Path, only: &[(String, String)]) -> Result<(usize, Option<std::path::PathBuf>)> {
    edit_numbered(route_dir, |x| untick(x, Some(only)), |t| !only.iter().any(|(p, q)| has(t, p, q)))
}

/// Fresh entry text in the game's `iBlueprintLibrary-cBlueprintSetID` layout (for callers that build lists themselves).
pub fn prov_entry(provider: &str, product: &str, rng: &mut Rng) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    crate::skeletons::provider_entry(&rng.next_id(), &esc(provider), &esc(product))
}


#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = "<a>\n\t<RBlueprintSetPreLoad>\n\t\t<iBlueprintLibrary-cBlueprintSetID d:id=\"10\">\n\t\t\t<Provider d:type=\"cDeltaString\">Kuju</Provider>\n\t\t\t<Product d:type=\"cDeltaString\">Core</Product>\n\t\t</iBlueprintLibrary-cBlueprintSetID>\n\t\t<iBlueprintLibrary-cBlueprintSetID d:id=\"12\">\n\t\t\t<Provider d:type=\"cDeltaString\">DTG</Provider>\n\t\t\t<Product d:type=\"cDeltaString\">Pack</Product>\n\t\t</iBlueprintLibrary-cBlueprintSetID>\n\t</RBlueprintSetPreLoad>\n</a>";

    fn s(a: &str, b: &str) -> (String, String) {
        (a.to_string(), b.to_string())
    }

    #[test]
    fn lists_ticked() {
        assert_eq!(ticked(XML), vec![s("Kuju", "Core"), s("DTG", "Pack")]);
        assert!(ticked("<a/>").is_empty());
    }

    #[test]
    fn untick_selected_and_all() {
        let (one, n) = untick(XML, Some(&[s("dtg", "PACK")]));
        assert_eq!(n, 1);
        assert_eq!(ticked(&one), vec![s("Kuju", "Core")]);
        assert!(one.contains("</RBlueprintSetPreLoad>"));
        let (none, n) = untick(XML, None);
        assert_eq!(n, 2);
        assert!(none.contains("<RBlueprintSetPreLoad/>") && !none.contains("Kuju"));
        assert_eq!(untick(&none, None).1, 0);
        assert_eq!(untick(XML, Some(&[s("x", "y")])).1, 0);
    }

    #[test]
    fn tick_after_untick_all() {
        let (none, _) = untick(XML, None);
        let (back, n) = tick(&none, &[s("Kuju", "Core"), s("kuju", "core")]);
        assert_eq!(n, 1);
        assert_eq!(ticked(&back), vec![s("Kuju", "Core")]);
        assert_eq!(tick(&back, &[s("Kuju", "Core")]).1, 0);
    }

    #[test]
    fn numbered_edits_keep_backups_and_delete_md5() {
        let d = std::env::temp_dir().join(format!("ts-preload-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("RouteProperties.xml");
        std::fs::write(&f, XML).unwrap();
        std::fs::write(d.join("RouteProperties.xml.MD5"), "x").unwrap();
        let (n, b) = untick_numbered(&d, &[s("dtg", "pack")]).unwrap();
        assert_eq!((n, b.unwrap().file_name().unwrap().to_string_lossy().into_owned()), (1, "RouteProperties.xml.bak".to_string()));
        assert!(!d.join("RouteProperties.xml.MD5").exists());
        assert_eq!(ticked(&std::fs::read_to_string(&f).unwrap()), vec![s("Kuju", "Core")]);
        let (n, b) = tick_numbered(&d, &[s("A & B", "C")]).unwrap();
        assert_eq!(n, 1);
        assert!(b.unwrap().ends_with("RouteProperties.xml.bak1"));
        assert_eq!(ticked(&std::fs::read_to_string(&f).unwrap()).len(), 2);
        // nothing to do: nothing is written, no backup
        assert_eq!(tick_numbered(&d, &[s("kuju", "CORE")]).unwrap(), (0, None));
        assert!(!d.join("RouteProperties.xml.bak2").exists());
        // the first backup is still the original
        assert_eq!(std::fs::read_to_string(d.join("RouteProperties.xml.bak")).unwrap(), XML);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn corrects_provider() {
        let bp = "<Provider d:type=\"cDeltaString\">Old &amp; Co</Provider><Provider d:type=\"cDeltaString\">Kuju</Provider>";
        let (out, n) = correct_provider(bp, "Old & Co", "New");
        assert_eq!(n, 1);
        assert!(out.contains(">New<") && out.contains(">Kuju<"));
        assert_eq!(correct_provider(bp, "", "x").1, 0);
    }

    #[test]
    fn prov_entry_uses_template() {
        let e = prov_entry("A&B", "C", &mut Rng(3));
        assert!(e.contains(">A&amp;B</Provider>") && e.contains(">C</Product>") && !e.contains("xxxxxxxx"));
    }
}
