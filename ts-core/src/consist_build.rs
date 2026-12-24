//! Consist building: saved consists (`Content\ConsistTemplates.bin`), the
//! rolling-stock index (`index.csv`) prompts, "Load pool of wagons" / "Generate consist", "Find Available
//! Rolling Stock", "Save as Named Consist" and the loose-consist files (`SavedFiles\*.txt`).
//!
//! STATUS: behaviour not verified against a real RailWorks run. What each part rests on:
//! * Built-in text skeletons for the consist header, consist name and consist template entry (placeholders `qqqqq` file id,
//!   `zzzzz` consist id, `xxxxx` name, `yyyyy` key, `aaaaa` entry id, `bbbbb` provider, `ccccc` product, `ddddd` blueprint id,
//!   `eeeee` flipped); the order header, consists, `</Record></cRecordSet>`; the `.bak` copy before writing; the message texts.
//! * FORMAT of the file seen in a real `ConsistTemplates.xml` of the game (Content folder): `cConsistTemplate` with
//!   `Name`/localised string, `ConsistEntry` of `cConsistTemplateEntry` (Provider, Product, BlueprintID, Flipped 0/1).
//!   No `Loaded` element is written.
//! * ASSUMED / NOT VERIFIED: the value written for `eeeee` ("0"/"1" as in the game's own file), the random ids, which language
//!   slots get the name (all five filled ones), the algorithm of "Generate consist" (here: loco first, then N random wagons),
//!   the place where "Add saved loose consist" inserts (after the last `</cConsist>`), the layout of "Find Available".
use crate::skeletons;
use std::fs;
use std::path::{Path, PathBuf};

use crate::editor;
use crate::error::{Error, Result};
use crate::route::{extract_blueprints, BlueprintRef};
use crate::stock_index::{self, StockRow};


/// Texts (menu texts numbers in brackets, strings of the exe otherwise).
pub mod texts {
    pub const SAVED_CONSISTS: &str = "Saved Consists"; // 390
    pub const EDIT_CONSISTS: &str = "Edit Consists"; // 391
    pub const BUILD_CONSISTS: &str = "Build Consists"; // 392
    pub const ADD_NEW: &str = "Add new consist"; // 393
    pub const DELETE: &str = "Delete"; // 394
    pub const FLIP: &str = "Flip"; // 395
    pub const INSERT_AFTER: &str = "Insert after selected"; // 396
    pub const INSERT_MULTI: &str = "Insert multiple times"; // 397
    pub const RENAME: &str = "Rename consist"; // 398
    pub const LOAD_POOL: &str = "Load pool of wagons"; // 399
    pub const GENERATE: &str = "Generate consist"; // 400
    pub const CLEAR_GRID: &str = "Clear grid"; // 401
    pub const USE_INDEX: &str = "Use index file"; // 634
    pub const SAVE_NAMED: &str = "Save as Named Consist"; // 628
    pub const NOT_SAVED: &str = "You have not saved the ConsistTemplate.bin file"; // 580
    pub const NO_INDEX_FILE: &str = "You do not appear to have an index file named Index.csv.\nEither generate a new one from the Edit Assets screen or\nselect one from the 'Files menu'.";
    pub const NO_SAVED: &str = "You currently don't have any saved consists.\nDo you wish to create some?";
    pub const INVALID: &str = "This Consist Template file appears to be invalid.";
    pub const NOT_WRITTEN: &str = "Your new ConsistTemplate.bin file was not written.\nNo changes have been made to the original.";
    pub const WRITTEN: &str = "Your new ConsistTemplate.bin file is now ready for use.";
    pub const MISSING_STOCK: &str = "The following rolling-stock listed in the consist is missing";
    pub const NO_PLACE: &str = "You do not appear to have selected somewhere to place rolling stock";
    pub const NO_STOCK: &str = "You do not appear to have selected any rolling stock";
    pub const NO_SELECTED_DELETE: &str = "You do not appear to have selected an item to delete?";
    pub const HOW_MANY: &str = "How many instances do you wish to install?";
    pub const NEW_NAME: &str = "Name of new consist";
    pub const BUILD_HINT: &str = "Select rolling stock for new consist from the box below, they will be added to the top box in order. When finished click the 'Save' button.";
    pub const NO_CONSIST_SELECTED: &str = "You do not appear to have selected a consist?";
    pub const NO_LOOSE_SELECTED: &str = "You do not appear to have selected a Loose Consist?";
    pub const LOOSE_SAVED: &str = "Your Loose Consist has been saved. .";
    pub const LOOSE_NOTE: &str = "Note: A saved Loose Consist can only be inserted into the same location as it was originally standing...\nDo you wish to do this?";
    pub const NO_SAVED_FILES: &str = "You have no Saved Files to insert?";
    pub const LOOSE_INSERTED: &str = "Your Loose Consist has been inserted, now save the scenario.";
}

