//! Reads a route's `RouteProperties.xml` and extracts the file references it makes.

use std::collections::BTreeSet;

use quick_xml::events::Event;
use quick_xml::Reader;

use crate::error::Result;

/// Extensions that identify a referenced file rather than a plain value.
const FILE_EXTENSIONS: &[&str] = &[
    "xml", "bin", "proxyxml", "proxybin", "wav", "tgpcdx", "geopcdx", "ban", "lua", "dat", "txt",
    "csv",
];

/// Returns true if a text value looks like a relative RailWorks file path,
/// e.g. `TimeOfDay\Autumn.xml` or `Kuju\RailSimulator\Foo.bin`.
pub fn looks_like_asset_path(value: &str) -> bool {
    let v = value.trim();
    if v.is_empty() || v.len() > 260 {
        return false;
    }
    if !(v.contains('\\') || v.contains('/')) {
        return false;
    }
    match v.rsplit_once('.') {
        Some((stem, ext)) => {
            !stem.is_empty()
                && FILE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str())
        }
        None => false,
    }
}

/// The route's own asset set: `(Provider, Product)` from its BlueprintSetID,
/// e.g. `("RSC", "HamburgHannover")`. Used to prefer matches from the route's
/// own `Assets\<Provider>\<Product>` folder when a reference is generic.
pub fn blueprint_set(xml: &str) -> Result<Option<(String, String)>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut provider: Option<String> = None;
    let mut product: Option<String> = None;
    let mut current: Option<&'static str> = None;
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf)? {
            Event::Start(e) => {
                current = match e.local_name().as_ref() {
                    "Provider" if provider.is_none() => Some("provider"),
                    "Product" if product.is_none() => Some("product"),
                    _ => None,
                };
            }
            Event::Text(t) => {
                if let Some(which) = current.take() {
                    let text = t.into_inner().trim().to_string();
                    if !text.is_empty() {
                        match which {
                            "provider" => provider = Some(text),
                            _ => product = Some(text),
                        }
                    }
                }
            }
            Event::End(_) => current = None,
            Event::Eof => break,
            _ => {}
        }
        if provider.is_some() && product.is_some() {
            break;
        }
        buf.clear();
    }
    Ok(match (provider, product) {
        (Some(p), Some(q)) => Some((p, q)),
        _ => None,
    })
}

/// One asset reference as RailWorks writes it: an `iBlueprintLibrary-cAbsoluteBlueprintID`
/// with `Provider`, `Product` and `BlueprintID`. The file lives at
/// `Assets\<Provider>\<Product>\<BlueprintID>` (compiled: `.xml` -> `.bin`).
#[derive(Default, Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlueprintRef {
    pub provider: String,
    pub product: String,
    pub id: String,
}

impl BlueprintRef {
    /// Path relative to `Assets`, with backslashes.
    pub fn path(&self) -> String {
        format!("{}\\{}\\{}", self.provider, self.product, self.id.replace('/', "\\"))
    }
}

/// Collects every non-empty `(Provider, Product, BlueprintID)` triple.
/// Entries whose `BlueprintID` is empty are unused slots and are skipped.
/// `serz64` writes every byte >= 0x80 of an ANSI name as U+FF00 + byte
/// (`ß` = 0xDF becomes U+FFDF). Maps those back to the Windows-1252 character.
pub(crate) fn fix_serz_text(text: &str) -> String {
    const CP1252_80_9F: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘',
        '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    text.chars()
        .map(|c| {
            let u = c as u32;
            if (0xFF80..=0xFFFF).contains(&u) {
                let b = (u - 0xFF00) as u8;
                if b < 0xA0 {
                    CP1252_80_9F[(b - 0x80) as usize]
                } else {
                    char::from(b)
                }
            } else {
                c
            }
        })
        .collect()
}

/// A name as it stands in converted XML, readable: entities resolved, then [`fix_serz_text`].
pub(crate) fn serz_value(text: &str) -> String {
    fix_serz_text(&quick_xml::escape::unescape(text).map(|t| t.into_owned()).unwrap_or_else(|_| text.to_string()))
}

/// The text of an entity or character reference (`&apos;`, `&#xDF;`).
pub(crate) fn resolve_ref(r: &quick_xml::events::BytesRef<'_>) -> Option<String> {
    if let Ok(Some(c)) = r.resolve_char_ref() {
        return Some(c.to_string());
    }
    let name: &str = r;
    match name {
        "amp" => Some("&".into()),
        "lt" => Some("<".into()),
        "gt" => Some(">".into()),
        "quot" => Some("\"".into()),
        "apos" => Some("'".into()),
        _ => None,
    }
}

