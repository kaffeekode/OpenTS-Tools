//! Route blueprint documents built in code (no text templates).
//!
//! Two document dialects are produced:
//! * the "delta" dialect (`d:type` attributes) of a route blueprint, in three variants (EU, US, advanced) that share
//!   one builder and differ only in their default blueprint references (`delta_route`);
//! * the "editor" dialect (`<Attribute name=..>` trees) of the route / named-marker / series-marker blueprints
//!   (`blue_document`).
//! Placeholders do not exist: every value is a parameter and is escaped by the writer.

use std::fmt::Write as _;

/// Minimal indenting XML writer.
struct Writer {
    out: String,
    depth: usize,
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

impl Writer {
    fn new() -> Self {
        Self { out: String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n"), depth: 0 }
    }

    fn line(&mut self, text: &str) {
        for _ in 0..self.depth {
            self.out.push('\t');
        }
        self.out.push_str(text);
        self.out.push_str("\r\n");
    }

    fn start_tag(tag: &str, attrs: &[(&str, &str)]) -> String {
        let mut s = format!("<{tag}");
        for (k, v) in attrs {
            let _ = write!(s, " {k}=\"{}\"", esc(v));
        }
        s
    }

    fn open(&mut self, tag: &str, attrs: &[(&str, &str)]) {
        let t = Self::start_tag(tag, attrs) + ">";
        self.line(&t);
        self.depth += 1;
    }

    fn close(&mut self, tag: &str) {
        self.depth -= 1;
        self.line(&format!("</{tag}>"));
    }

    fn leaf(&mut self, tag: &str, attrs: &[(&str, &str)], text: &str) {
        let t = format!("{}>{}</{tag}>", Self::start_tag(tag, attrs), esc(text));
        self.line(&t);
    }

    fn empty(&mut self, tag: &str) {
        self.line(&format!("<{tag}/>"));
    }

    /// `body` between `<tag attrs>` and `</tag>`.
    fn wrap(&mut self, tag: &str, attrs: &[(&str, &str)], body: impl FnOnce(&mut Self)) {
        self.open(tag, attrs);
        body(self);
        self.close(tag);
    }
}

/// Absolute blueprint reference: provider, product, blueprint file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BpRef<'a> {
    pub provider: &'a str,
    pub product: &'a str,
    pub id: &'a str,
}

const fn bp<'a>(provider: &'a str, product: &'a str, id: &'a str) -> BpRef<'a> {
    BpRef { provider, product, id }
}

const NONE: BpRef<'static> = bp("", "", "");

// ------------------------------------------------------------------ delta dialect

/// Which default set the route blueprint starts from.
#[derive(Debug, Clone, Copy)]
pub enum RouteVariant<'a> {
    Eu,
    Us,
    /// Provider/product/id for spring, summer, autumn, winter sky, weather and terrain, in that order.
    Advanced(&'a [String; 18]),
}

/// Everything that differs between the variants.
struct Preset<'a> {
    skies: [BpRef<'a>; 4],
    weather: BpRef<'a>,
    terrain: BpRef<'a>,
    /// Fixed Russian display name (the advanced variant carries one) and whether a `Key` element follows.
    russian: &'a str,
    key: bool,
}

const SEASONS: [&str; 4] = ["Spring", "Summer", "Autumn", "Winter"];
const CORE: &str = "RailSimulatorCore";
const DEFAULT_SKIES: [BpRef<'static>; 4] = [
    bp("Kuju", CORE, "TimeOfDay\\Core_Spring.xml"),
    bp("Kuju", CORE, "TimeOfDay\\Core_Summer.xml"),
    bp("Kuju", CORE, "TimeOfDay\\Core_Autumn.xml"),
    bp("Kuju", CORE, "TimeOfDay\\Core_Winter.xml"),
];
const ADVANCED_RUSSIAN: &str = "";