// ---------------------------------------------------------------------------------------------------------------
// small helpers

/// Tiny deterministic generator (any source works for ids and picks).
#[derive(Debug, Clone)]
pub struct Rng(pub u64);

impl Rng {
    pub fn from_time() -> Self {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
        Rng(t | 1)
    }
    pub fn next_u32(&mut self) -> u32 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) as u32
    }
    /// 9-digit id like the `d:id` values of the game's files.
    pub fn next_id(&mut self) -> String {
        format!("{}", 100_000_000 + self.next_u32() % 900_000_000)
    }
    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 { 0 } else { self.next_u32() as usize % n }
    }
    pub fn guid(&mut self) -> String {
        let (a, b, c, d) = (self.next_u32(), self.next_u32(), self.next_u32(), self.next_u32());
        format!("{:08x}-{:04x}-4{:03x}-{:04x}-{:04x}{:08x}", a, b >> 16, b & 0xfff, 0x8000 | (c & 0x3fff), c >> 16, d)
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn unesc(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// Text of the first `<tag ...>text</tag>` in `s`.
fn tag_text(s: &str, tag: &str) -> Option<String> {
    let mut at = 0;
    loop {
        let open = s[at..].find(&format!("<{tag}"))? + at;
        let after = open + tag.len() + 1;
        if !matches!(s.as_bytes().get(after), Some(b' ' | b'>' | b'/')) {
            at = after;
            continue;
        }
        let gt = s[open..].find('>')? + open;
        if s.as_bytes()[gt - 1] == b'/' {
            return Some(String::new());
        }
        let end = s[gt..].find(&format!("</{tag}>"))? + gt;
        return Some(unesc(s[gt + 1..end].trim()));
    }
}

// ---------------------------------------------------------------------------------------------------------------
// saved consists (Content\ConsistTemplates.bin)

/// One vehicle row of a consist grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedEntry {
    pub blueprint: BlueprintRef,
    pub flipped: bool,
}

/// One `cConsistTemplate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedConsist {
    pub id: String,
    pub name: String,
    /// `Key` of the localised name (GUID text).
    pub key: String,
    pub entries: Vec<SavedEntry>,
}

/// Reads all `cConsistTemplate` of a converted `ConsistTemplates.bin`. `None` if the text has none
/// (e.g. "This Consist Template file appears to be invalid.").
pub fn parse_saved(xml: &str) -> Option<Vec<SavedConsist>> {
    if !xml.contains("<cConsistTemplate") {
        return None;
    }
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(i) = xml[pos..].find("<cConsistTemplate d") {
        let start = pos + i;
        let end = xml[start..].find("</cConsistTemplate>").map(|e| start + e).unwrap_or(xml.len());
        let block = &xml[start..end];
        pos = end.max(start + 1);
        let id = block[..block.find('>').unwrap_or(0)].split("d:id=\"").nth(1).and_then(|r| r.split('"').next()).unwrap_or("").to_string();
        // Name: the first filled language (English first), like the grid shows it.
        let name_block = block.find("<Name>").and_then(|a| block[a..].find("</Name>").map(|b| &block[a..a + b])).unwrap_or("");
        let name = ["English", "German", "French", "Italian", "Spanish", "Dutch", "Polish", "Russian"]
            .iter()
            .filter_map(|l| tag_text(name_block, l))
            .find(|t| !t.is_empty())
            .unwrap_or_default();
        let key = tag_text(name_block, "Key").unwrap_or_default();
        let mut entries = Vec::new();
        let mut at = 0;
        while let Some(j) = block[at..].find("<cConsistTemplateEntry") {
            let es = at + j;
            let ee = block[es..].find("</cConsistTemplateEntry>").map(|e| es + e).unwrap_or(block.len());
            let e = &block[es..ee];
            at = ee.max(es + 1);
            if let Some(bp) = extract_blueprints(e).ok().and_then(|v| v.into_iter().next()) {
                let flipped = tag_text(e, "Flipped").map(|f| f == "1" || f.eq_ignore_ascii_case("eTrue") || f == "true").unwrap_or(false);
                entries.push(SavedEntry { blueprint: bp, flipped });
            }
        }
        out.push(SavedConsist { id, name, key, entries });
    }
    Some(out)
}

