//! Own generators for the small RailWorks XML / HTML / Lua skeletons the tools write.
//!
//! Everything here is built from the game's serz XML format (checked against converted game files such as
//! `Content\ConsistTemplates.bin` and route blueprints): `cRecordSet`/`cConsistTemplate`, `iBlueprintLibrary-cBlueprintSetID`,
//! `Localisation-cUserLocalisedString`, `cBrowseFiltering`, `cControlContainerBlueprint-cControlValue`, `cGPSMarkerSetBlueprint`.
//! Text arguments are expected to be XML-ready already (escaped by the caller), as the old text templates took them.
//! Line breaks are CRLF like the game's own files unless a function takes an `eol` argument.

const EOL: &str = "\r\n";
const NS: &str = "http://www.kuju.com/TnT/2003/Delta";

/// Appends `text` indented by `depth` tabs plus a line break.
fn put(out: &mut String, depth: usize, text: &str) {
    for _ in 0..depth {
        out.push('\t');
    }
    out.push_str(text);
    out.push_str(EOL);
}

/// `<tag d:type="cDeltaString">value</tag>`
fn dstr(tag: &str, value: &str) -> String {
    format!("<{tag} d:type=\"cDeltaString\">{value}</{tag}>")
}

/// `sFloat32` element; `d:alt_encoding` is the little-endian hex of the value as a double (what serz64 writes).
fn float32(tag: &str, v: f64) -> String {
    let hex: String = v.to_bits().to_le_bytes().iter().map(|b| format!("{b:02X}")).collect();
    format!("<{tag} d:type=\"sFloat32\" d:alt_encoding=\"{hex}\" d:precision=\"string\">{v:.4}</{tag}>")
}

/// `Localisation-cUserLocalisedString` with one text in the five filled languages (English, French, Italian, German,
/// Spanish), empty Dutch/Polish/Russian and an optional `Key`.
fn localised(out: &mut String, depth: usize, text: &str, key: Option<&str>) {
    put(out, depth, "<Localisation-cUserLocalisedString>");
    for lang in ["English", "French", "Italian", "German", "Spanish"] {
        put(out, depth + 1, &dstr(lang, text));
    }
    for lang in ["Dutch", "Polish", "Russian"] {
        put(out, depth + 1, &dstr(lang, ""));
    }
    put(out, depth + 1, "<Other/>");
    if let Some(k) = key {
        put(out, depth + 1, &dstr("Key", k));
    }
    put(out, depth, "</Localisation-cUserLocalisedString>");
}

/// `iBlueprintLibrary-cBlueprintSetID` body (Provider + Product) wrapped in its tag with the given attributes text.
fn set_id(out: &mut String, depth: usize, attrs: &str, provider: &str, product: &str) {
    put(out, depth, &format!("<iBlueprintLibrary-cBlueprintSetID{attrs}>"));
    put(out, depth + 1, &dstr("Provider", provider));
    put(out, depth + 1, &dstr("Product", product));
    put(out, depth, "</iBlueprintLibrary-cBlueprintSetID>");
}

/// `iBlueprintLibrary-cAbsoluteBlueprintID` (set id + blueprint id).
fn absolute_id(out: &mut String, depth: usize, provider: &str, product: &str, blueprint_id: &str) {
    put(out, depth, "<iBlueprintLibrary-cAbsoluteBlueprintID>");
    put(out, depth + 1, "<BlueprintSetID>");
    set_id(out, depth + 2, "", provider, product);
    put(out, depth + 1, "</BlueprintSetID>");
    put(out, depth + 1, &dstr("BlueprintID", blueprint_id));
    put(out, depth, "</iBlueprintLibrary-cAbsoluteBlueprintID>");
}

// ---------------------------------------------------------------------------------------------------------------------
// ConsistTemplates.bin
// ---------------------------------------------------------------------------------------------------------------------

/// Start of a `ConsistTemplates` document: XML declaration, `cRecordSet` with `file_id`, opening `Record`.
pub fn consist_header(file_id: &str) -> String {
    let mut s = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>");
    s.push_str(EOL);
    put(&mut s, 0, &format!("<cRecordSet xmlns:d=\"{NS}\" d:version=\"1.0\" d:id=\"{file_id}\">"));
    put(&mut s, 1, "<Record>");
    s
}