fn preset<'a>(v: RouteVariant<'a>) -> Preset<'a> {
    match v {
        RouteVariant::Eu => Preset {
            skies: DEFAULT_SKIES,
            weather: bp("Kuju", CORE, "Weather\\Default.xml"),
            terrain: bp("Kuju", "RailSimulator", "Environment\\Terrain\\Texturing.xml"),
            russian: "",
            key: true,
        },
        RouteVariant::Us => Preset {
            skies: DEFAULT_SKIES,
            weather: bp("Kuju", "RailSimulatorUS", "Weather\\US Weather 01.xml"),
            terrain: bp("Kuju", "RailSimulatorUS", "Environment\\Terrain\\Texturing.xml"),
            russian: "",
            key: true,
        },
        RouteVariant::Advanced(v) => {
            let r = |i: usize| bp(v[i * 3].trim(), v[i * 3 + 1].trim(), v[i * 3 + 2].trim());
            Preset {
                skies: [r(0), r(1), r(2), r(3)],
                weather: r(4),
                terrain: r(5),
                russian: ADVANCED_RUSSIAN,
                key: false,
            }
        }
    }
}

const D_TYPE: &str = "d:type";
const STRING: (&str, &str) = (D_TYPE, "cDeltaString");

fn delta_string(w: &mut Writer, tag: &str, text: &str) {
    w.leaf(tag, &[STRING], text);
}

fn delta_blueprint(w: &mut Writer, tag: &str, r: &BpRef) {
    w.wrap(tag, &[], |w| {
        w.wrap("iBlueprintLibrary-cAbsoluteBlueprintID", &[], |w| {
            w.wrap("BlueprintSetID", &[], |w| {
                w.wrap("iBlueprintLibrary-cBlueprintSetID", &[], |w| {
                    delta_string(w, "Provider", r.provider);
                    delta_string(w, "Product", r.product);
                });
            });
            delta_string(w, "BlueprintID", r.id);
        });
    });
}

/// `d:alt_encoding` values (little-endian IEEE doubles as hex) that go with the number formats of a route blueprint.
const ALT_LONGITUDE: &str = "B98D06F01648F9BF";
const ALT_LATITUDE: &str = "AF946588636D4B40";
const ALT_ZERO: &str = "0000000000000000";

fn delta_float64(w: &mut Writer, tag: &str, alt: &str, text: &str) {
    w.leaf(tag, &[(D_TYPE, "sFloat64"), ("d:alt_encoding", alt), ("d:precision", "string")], text);
}

/// The route blueprint (`cBlueprintLoader` / `cRouteBlueprint`). `longitude` and `latitude` are written as given.
pub fn delta_route(variant: RouteVariant, name: &str, longitude: &str, latitude: &str) -> String {
    let p = preset(variant);
    let mut w = Writer::new();
    w.wrap("cBlueprintLoader", &[("xmlns:d", "http://www.kuju.com/TnT/2003/Delta"), ("d:version", "1.0")], |w| {
        w.wrap("Blueprint", &[], |w| {
            w.wrap("cRouteBlueprint", &[], |w| {
                w.wrap("DisplayName", &[], |w| {
                    w.wrap("Localisation-cUserLocalisedString", &[], |w| {
                        let langs = [
                            ("English", name),
                            ("French", name),
                            ("Italian", name),
                            ("German", name),
                            ("Spanish", name),
                            ("Dutch", ""),
                            ("Polish", ""),
                            ("Russian", p.russian),
                        ];
                        for (lang, text) in langs {
                            delta_string(w, lang, text);
                        }
                        w.empty("Other");
                        if p.key {
                            delta_string(w, "Key", "");
                        }
                    });
                });
                delta_string(w, "RouteIntroDescriptionFilename", "");
                delta_float64(w, "OriginLongitude", ALT_LONGITUDE, longitude);
                delta_float64(w, "OriginLatitude", ALT_LATITUDE, latitude);
                delta_float64(w, "TimetableTolerance", ALT_ZERO, "0.0000");
                w.wrap("Skies", &[], |w| {
                    w.wrap("cRouteBlueprint-sSkies", &[], |w| {
                        for (season, sky) in SEASONS.iter().zip(&p.skies) {
                            delta_blueprint(w, &format!("{season}SkyBlueprint"), sky);
                        }
                    });
                });
                delta_string(w, "TextureID", "");
                delta_blueprint(w, "WeatherBlueprint", &p.weather);
                delta_blueprint(w, "TerrainBlueprint", &p.terrain);
                delta_blueprint(w, "MapBlueprint", &NONE);
            });
        });
    });
    w.out
}

// ------------------------------------------------------------------ editor dialect

/// The three editor-dialect route blueprints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlueDoc {
    /// Route: origin longitude / latitude.
    Route,
    /// Named GPS marker set: marker file.
    Named,
    /// Series GPS marker set: marker file.
    Series,
}