/// The text of one consist from the templates (`ConsistName.txt` + one `ConsistTemplateEntry.txt` per
/// vehicle + `</ConsistEntry>` + `</cConsistTemplate>`). The name goes into the five slots the template marks.
pub fn consist_xml(c: &SavedConsist, rng: &mut Rng) -> String {
    let id = if c.id.is_empty() { rng.next_id() } else { c.id.clone() };
    let key = if c.key.is_empty() { rng.guid() } else { c.key.clone() };
    let mut s = skeletons::consist_name(&id, &esc(&c.name), &key);
    for e in &c.entries {
        s.push_str(&skeletons::consist_entry(
            &rng.next_id(),
            &esc(&e.blueprint.provider),
            &esc(&e.blueprint.product),
            &esc(&e.blueprint.id),
            e.flipped,
        ));
    }
    s.push_str(&skeletons::consist_close());
    s
}

/// Whole `ConsistTemplates` text: header, every consist, footer.
pub fn saved_to_xml(list: &[SavedConsist], rng: &mut Rng) -> String {
    let mut s = skeletons::consist_header(&rng.next_id());
    for c in list {
        s.push_str(&consist_xml(c, rng));
    }
    s.push_str(&skeletons::consist_footer());
    s
}

/// "Save as Named Consist" step: appends `c` to the existing file text before `</Record`; `existing = None` creates the
/// file from the header. `None` result = the file is invalid (e.g. message, nothing written).
pub fn append_saved(existing: Option<&str>, c: &SavedConsist, rng: &mut Rng) -> Option<String> {
    match existing {
        None => Some(saved_to_xml(std::slice::from_ref(c), rng)),
        Some(x) => {
            let at = x.rfind("</Record")?;
            let line = x[..at].rfind('\n').map(|i| i + 1).filter(|&l| x[l..at].trim().is_empty()).unwrap_or(at);
            Some(format!("{}{}{}", &x[..line], consist_xml(c, rng), &x[line..]))
        }
    }
}

pub fn saved_path(rw: &Path) -> PathBuf {
    rw.join("Content").join("ConsistTemplates.bin")
}

/// Reads the saved consists; a missing file gives an empty list (the caller may then offer to create some).
pub fn load_saved(rw: &Path, serz: &Path, work: &Path) -> Result<Vec<SavedConsist>> {
    let p = saved_path(rw);
    if !p.is_file() {
        return Ok(Vec::new());
    }
    let xml = editor::open_document(&p, serz, work)?;
    parse_saved(&xml).ok_or_else(|| Error::Io(std::io::Error::other(texts::INVALID)))
}

/// Writes the list as `ConsistTemplates.bin` (`.bak` of the old file by `save_document`).
pub fn write_saved(rw: &Path, list: &[SavedConsist], serz: &Path, work: &Path) -> Result<()> {
    let xml = saved_to_xml(list, &mut Rng::from_time());
    editor::save_document(&saved_path(rw), &xml, serz, work)
}

/// "Save as Named Consist" in the scenario editor: consist number `n` (1-based) of the scenario text becomes a new saved
/// consist `name`, appended to the saved file.
pub fn save_named_consist(rw: &Path, scenario_xml: &str, n: usize, name: &str, serz: &Path, work: &Path) -> Result<()> {
    let c = scenario_to_saved(scenario_xml, n, name, &mut Rng::from_time())
        .ok_or_else(|| Error::Io(std::io::Error::other(texts::NO_CONSIST_SELECTED)))?;
    let p = saved_path(rw);
    let existing = if p.is_file() { Some(editor::open_document(&p, serz, work)?) } else { None };
    let xml = append_saved(existing.as_deref(), &c, &mut Rng::from_time())
        .ok_or_else(|| Error::Io(std::io::Error::other(texts::NOT_WRITTEN)))?;
    editor::save_document(&p, &xml, serz, work)
}