/// End of a `ConsistTemplates` document (closes what [`consist_header`] opened).
pub fn consist_footer() -> String {
    format!("\t</Record>{EOL}</cRecordSet>")
}

/// Start of one `cConsistTemplate` up to the opening `ConsistEntry`: id, localised name (same text in five languages)
/// and the GUID `key`.
pub fn consist_name(id: &str, name: &str, key: &str) -> String {
    let mut s = String::new();
    put(&mut s, 2, &format!("<cConsistTemplate d:id=\"{id}\">"));
    put(&mut s, 3, "<Name>");
    localised(&mut s, 4, name, Some(key));
    put(&mut s, 3, "</Name>");
    put(&mut s, 3, "<ConsistEntry>");
    s
}

/// One `cConsistTemplateEntry` (a vehicle of the consist).
pub fn consist_entry(id: &str, provider: &str, product: &str, blueprint_id: &str, flipped: bool, loaded: Option<bool>) -> String {
    let mut s = String::new();
    put(&mut s, 4, &format!("<cConsistTemplateEntry d:id=\"{id}\">"));
    put(&mut s, 5, "<Blueprint>");
    absolute_id(&mut s, 6, provider, product, blueprint_id);
    put(&mut s, 5, "</Blueprint>");
    put(&mut s, 5, &format!("<Flipped d:type=\"bool\">{}</Flipped>", u8::from(flipped)));
    if let Some(loaded) = loaded {
        put(&mut s, 5, &format!("<Loaded d:type=\"bool\">{}</Loaded>", u8::from(loaded)));
    }
    put(&mut s, 4, "</cConsistTemplateEntry>");
    s
}

/// Closes the `ConsistEntry` and `cConsistTemplate` opened by [`consist_name`].
pub fn consist_close() -> String {
    format!("\t\t\t</ConsistEntry>{EOL}\t\t</cConsistTemplate>{EOL}")
}

// ---------------------------------------------------------------------------------------------------------------------
// RouteProperties.xml: preload provider/product entry
// ---------------------------------------------------------------------------------------------------------------------

/// One `iBlueprintLibrary-cBlueprintSetID` entry of an `RBlueprintSetPreLoad` list.
pub fn provider_entry(id: &str, provider: &str, product: &str) -> String {
    let mut s = String::new();
    set_id(&mut s, 2, &format!(" d:id=\"{id}\""), provider, product);
    s
}

// ---------------------------------------------------------------------------------------------------------------------
// Route description (HTML)
// ---------------------------------------------------------------------------------------------------------------------

/// Route description page: white Arial text on black. `title` is the large bold heading; `subtitle` (bold) and the
/// `lines` follow as paragraphs, empty ones are left out. Text is HTML-ready (escaped by the caller).
pub fn description_html(title: &str, subtitle: &str, lines: [&str; 3]) -> String {
    let mut s = String::new();
    s.push_str("<html>\n<body bgcolor=\"#000000\">\n<table><tr><td>\n");
    s.push_str(&format!("<font face=\"Arial\" size=\"5\" color=\"#FFFFFF\"><b>{title}</b></font>\n"));
    s.push_str("<font face=\"Arial\" size=\"3\" color=\"#FFFFFF\">\n");
    if !subtitle.trim().is_empty() {
        s.push_str(&format!("<p></p><b>{subtitle}</b>\n"));
    }
    for l in lines.iter().filter(|l| !l.trim().is_empty()) {
        s.push_str(&format!("<p></p>{l}\n"));
    }
    s.push_str("<p></p>\n</font>\n</td></tr></table>\n</body>\n</html>\n");
    s
}

// ---------------------------------------------------------------------------------------------------------------------
// Route blueprint: BrowseFiltering
// ---------------------------------------------------------------------------------------------------------------------

/// Filter flags of `cBrowseFiltering`, in the game's order: region, era, landscape.
const BROWSE_FLAGS: [&str; 13] = [
    "Africa", "Asia", "Australia", "Europe", "NorthAmerica", "SouthAmerica", "Modern", "Historic", "Heritage", "Mountains", "Plains",
    "Countryside", "Urban",
];