/// `<Attribute name=..>` around `body`.
fn attribute(w: &mut Writer, name: &str, body: impl FnOnce(&mut Writer)) {
    w.wrap("Attribute", &[("name", name)], body);
}

/// `<ty><Element><Value>body</Value></Element></ty>`.
fn typed(w: &mut Writer, ty: &str, body: impl FnOnce(&mut Writer)) {
    w.wrap(ty, &[], |w| w.wrap("Element", &[], |w| w.wrap("Value", &[], body)));
}

fn scalar(w: &mut Writer, ty: &str, text: &str) {
    w.wrap(ty, &[], |w| w.wrap("Element", &[], |w| w.leaf("Value", &[], text)));
}

fn string_attr(w: &mut Writer, name: &str, text: &str) {
    attribute(w, name, |w| scalar(w, "cDeltaString", text));
}

fn int_attr(w: &mut Writer, name: &str, v: i32) {
    attribute(w, name, |w| scalar(w, "sInt32", &v.to_string()));
}

/// Float with its editor tool data (`mUnits` empty, `mTypedIn` = what was typed).
fn float_attr(w: &mut Writer, name: &str, ty: &str, typed_in: &str, value: &str) {
    attribute(w, name, |w| {
        w.wrap(ty, &[], |w| {
            w.wrap("Element", &[], |w| {
                w.wrap("ToolData", &[], |w| {
                    w.wrap("Tool", &[("name", "tool_cWinToolFloatDatum")], |w| {
                        typed(w, "cWinToolFloatDatum", |w| {
                            string_attr_8(w, "mUnits", "");
                            string_attr_8(w, "mTypedIn", typed_in);
                        });
                    });
                });
                w.leaf("Value", &[], value);
            });
        });
    });
}

fn string_attr_8(w: &mut Writer, name: &str, text: &str) {
    attribute(w, name, |w| scalar(w, "cFxString8", text));
}

fn blue_blueprint(w: &mut Writer, name: &str, r: &BpRef) {
    attribute(w, name, |w| {
        typed(w, "iBlueprintLibrary-cAbsoluteBlueprintID", |w| {
            attribute(w, "BlueprintSetID", |w| {
                typed(w, "iBlueprintLibrary-cBlueprintSetID", |w| {
                    string_attr(w, "Provider", r.provider);
                    string_attr(w, "Product", r.product);
                });
            });
            string_attr(w, "BlueprintID", r.id);
        });
    });
}

fn csv_attr(w: &mut Writer, name: &str, file: &str) {
    attribute(w, name, |w| typed(w, "cCSVContainer", |w| string_attr(w, "CsvFile", file)));
}

fn display_name(w: &mut Writer, text: &str) {
    attribute(w, "DisplayName", |w| {
        typed(w, "Localisation-cUserLocalisedString", |w| {
            for lang in ["English", "French", "Italian", "German", "Spanish"] {
                string_attr(w, lang, text);
            }
            attribute(w, "Other", |w| {
                w.wrap("__Indexed__Localisation-cUserLocalisedString-cOtherStringLangPair", &[], |w| {
                    w.wrap("Element", &[], |w| w.empty("Value"));
                });
            });
        });
    });
}

const BLUE_SKY: BpRef<'static> = bp("Kuju", CORE, "TimeOfDay\\Default.xml");
const BLUE_FLAG: BpRef<'static> = bp("Kuju", "RailSimulator", "RouteMarkers\\flag.xml");