// ---------------------------------------------------------------------------------------------------------------
// scenario consists <-> saved / loose

fn consist_blocks(xml: &str) -> Vec<(usize, usize)> {
    let mut v = Vec::new();
    let mut pos = 0;
    while let Some(i) = xml[pos..].find("<cConsist d:id") {
        let s = pos + i;
        let Some(e) = xml[s..].find("</cConsist>") else { break };
        v.push((s, s + e + "</cConsist>".len()));
        pos = s + e + 1;
    }
    v
}

/// The vehicles of consist `n` (1-based) of a scenario as grid rows (blueprint and `Flipped`).
pub fn scenario_to_saved(xml: &str, n: usize, name: &str, rng: &mut Rng) -> Option<SavedConsist> {
    let (s, e) = *consist_blocks(xml).get(n.checked_sub(1)?)?;
    let block = &xml[s..e];
    let mut entries = Vec::new();
    let mut at = 0;
    while let Some(j) = block[at..].find("<cOwnedEntity") {
        let es = at + j;
        let ee = block[es..].find("</cOwnedEntity>").map(|x| es + x).unwrap_or(block.len());
        let ent = &block[es..ee];
        at = ee.max(es + 1);
        if let Some(bp) = extract_blueprints(ent).ok().and_then(|v| v.into_iter().next()) {
            entries.push(SavedEntry { blueprint: bp, flipped: tag_text(ent, "Flipped").is_some_and(|f| f == "1") });
        }
    }
    if entries.is_empty() {
        return None;
    }
    Some(SavedConsist { id: rng.next_id(), name: name.to_string(), key: rng.guid(), entries })
}

/// A loose consist = a consist without a driver (label "Loose Consist" in the consist list).
pub fn is_loose(xml: &str, n: usize) -> Option<bool> {
    let (s, e) = *consist_blocks(xml).get(n.checked_sub(1)?)?;
    let b = &xml[s..e];
    let has_driver = tag_text(b, "Driver").is_some_and(|t| t.contains("<cDriver"));
    Some(!has_driver)
}

/// "Save Selected Loose Consist": the text of the `<cConsist d ...>..</cConsist>` block, as written to `SavedFiles\*.txt`.
pub fn extract_loose_consist(xml: &str, n: usize) -> Option<String> {
    if !is_loose(xml, n)? {
        return None;
    }
    let (s, e) = consist_blocks(xml)[n - 1];
    Some(xml[s..e].to_string())
}

/// "Add Previously Saved Loose Consist": inserts the block after the last `</cConsist>` of the scenario text (INFERRED
/// place). `None` if the block is not a consist or the scenario has none.
pub fn add_loose_consist(xml: &str, block: &str) -> Option<String> {
    if !block.trim_start().starts_with("<cConsist d") || !block.contains("</cConsist>") {
        return None;
    }
    let (_, end) = *consist_blocks(xml).last()?;
    Some(format!("{}\r\n{}{}", &xml[..end], block.trim_end(), &xml[end..]))
}

pub fn saved_files_dir(ts_tools: &Path) -> PathBuf {
    ts_tools.join("SavedFiles")
}

/// Writes the loose consist of the scenario into `SavedFiles\<name>.txt`.
pub fn save_loose_consist(ts_tools: &Path, xml: &str, n: usize, name: &str) -> Result<PathBuf> {
    let block = extract_loose_consist(xml, n).ok_or_else(|| Error::Io(std::io::Error::other(texts::NO_LOOSE_SELECTED)))?;
    let clean: String = name.chars().filter(|c| !matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')).collect();
    if clean.trim().is_empty() {
        return Err(Error::Io(std::io::Error::other("kein Dateiname")));
    }
    let dir = saved_files_dir(ts_tools);
    fs::create_dir_all(&dir)?;
    let p = dir.join(format!("{}.txt", clean.trim()));
    fs::write(&p, block)?;
    Ok(p)
}

/// `.txt` files of `SavedFiles`, sorted.
pub fn list_saved_loose(ts_tools: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(saved_files_dir(ts_tools))
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("txt"))).collect())
        .unwrap_or_default();
    v.sort();
    v
}

