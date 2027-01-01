//! Provider/Product overview: which content packs a route uses and how many
//! of their blueprints are missing.

use std::collections::{BTreeMap, BTreeSet};

use crate::route::BlueprintRef;

/// One `Provider\Product` and its use in a route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderUse {
    pub provider: String,
    pub product: String,
    /// Distinct blueprints used from this product.
    pub used: usize,
    /// Of those, how many are not installed.
    pub missing: usize,
}

/// Groups `blueprints` by Provider and Product. `missing` holds the paths from
/// [`crate::missing_blueprints`]. Sorted by provider, then product (case-insensitive).
pub fn provider_summary(blueprints: &[BlueprintRef], missing: &[String]) -> Vec<ProviderUse> {
    let missing: BTreeSet<&str> = missing.iter().map(String::as_str).collect();
    let mut groups: BTreeMap<(String, String), (BTreeSet<String>, usize)> = BTreeMap::new();
    for b in blueprints {
        let key = (b.provider.to_lowercase(), b.product.to_lowercase());
        let entry = groups.entry(key).or_default();
        let path = b.path();
        if entry.0.insert(path.clone()) && missing.contains(path.as_str()) {
            entry.1 += 1;
        }
    }
    // Keep the spelling of the first reference for display.
    let mut display: BTreeMap<(String, String), (String, String)> = BTreeMap::new();
    for b in blueprints {
        display
            .entry((b.provider.to_lowercase(), b.product.to_lowercase()))
            .or_insert_with(|| (b.provider.clone(), b.product.clone()));
    }
    groups
        .into_iter()
        .map(|(key, (used, missing))| {
            let (provider, product) = display.remove(&key).unwrap_or_default();
            ProviderUse { provider, product, used: used.len(), missing }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bp(provider: &str, product: &str, id: &str) -> BlueprintRef {
        BlueprintRef { provider: provider.into(), product: product.into(), id: id.into() }
    }

    #[test]
    fn groups_case_insensitively_and_counts_missing() {
        let list = vec![
            bp("RSC", "Pack", "a.xml"),
            bp("rsc", "pack", "b.xml"),
            bp("RSC", "Pack", "a.xml"),
            bp("DTG", "Other", "c.xml"),
        ];
        let missing = vec![bp("rsc", "pack", "b.xml").path()];
        let out = provider_summary(&list, &missing);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].provider, "DTG");
        assert_eq!((out[0].used, out[0].missing), (1, 0));
        assert_eq!((out[1].used, out[1].missing), (2, 1));
    }
}

/// Adds every `Provider\Product` in `sets` that the `<RBlueprintSetPreLoad>` list of a
/// `RouteProperties.xml` text does not yet contain (case-insensitive), in the
/// preload-entry layout. Returns the new text and the number of added entries.
/// Existing entries stay as they are. Empty provider/product pairs are never added.
pub fn add_missing_preloads(xml: &str, sets: &[(String, String)]) -> (String, usize) {
    const END: &str = "</RBlueprintSetPreLoad>";
    let Some(end) = xml.find(END) else { return (xml.to_string(), 0) };
    let Some(start) = xml.find("<RBlueprintSetPreLoad>") else { return (xml.to_string(), 0) };
    let block = &xml[start..end];
    let have: BTreeSet<(String, String)> = block
        .split("<iBlueprintLibrary-cBlueprintSetID")
        .skip(1)
        .filter_map(|e| {
            let tag = |t: &str| {
                let a = e.find(&format!("<{t} "))?;
                let from = e[a..].find('>')? + a + 1;
                let to = e[from..].find('<')? + from;
                Some(e[from..to].trim().replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&").to_lowercase())
            };
            Some((tag("Provider")?, tag("Product")?))
        })
        .collect();
    // Above every id of the whole file, also when the list is still empty.
    let mut next_id = xml
        .match_indices("d:id=\"")
        .filter_map(|(i, _)| xml[i + 6..].split('"').next()?.parse::<u64>().ok())
        .max()
        .unwrap_or(0);
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let mut add = String::new();
    let mut seen = have;
    let mut n = 0;
    for (p, q) in sets {
        let key = (p.trim().to_lowercase(), q.trim().to_lowercase());
        if key.0.is_empty() || key.1.is_empty() || !seen.insert(key) {
            continue;
        }
        next_id += 2;
        n += 1;
        add.push_str(&format!(
            "\t\t<iBlueprintLibrary-cBlueprintSetID d:id=\"{next_id}\">\n\t\t\t<Provider d:type=\"cDeltaString\">{}</Provider>\n\t\t\t<Product d:type=\"cDeltaString\">{}</Product>\n\t\t</iBlueprintLibrary-cBlueprintSetID>\n",
            esc(p.trim()),
            esc(q.trim())
        ));
    }
    if n == 0 {
        return (xml.to_string(), 0);
    }
    // Insert before the closing tag's indentation.
    let line_start = xml[..end].rfind('\n').map(|i| i + 1).unwrap_or(end);
    let at = if xml[line_start..end].trim().is_empty() { line_start } else { end };
    let mut out = String::with_capacity(xml.len() + add.len());
    out.push_str(&xml[..at]);
    out.push_str(&add);
    out.push_str(&xml[at..]);
    (out, n)
}

#[cfg(test)]
mod preload_tests {
    use super::*;

    #[test]
    fn adds_only_missing_pairs_with_fresh_ids() {
        let xml = "<a>\n\t<RBlueprintSetPreLoad>\n\t\t<iBlueprintLibrary-cBlueprintSetID d:id=\"10\">\n\t\t\t<Provider d:type=\"cDeltaString\">Kuju</Provider>\n\t\t\t<Product d:type=\"cDeltaString\">Core</Product>\n\t\t</iBlueprintLibrary-cBlueprintSetID>\n\t</RBlueprintSetPreLoad>\n</a>";
        let sets = vec![("kuju".into(), "CORE".into()), ("New".into(), "Pack".into()), ("New".into(), "pack".into()), ("".into(), "x".into())];
        let (out, n) = add_missing_preloads(xml, &sets);
        assert_eq!(n, 1);
        assert!(out.contains("d:id=\"12\""));
        assert!(out.contains(">New</Provider>"));
        assert_eq!(out.matches("<iBlueprintLibrary-cBlueprintSetID d").count(), 2);
        assert_eq!(add_missing_preloads(&out, &sets).1, 0);
    }
}