/// Builds one editor-dialect route blueprint. `x` is the longitude for `Route` and the marker file name
/// for `Named` / `Series`; `y` is the latitude (`Route` only).
pub fn blue_document(kind: BlueDoc, name: &str, x: &str, y: &str) -> String {
    let root = match kind {
        BlueDoc::Route => "cRouteBlueprint",
        BlueDoc::Named | BlueDoc::Series => "cGPSMarkerSetBlueprint",
    };
    let marker = format!("RouteMarkers\\{x}");
    let mut w = Writer::new();
    typed(&mut w, root, |w| {
        display_name(w, name);
        match kind {
            BlueDoc::Route => {
                string_attr(w, "RouteIntroDescriptionFilename", "");
                float_attr(w, "OriginLongitude", "sFloat64", &format!("{x}0"), x);
                float_attr(w, "OriginLatitude", "sFloat64", y, y);
                float_attr(w, "TimetableTolerance", "sFloat64", "0", "0");
                attribute(w, "Skies", |w| {
                    typed(w, "cRouteBlueprint-sSkies", |w| {
                        for season in SEASONS {
                            blue_blueprint(w, &format!("{season}SkyBlueprint"), &BLUE_SKY);
                        }
                    });
                });
                int_attr(w, "MaxGhostTrains", 0);
                float_attr(w, "GhostServiceFrequency", "sFloat32", "0.000000", "0.000000");
                attribute(w, "GhostEntry", |w| {
                    w.wrap("__Indexed__cRouteBlueprint-sGhostConsist", &[], |w| {
                        w.wrap("Element", &[], |w| w.empty("Value"));
                    });
                });
                string_attr(w, "TextureID", "");
                blue_blueprint(w, "WeatherBlueprint", &bp("Kuju", CORE, "Weather\\Default.xml"));
                blue_blueprint(w, "TerrainBlueprint", &bp("Kuju", "RailSimulator", "Environment\\Terrain\\Texturing.xml"));
            }
            BlueDoc::Named | BlueDoc::Series => {
                blue_blueprint(w, "FlagBlueprint", if kind == BlueDoc::Named { &BLUE_FLAG } else { &NONE });
                csv_attr(w, "NamedGPSMarkersFile", if kind == BlueDoc::Named { &marker } else { "" });
                attribute(w, "SeriesColour", |w| {
                    typed(w, "cHcColour", |w| {
                        for channel in ["Red", "Green", "Blue", "Alpha"] {
                            float_attr(w, channel, "sFloat32", "0.000000", "0.000000");
                        }
                    });
                });
                csv_attr(w, "SeriesMarkersFile", if kind == BlueDoc::Series { &marker } else { "" });
            }
        }
    });
    w.out
}

#[cfg(test)]
pub(crate) mod testutil {
    use quick_xml::events::{BytesStart, Event};
    use quick_xml::Reader;

    fn segment(e: &BytesStart) -> (String, String) {
        let tag = e.name().as_ref().to_string();
        let mut attrs: Vec<String> = Vec::new();
        let mut name = None;
        for a in e.attributes() {
            let a = a.unwrap();
            let k = a.key.as_ref().to_string();
            let v = a.normalized_value(quick_xml::XmlVersion::Implicit1_0).unwrap().into_owned();
            if tag == "Attribute" && k == "name" {
                name = Some(v.clone());
            }
            attrs.push(format!("{k}={v}"));
        }
        attrs.sort();
        let seg = match name {
            Some(n) => format!("@{n}"),
            None => tag,
        };
        (seg, attrs.join(" "))
    }

    /// Whitespace-insensitive flattening: one line per element start (`/path{attributes}`) and one per
    /// non-blank text (`/path=text`), in document order. `<a/>` and `<a></a>` give the same lines.
    pub fn flatten(xml: &str) -> Vec<String> {
        let mut r = Reader::from_str(xml);
        let (mut stack, mut out, mut text): (Vec<String>, Vec<String>, String) = (Vec::new(), Vec::new(), String::new());
        let flush = |stack: &Vec<String>, text: &mut String, out: &mut Vec<String>| {
            if !text.trim().is_empty() {
                out.push(format!("/{}={}", stack.join("/"), text.trim()));
            }
            text.clear();
        };
        loop {
            match r.read_event().unwrap() {
                Event::Eof => break,
                Event::Start(e) | Event::Empty(e) => {
                    flush(&stack, &mut text, &mut out);
                    let (seg, attrs) = segment(&e);
                    stack.push(seg);
                    out.push(format!("/{}{{{attrs}}}", stack.join("/")));
                    // An empty element closes at once; a start element is popped by its End event.
                    if r.buffer_position() > 0 && xml.as_bytes()[r.buffer_position() as usize - 2] == b'/' {
                        stack.pop();
                    }
                }
                Event::End(_) => {
                    flush(&stack, &mut text, &mut out);
                    stack.pop();
                }
                Event::Text(t) => text.push_str(&t.into_inner()),
                Event::GeneralRef(g) => {
                    let n = g.into_inner();
                    text.push_str(match &*n {
                        "amp" => "&",
                        "lt" => "<",
                        "gt" => ">",
                        "quot" => "\"",
                        "apos" => "'",
                        other => panic!("entity {other}"),
                    });
                }
                _ => {}
            }
        }
        out
    }
}