// ---------------------------------------------------------------------------------------------------------------
// rolling-stock index (index.csv), pool, grid operations

/// Checks that the chosen index file exists; `Err` carries the message.
pub fn resolve_index(path: &Path) -> std::result::Result<PathBuf, &'static str> {
    if path.is_file() { Ok(path.to_path_buf()) } else { Err(texts::NO_INDEX_FILE) }
}

/// Parses `index.csv` text (`Provider,Product,Path,Name,Yes,Category,Blueprint, N`; the name may contain commas).
pub fn parse_index_csv(text: &str) -> Vec<StockRow> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.trim_end_matches('\r').split(',').collect();
            if f.len() < 8 {
                return None;
            }
            let n = f.len();
            Some(StockRow {
                provider: f[0].trim().to_string(),
                product: f[1].trim().to_string(),
                path: f[2].trim().to_string(),
                name: f[3..n - 4].join(","),
                category: f[n - 3].trim().to_string(),
                blueprint: f[n - 2].trim().to_string(),
            })
        })
        .collect()
}

pub fn load_index(path: &Path) -> Result<Vec<StockRow>> {
    Ok(parse_index_csv(&String::from_utf8_lossy(&fs::read(path)?)))
}

/// The blueprint reference of an index row (`.bin` path becomes the `.xml` blueprint id).
pub fn row_blueprint(r: &StockRow) -> BlueprintRef {
    let p = r.path.replace('/', "\\");
    let id = match p.rsplit_once('.') {
        Some((stem, ext)) if ext.eq_ignore_ascii_case("bin") => format!("{stem}.xml"),
        _ => p,
    };
    BlueprintRef { provider: r.provider.clone(), product: r.product.clone(), id }
}

pub fn row_entry(r: &StockRow) -> SavedEntry {
    SavedEntry { blueprint: row_blueprint(r), flipped: false }
}

/// Grid operations. `sel` = index of the selected row.
pub fn insert_after(grid: &mut Vec<SavedEntry>, sel: Option<usize>, rows: &[SavedEntry]) -> std::result::Result<(), &'static str> {
    if rows.is_empty() {
        return Err(texts::NO_STOCK);
    }
    let at = match sel {
        Some(s) if s < grid.len() => s + 1,
        None if grid.is_empty() => 0,
        _ => return Err(texts::NO_PLACE),
    };
    for (k, r) in rows.iter().enumerate() {
        grid.insert(at + k, r.clone());
    }
    Ok(())
}

/// "Insert multiple times": `times` copies of the rows after the selection.
pub fn insert_multiple(grid: &mut Vec<SavedEntry>, sel: Option<usize>, rows: &[SavedEntry], times: usize) -> std::result::Result<(), &'static str> {
    let all: Vec<SavedEntry> = (0..times).flat_map(|_| rows.iter().cloned()).collect();
    insert_after(grid, sel, &all)
}

pub fn flip_rows(grid: &mut [SavedEntry], sel: &[usize]) {
    for &i in sel {
        if let Some(e) = grid.get_mut(i) {
            e.flipped = !e.flipped;
        }
    }
}

pub fn delete_rows(grid: &mut Vec<SavedEntry>, sel: &[usize]) -> std::result::Result<(), &'static str> {
    if sel.is_empty() {
        return Err(texts::NO_SELECTED_DELETE);
    }
    let mut s: Vec<usize> = sel.to_vec();
    s.sort_unstable();
    s.dedup();
    for i in s.into_iter().rev() {
        if i < grid.len() {
            grid.remove(i);
        }
    }
    Ok(())
}