pub fn extract_blueprints(xml: &str) -> Result<Vec<BlueprintRef>> {
    #[derive(Clone, Copy)]
    enum Field {
        Provider,
        Product,
        Id,
    }
    let mut reader = Reader::from_str(xml);

    let mut out = BTreeSet::new();
    let mut in_abs = false;
    let mut provider = String::new();
    let mut product = String::new();
    let mut id = String::new();
    let mut field: Option<Field> = None;
    let mut buf = Vec::new();
    // Text and entity references (`&apos;`) arrive as separate events, so a field is built up piece by piece.
    fn target<'a>(
        f: Field,
        provider: &'a mut String,
        product: &'a mut String,
        id: &'a mut String,
    ) -> &'a mut String {
        match f {
            Field::Provider => provider,
            Field::Product => product,
            Field::Id => id,
        }
    }
    loop {
        match reader.read_event_into(&mut buf)? {
            Event::Start(e) => match e.local_name().as_ref() {
                "iBlueprintLibrary-cAbsoluteBlueprintID" => {
                    in_abs = true;
                    provider.clear();
                    product.clear();
                    id.clear();
                    field = None;
                }
                "Provider" if in_abs => {
                    provider.clear();
                    field = Some(Field::Provider)
                }
                "Product" if in_abs => {
                    product.clear();
                    field = Some(Field::Product)
                }
                "BlueprintID" if in_abs => {
                    id.clear();
                    field = Some(Field::Id)
                }
                _ => field = None,
            },
            Event::Text(t) => {
                if let Some(f) = field {
                    let text = t.into_inner();
                    target(f, &mut provider, &mut product, &mut id).push_str(&fix_serz_text(&text));
                }
            }
            Event::GeneralRef(r) => {
                if let Some(f) = field {
                    if let Some(s) = resolve_ref(&r) {
                        target(f, &mut provider, &mut product, &mut id).push_str(&s);
                    }
                }
            }
            Event::End(e) => {
                if let Some(f) = field.take() {
                    let t = target(f, &mut provider, &mut product, &mut id);
                    *t = t.trim().to_string();
                }
                if in_abs && e.local_name().as_ref() == "iBlueprintLibrary-cAbsoluteBlueprintID" {
                    in_abs = false;
                    if !id.is_empty() {
                        out.insert(BlueprintRef {
                            provider: provider.clone(),
                            product: product.clone(),
                            id: id.clone(),
                        });
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(out.into_iter().collect())
}

/// The distinct reference paths in sorted order, the way the report lists them.
pub fn sorted_paths(blueprints: &[BlueprintRef]) -> Vec<String> {
    let mut paths: Vec<String> = blueprints.iter().map(BlueprintRef::path).collect();
    paths.sort();
    paths.dedup();
    paths
}

/// Splits off references whose Provider or Product is empty. Returns the valid
/// references and the paths of the invalid ones.
pub fn split_invalid(all: Vec<BlueprintRef>) -> (Vec<BlueprintRef>, Vec<String>) {
    let (valid, invalid): (Vec<_>, Vec<_>) = all
        .into_iter()
        .partition(|b| !b.provider.is_empty() && !b.product.is_empty());
    (valid, invalid.iter().map(BlueprintRef::path).collect())
}

/// Extracts every distinct asset-like path from an XML document.
pub fn extract_references(xml: &str) -> Result<Vec<String>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut refs = BTreeSet::new();
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf)? {
            Event::Text(t) => {
                let text = t.into_inner().into_owned();
                if looks_like_asset_path(&text) {
                    refs.insert(text.trim().to_string());
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(refs.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn abs(provider: &str, product: &str, id: &str) -> String {
        format!(
            "<iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><Provider>{provider}</Provider>\
             <Product>{product}</Product></BlueprintSetID><BlueprintID>{id}</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID>"
        )
    }

    #[test]
    fn maps_serz_high_bytes_back_to_the_ansi_character() {
        assert_eq!(fix_serz_text("Oelfa\u{FFDF}_Nr1"), "Oelfaß_Nr1");
        assert_eq!(fix_serz_text("Bachm\u{FFFC}hle"), "Bachmühle");
        assert_eq!(fix_serz_text("plain"), "plain");
    }

    #[test]
    fn keeps_text_around_entity_references() {
        let xml = format!("<r>{}</r>", abs("Kuju", "Rail", r"Joe&apos;s Tower\a&amp;b.xml"));
        let refs = extract_blueprints(&xml).unwrap();
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].id, r"Joe's Tower\a&b.xml");
    }
}