#[cfg(test)]
mod tests {
    use super::testutil::flatten;
    use super::*;

    /// Text values of every element whose path ends with `suffix`.
    fn texts(lines: &[String], suffix: &str) -> Vec<String> {
        let tail = format!("{suffix}=");
        lines.iter().filter_map(|l| l.find(&tail).filter(|&i| l[..i].ends_with('/') || i == 0 || l[..i].ends_with('@')).map(|i| l[i + tail.len()..].to_string())).collect()
    }
    fn one(lines: &[String], suffix: &str) -> String {
        let v = texts(lines, suffix);
        assert_eq!(v.len(), 1, "{suffix}: {v:?}");
        v[0].clone()
    }
    const LOC: &str = "DisplayName/Localisation-cUserLocalisedString";
    const BP: &str = "iBlueprintLibrary-cAbsoluteBlueprintID";

    #[test]
    fn eu_route_has_the_core_defaults() {
        let l = flatten(&delta_route(RouteVariant::Eu, "A & B <c>", "5.5", "50.1"));
        for lang in ["English", "French", "Italian", "German", "Spanish"] {
            assert_eq!(one(&l, &format!("{LOC}/{lang}")), "A & B <c>");
        }
        assert!(texts(&l, &format!("{LOC}/Dutch")).is_empty());
        assert!(l.iter().any(|x| x.ends_with("/Key{d:type=cDeltaString}")));
        assert_eq!(one(&l, "cRouteBlueprint/OriginLongitude"), "5.5");
        assert_eq!(one(&l, "cRouteBlueprint/OriginLatitude"), "50.1");
        assert_eq!(one(&l, "cRouteBlueprint/TimetableTolerance"), "0.0000");
        assert!(l.iter().any(|x| x.ends_with("/OriginLongitude{d:alt_encoding=B98D06F01648F9BF d:precision=string d:type=sFloat64}")));
        assert_eq!(one(&l, &format!("SpringSkyBlueprint/{BP}/BlueprintID")), "TimeOfDay\\Core_Spring.xml");
        assert_eq!(one(&l, &format!("WinterSkyBlueprint/{BP}/BlueprintID")), "TimeOfDay\\Core_Winter.xml");
        assert_eq!(one(&l, &format!("WeatherBlueprint/{BP}/BlueprintID")), "Weather\\Default.xml");
        assert_eq!(one(&l, &format!("TerrainBlueprint/{BP}/BlueprintID")), "Environment\\Terrain\\Texturing.xml");
        assert_eq!(texts(&l, "TerrainBlueprint/iBlueprintLibrary-cAbsoluteBlueprintID/BlueprintSetID/iBlueprintLibrary-cBlueprintSetID/Product"), ["RailSimulator"]);
        assert!(texts(&l, &format!("MapBlueprint/{BP}/BlueprintID")).is_empty());
        assert!(l.iter().any(|x| x.ends_with("/MapBlueprint/iBlueprintLibrary-cAbsoluteBlueprintID/BlueprintID{d:type=cDeltaString}")));
    }

    #[test]
    fn us_route_differs_in_weather_and_terrain_only() {
        let eu = flatten(&delta_route(RouteVariant::Eu, "R", "1", "2"));
        let us = flatten(&delta_route(RouteVariant::Us, "R", "1", "2"));
        assert_ne!(eu, us);
        assert_eq!(eu.len(), us.len());
        assert_eq!(one(&us, &format!("WeatherBlueprint/{BP}/BlueprintID")), "Weather\\US Weather 01.xml");
        let product = "iBlueprintLibrary-cBlueprintSetID/Product";
        assert_eq!(texts(&us, &format!("WeatherBlueprint/{BP}/BlueprintSetID/{product}")), ["RailSimulatorUS"]);
        assert_eq!(texts(&us, &format!("TerrainBlueprint/{BP}/BlueprintSetID/{product}")), ["RailSimulatorUS"]);
        assert_eq!(one(&us, &format!("SummerSkyBlueprint/{BP}/BlueprintID")), "TimeOfDay\\Core_Summer.xml");
    }