/// "Generate consist" (INFERRED, see module note): an optional loco first, then `count` wagons picked at random
/// (with repetition) from the pool; each wagon flipped with probability `flip_percent`. `randomness` 0..=10 is the
/// chance (in tenths) that a wagon is drawn anew instead of repeating the one before: 0 = one type, 10 = fully mixed.
pub fn generate_consist(pool: &[StockRow], loco: Option<&StockRow>, count: usize, flip_percent: u32, randomness: u32, rng: &mut Rng) -> Vec<SavedEntry> {
    let mut out = Vec::new();
    if let Some(l) = loco {
        out.push(row_entry(l));
    }
    if pool.is_empty() {
        return out;
    }
    let mut pick = rng.below(pool.len());
    for i in 0..count {
        if i > 0 && rng.below(10) < randomness as usize {
            pick = rng.below(pool.len());
        }
        let mut e = row_entry(&pool[pick]);
        e.flipped = rng.below(100) < flip_percent as usize;
        out.push(e);
    }
    out
}

/// Rows whose blueprint file is not below `Assets` (`.xml` id checked as `.bin`, like the game's compiled files).
pub fn missing_entries(assets: &Path, grid: &[SavedEntry]) -> Vec<String> {
    grid.iter()
        .filter(|e| {
            let b = &e.blueprint;
            let rel = b.id.replace('/', "\\");
            let bin = match rel.rsplit_once('.') {
                Some((s, x)) if x.eq_ignore_ascii_case("xml") => format!("{s}.bin"),
                _ => rel,
            };
            let mut p = assets.join(&b.provider).join(&b.product);
            for part in bin.split('\\') {
                p.push(part);
            }
            !p.is_file()
        })
        .map(|e| e.blueprint.path())
        .collect()
}

/// "Find Available Rolling Stock": every rolling-stock blueprint below `railvehicles` (a `...\<Provider>\<Product>\
/// RailVehicles` folder or a sub folder), optionally only one category (`EngineType` such as "Diesel" or "Freight
/// Wagon"). Provider and product are taken from the path below `assets`.
pub fn find_available(assets: &Path, railvehicles: &Path, category: Option<&str>, serz: &Path, work: &Path) -> Result<Vec<StockRow>> {
    let rel = railvehicles.strip_prefix(assets).map_err(|_| Error::Io(std::io::Error::other("Ordner liegt nicht unter Assets")))?;
    let mut parts = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned());
    let (provider, product) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    let product_dir = assets.join(&provider).join(&product);
    let mut bins = Vec::new();
    collect_bins(railvehicles, &mut bins);
    let mut rows = Vec::new();
    for bin in bins {
        let Ok(xml) = editor::open_document(&bin, serz, work) else { continue };
        let Some((cat, root)) = stock_index::classify(&xml) else { continue };
        if category.is_some_and(|c| !c.eq_ignore_ascii_case(&cat)) {
            continue;
        }
        let stem = bin.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let name = tag_text(&xml, "English").filter(|n| !n.is_empty()).unwrap_or_else(|| format!("{provider} - {stem}"));
        rows.push(StockRow {
            provider: provider.clone(),
            product: product.clone(),
            path: bin.strip_prefix(&product_dir).unwrap_or(&bin).to_string_lossy().replace('/', "\\"),
            name,
            category: cat,
            blueprint: root.to_string(),
        });
    }
    Ok(rows)
}