/// `BrowseFiltering` block (every flag `eFalse`) followed by an empty `BrowseImageTextureID`, indented for the first
/// children of `cRouteBlueprint`, lines separated by `eol`, no trailing line break.
pub fn browse_filtering(eol: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut add = |depth: usize, text: String| lines.push(format!("{}{}", "\t".repeat(depth), text));
    add(3, "<BrowseFiltering>".into());
    add(4, "<cBrowseFiltering>".into());
    for f in BROWSE_FLAGS {
        add(5, dstr(f, "eFalse"));
    }
    add(5, "<CustomTag/>".into());
    add(5, "<CountryCode/>".into());
    add(4, "</cBrowseFiltering>".into());
    add(3, "</BrowseFiltering>".into());
    add(3, dstr("BrowseImageTextureID", ""));
    lines.join(eol)
}

// ---------------------------------------------------------------------------------------------------------------------
// Route markers: cGPSMarkerSetBlueprint
// ---------------------------------------------------------------------------------------------------------------------

/// `cGPSMarkerSetBlueprint` document: display name, flag blueprint (`RouteMarkers\flag.xml`), the named-markers csv and
/// series-markers csv references (empty for the unused one) and the series colour `[r, g, b, a]` (0..1).
pub fn marker_set_blueprint(display_name: &str, named_csv: &str, series_csv: &str, colour: [f32; 4]) -> String {
    let mut s = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>");
    s.push_str(EOL);
    put(&mut s, 0, &format!("<cBlueprintLoader xmlns:d=\"{NS}\" d:version=\"1.0\">"));
    put(&mut s, 1, "<Blueprint>");
    put(&mut s, 2, "<cGPSMarkerSetBlueprint>");
    put(&mut s, 3, "<DisplayName>");
    localised(&mut s, 4, display_name, None);
    put(&mut s, 3, "</DisplayName>");
    put(&mut s, 3, "<FlagBlueprint>");
    absolute_id(&mut s, 4, "Kuju", "RailSimulator", "RouteMarkers\\flag.xml");
    put(&mut s, 3, "</FlagBlueprint>");
    let csv = |s: &mut String, tag: &str, file: &str| {
        put(s, 3, &format!("<{tag}>"));
        put(s, 4, "<cCSVContainer>");
        put(s, 5, &dstr("CsvFile", file));
        put(s, 4, "</cCSVContainer>");
        put(s, 3, &format!("</{tag}>"));
    };
    csv(&mut s, "NamedGPSMarkersFile", named_csv);
    put(&mut s, 3, "<SeriesColour>");
    put(&mut s, 4, "<cHcColour>");
    for (tag, v) in ["Red", "Green", "Blue", "Alpha"].iter().zip(colour) {
        put(&mut s, 5, &float32(tag, f64::from(v)));
    }
    put(&mut s, 4, "</cHcColour>");
    put(&mut s, 3, "</SeriesColour>");
    csv(&mut s, "SeriesMarkersFile", series_csv);
    put(&mut s, 2, "</cGPSMarkerSetBlueprint>");
    put(&mut s, 1, "</Blueprint>");
    put(&mut s, 0, "</cBlueprintLoader>");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builders_produce_game_format() {
        let e = consist_entry("9", "P", "Q", "R\\x.xml", true, None);
        assert!(e.contains("<Flipped d:type=\"bool\">1</Flipped>") && e.contains("<BlueprintID d:type=\"cDeltaString\">R\\x.xml</BlueprintID>"));
        assert!(consist_header("42").contains("d:id=\"42\""));
        assert!(provider_entry("5", "A", "B").contains("<iBlueprintLibrary-cBlueprintSetID d:id=\"5\">"));
        assert!(browse_filtering("\n").contains("<Europe d:type=\"cDeltaString\">eFalse</Europe>"));
        assert!(marker_set_blueprint("n", "a.csv", "", [1.0, 0.5, 0.0, 1.0]).contains(">0.5000</Green>"));
        let d = description_html("T", "", ["x", "", ""]);
        assert!(d.contains("<b>T</b>") && d.contains("<p></p>x") && !d.contains("<b></b>"));
    }
}