    #[test]
    fn advanced_route_takes_the_eighteen_values() {
        let vals: [String; 18] = std::array::from_fn(|i| format!(" v{i}&"));
        let l = flatten(&delta_route(RouteVariant::Advanced(&vals), "N", "1", "2"));
        let set = "BlueprintSetID/iBlueprintLibrary-cBlueprintSetID";
        for (i, parent) in ["SpringSkyBlueprint", "SummerSkyBlueprint", "AutumnSkyBlueprint", "WinterSkyBlueprint", "WeatherBlueprint", "TerrainBlueprint"].iter().enumerate() {
            assert_eq!(one(&l, &format!("{parent}/{BP}/{set}/Provider")), format!("v{}&", i * 3));
            assert_eq!(one(&l, &format!("{parent}/{BP}/{set}/Product")), format!("v{}&", i * 3 + 1));
            assert_eq!(one(&l, &format!("{parent}/{BP}/BlueprintID")), format!("v{}&", i * 3 + 2));
        }
        assert!(texts(&l, &format!("{LOC}/Russian")).iter().all(|t| t.is_empty()));
        assert!(!l.iter().any(|x| x.contains("/Key{")));
    }

    #[test]
    fn writer_output_is_well_formed_and_escaped() {
        let xml = delta_route(RouteVariant::Eu, "a\"b", "1", "2");
        assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"utf-8\"?>"));
        assert_eq!(one(&flatten(&xml), &format!("{LOC}/English")), "a\"b");
    }

    #[test]
    fn blue_route_values() {
        let l = flatten(&blue_document(BlueDoc::Route, "A & B", "13.4", "52.5"));
        assert!(l[0].starts_with("/cRouteBlueprint{"));
        assert_eq!(one(&l, "@DisplayName/Localisation-cUserLocalisedString/Element/Value/@German/cDeltaString/Element/Value"), "A & B");
        assert_eq!(one(&l, "@OriginLongitude/sFloat64/Element/Value"), "13.4");
        assert_eq!(one(&l, "@OriginLongitude/sFloat64/Element/ToolData/Tool/cWinToolFloatDatum/Element/Value/@mTypedIn/cFxString8/Element/Value"), "13.40");
        assert_eq!(one(&l, "@OriginLatitude/sFloat64/Element/Value"), "52.5");
        assert_eq!(one(&l, "@MaxGhostTrains/sInt32/Element/Value"), "0");
        assert_eq!(one(&l, "@GhostServiceFrequency/sFloat32/Element/Value"), "0.000000");
        let id = "iBlueprintLibrary-cAbsoluteBlueprintID/Element/Value/@BlueprintID/cDeltaString/Element/Value";
        assert_eq!(one(&l, &format!("@WeatherBlueprint/{id}")), "Weather\\Default.xml");
        assert_eq!(one(&l, &format!("@TerrainBlueprint/{id}")), "Environment\\Terrain\\Texturing.xml");
        assert_eq!(texts(&l, &format!("cRouteBlueprint-sSkies/Element/Value/@AutumnSkyBlueprint/{id}")), ["TimeOfDay\\Default.xml"]);
    }

    #[test]
    fn blue_marker_sets() {
        let csv = "cCSVContainer/Element/Value/@CsvFile/cDeltaString/Element/Value";
        let named = flatten(&blue_document(BlueDoc::Named, "Nm", "m.dcsv", ""));
        assert!(named[0].starts_with("/cGPSMarkerSetBlueprint{"));
        assert_eq!(one(&named, &format!("@NamedGPSMarkersFile/{csv}")), "RouteMarkers\\m.dcsv");
        assert!(texts(&named, &format!("@SeriesMarkersFile/{csv}")).is_empty());
        let flag = "iBlueprintLibrary-cAbsoluteBlueprintID/Element/Value/@BlueprintID/cDeltaString/Element/Value";
        assert_eq!(one(&named, &format!("@FlagBlueprint/{flag}")), "RouteMarkers\\flag.xml");
        let series = flatten(&blue_document(BlueDoc::Series, "Se", "s.dcsv", ""));
        assert_eq!(one(&series, &format!("@SeriesMarkersFile/{csv}")), "RouteMarkers\\s.dcsv");
        assert!(texts(&series, &format!("@NamedGPSMarkersFile/{csv}")).is_empty());
        assert!(texts(&series, &format!("@FlagBlueprint/{flag}")).is_empty());
        for ch in ["Red", "Green", "Blue", "Alpha"] {
            assert_eq!(one(&series, &format!("@SeriesColour/cHcColour/Element/Value/@{ch}/sFloat32/Element/Value")), "0.000000");
        }
    }
}