fn collect_bins(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut v: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    v.sort_by_key(|p| p.to_string_lossy().to_lowercase());
    for p in v {
        if p.is_dir() {
            collect_bins(&p, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bin")) {
            out.push(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bp(p: &str, q: &str, id: &str) -> BlueprintRef {
        BlueprintRef { provider: p.into(), product: q.into(), id: id.into() }
    }

    fn sample() -> SavedConsist {
        SavedConsist {
            id: "5".into(),
            name: "112 + 2x IR & Co".into(),
            key: "k-1".into(),
            entries: vec![
                SavedEntry { blueprint: bp("VirtualRailroads", "vR_BR112", "RailVehicles\\Electric\\BR112\\Engine.xml"), flipped: false },
                SavedEntry { blueprint: bp("TTB", "TTB_IC", "Wagons\\Aimz.xml"), flipped: true },
            ],
        }
    }

    #[test]
    fn roundtrip_through_the_templates() {
        let mut rng = Rng(42);
        let xml = saved_to_xml(&[sample(), sample()], &mut rng);
        assert!(xml.starts_with("<?xml") && xml.contains("<cRecordSet") && xml.trim_end().ends_with("</cRecordSet>"));
        let back = parse_saved(&xml).unwrap();
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].name, "112 + 2x IR & Co");
        assert_eq!(back[0].entries, sample().entries);
        assert_eq!(back[0].key, "k-1");
        assert!(xml.contains("&amp; Co"));
    }

    #[test]
    fn append_inserts_before_record_end_and_rejects_invalid() {
        let mut rng = Rng(7);
        let xml = saved_to_xml(&[sample()], &mut rng);
        let mut c = sample();
        c.name = "Zweiter".into();
        let two = append_saved(Some(&xml), &c, &mut rng).unwrap();
        let list = parse_saved(&two).unwrap();
        assert_eq!(list.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["112 + 2x IR & Co", "Zweiter"]);
        assert!(append_saved(Some("<x/>"), &c, &mut rng).is_none());
        assert_eq!(parse_saved(&append_saved(None, &c, &mut rng).unwrap()).unwrap().len(), 1);
        assert!(parse_saved("<x/>").is_none());
    }

    #[test]
    fn parses_the_game_file_layout() {
        let xml = "<cRecordSet><Record><cConsistTemplate d:id=\"1\"><Name><Localisation-cUserLocalisedString><English d:type=\"cDeltaString\"></English><German d:type=\"cDeltaString\">112 + 7x IR</German><Key d:type=\"cDeltaString\">abc</Key></Localisation-cUserLocalisedString></Name><ConsistEntry><cConsistTemplateEntry d:id=\"2\"><Blueprint><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider d:type=\"cDeltaString\">P</Provider><Product d:type=\"cDeltaString\">Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID d:type=\"cDeltaString\">Wagons\\a.xml</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></Blueprint><Flipped d:type=\"bool\">1</Flipped><Loaded d:type=\"bool\">1</Loaded></cConsistTemplateEntry></ConsistEntry></cConsistTemplate></Record></cRecordSet>";
        let l = parse_saved(xml).unwrap();
        assert_eq!(l[0].name, "112 + 7x IR");
        assert_eq!(l[0].entries, vec![SavedEntry { blueprint: bp("P", "Q", "Wagons\\a.xml"), flipped: true }]);
    }

    fn scenario() -> String {
        let ent = |p: &str, f: &str| format!("<cOwnedEntity><Component><cWagon><Blueprint><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider d:type=\"cDeltaString\">{p}</Provider><Product d:type=\"cDeltaString\">Pr</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID d:type=\"cDeltaString\">W\\a.xml</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></Blueprint><Flipped d:type=\"bool\">{f}</Flipped></cWagon></Component></cOwnedEntity>");
        format!(
            "<r><cConsist d:id=\"1\"><RailVehicles>{}{}</RailVehicles><Driver><cDriver>x</cDriver></Driver></cConsist><cConsist d:id=\"2\"><RailVehicles>{}</RailVehicles><Driver d:nil=\"true\"/></cConsist></r>",
            ent("A", "0"), ent("B", "1"), ent("C", "0")
        )
    }

    #[test]
    fn scenario_consist_to_saved_and_loose() {
        let s = scenario();
        let c = scenario_to_saved(&s, 1, "Mein Zug", &mut Rng(1)).unwrap();
        assert_eq!(c.entries.len(), 2);
        assert!(c.entries[1].flipped && !c.entries[0].flipped);
        assert_eq!(c.entries[0].blueprint.provider, "A");
        assert!(scenario_to_saved(&s, 3, "x", &mut Rng(1)).is_none());
        assert_eq!(is_loose(&s, 1), Some(false));
        assert_eq!(is_loose(&s, 2), Some(true));
        assert!(extract_loose_consist(&s, 1).is_none());
        let loose = extract_loose_consist(&s, 2).unwrap();
        assert!(loose.starts_with("<cConsist d:id=\"2\"") && loose.ends_with("</cConsist>"));
        let added = add_loose_consist(&s, &loose).unwrap();
        assert_eq!(consist_blocks(&added).len(), 3);
        assert!(add_loose_consist(&s, "<x/>").is_none());
    }

    #[test]
    fn index_parse_and_blueprint() {
        let csv = "DTS_NL,Prod,RailVehicles\\Diesel\\X\\a.bin,DTS - A, the one,Yes,Diesel,EngineBlueprint, 1\r\nP,Q,RailVehicles\\W\\w.bin,W,Yes,Freight Wagon,WagonBlueprint, 2";
        let rows = parse_index_csv(csv);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "DTS - A, the one");
        assert_eq!(rows[0].category, "Diesel");
        assert_eq!(row_blueprint(&rows[1]), bp("P", "Q", "RailVehicles\\W\\w.xml"));
    }

    #[test]
    fn grid_operations() {
        let rows = [row_entry(&parse_index_csv("P,Q,a\\w.bin,W,Yes,Freight Wagon,WagonBlueprint, 1")[0])];
        let mut g = Vec::new();
        assert!(insert_after(&mut g, None, &rows).is_ok());
        assert_eq!(insert_after(&mut g, None, &rows), Err(texts::NO_PLACE));
        assert_eq!(insert_after(&mut g, Some(0), &[]), Err(texts::NO_STOCK));
        insert_multiple(&mut g, Some(0), &rows, 3).unwrap();
        assert_eq!(g.len(), 4);
        flip_rows(&mut g, &[1, 9]);
        assert!(g[1].flipped && !g[0].flipped);
        delete_rows(&mut g, &[0, 0, 2]).unwrap();
        assert_eq!(g.len(), 2);
        assert_eq!(delete_rows(&mut g, &[]), Err(texts::NO_SELECTED_DELETE));
    }

    #[test]
    fn generator_counts_and_uses_loco() {
        let pool = parse_index_csv("P,Q,a\\w1.bin,W1,Yes,Freight Wagon,WagonBlueprint, 1\nP,Q,a\\w2.bin,W2,Yes,Freight Wagon,WagonBlueprint, 2");
        let loco = parse_index_csv("P,Q,a\\l.bin,L,Yes,Diesel,EngineBlueprint, 3");
        let g = generate_consist(&pool, Some(&loco[0]), 6, 50, 10, &mut Rng(99));
        assert_eq!(g.len(), 7);
        assert!(g[0].blueprint.id.ends_with("l.xml"));
        assert!(g[1..].iter().all(|e| e.blueprint.id.ends_with("w1.xml") || e.blueprint.id.ends_with("w2.xml")));
        assert_eq!(generate_consist(&[], None, 5, 0, 10, &mut Rng(1)).len(), 0);
        let same = generate_consist(&pool, None, 20, 0, 0, &mut Rng(7));
        assert!(same.iter().all(|e| e.blueprint.path() == same[0].blueprint.path()));
    }

    #[test]
    fn index_choice_messages() {
        let d = std::env::temp_dir().join("ts_cb_idx_test");
        let _ = fs::remove_dir_all(&d);
        assert_eq!(resolve_index(&d.join("none.csv")), Err(texts::NO_INDEX_FILE));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("index.csv"), "x").unwrap();
        assert!(resolve_index(&d.join("index.csv")).is_ok());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn loose_files_roundtrip() {
        let d = std::env::temp_dir().join("ts_cb_loose_test");
        let _ = fs::remove_dir_all(&d);
        let p = save_loose_consist(&d, &scenario(), 2, "a:b").unwrap();
        assert!(p.ends_with("ab.txt"));
        assert_eq!(list_saved_loose(&d).len(), 1);
        assert!(save_loose_consist(&d, &scenario(), 1, "x").is_err());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn missing_entries_checks_bin_files() {
        let d = std::env::temp_dir().join("ts_cb_miss_test");
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("P").join("Q").join("W")).unwrap();
        fs::write(d.join("P").join("Q").join("W").join("a.bin"), "x").unwrap();
        let g = vec![
            SavedEntry { blueprint: bp("P", "Q", "W\\a.xml"), flipped: false },
            SavedEntry { blueprint: bp("P", "Q", "W\\b.xml"), flipped: false },
        ];
        assert_eq!(missing_entries(&d, &g), vec!["P\\Q\\W\\b.xml".to_string()]);
        let _ = fs::remove_dir_all(&d);
    }
}
