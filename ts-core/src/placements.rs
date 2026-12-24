//! Where an object stands in a route: the tile and the position inside it.
//!
//! In the converted XML each placed entity has a `cPosOri` with a `cFarVector2`
//! (`X` and `Z`, each a `cFarCoordinate` with a `RouteCoordinate` = tile index and a
//! `TileCoordinate` = metres inside the tile), followed later by its blueprint reference.
//! A reference takes the position seen last before it.

use quick_xml::events::Event;
use quick_xml::Reader;

use crate::error::Result;
use crate::route::{fix_serz_text, resolve_ref, BlueprintRef};

/// A position in the route.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Position {
    pub tile_x: i32,
    pub tile_z: i32,
    pub x: f32,
    pub z: f32,
}

/// Every non-empty blueprint reference with the position in front of it, if there was one.
pub fn extract_placements(xml: &str) -> Result<Vec<(BlueprintRef, Option<Position>)>> {
    let mut reader = Reader::from_str(xml);
    let mut stack: Vec<String> = Vec::new();
    let mut out = Vec::new();
    let mut pos = Position { tile_x: 0, tile_z: 0, x: 0.0, z: 0.0 };
    let mut last: Option<Position> = None;
    let mut in_abs = false;
    let (mut provider, mut product, mut id) = (String::new(), String::new(), String::new());
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf)? {
            Event::Start(e) => {
                let name = { let ln = e.local_name(); let n: &str = ln.as_ref(); n.to_string() };
                if name == "iBlueprintLibrary-cAbsoluteBlueprintID" {
                    in_abs = true;
                    provider.clear();
                    product.clear();
                    id.clear();
                } else if name == "cFarVector2" {
                    pos = Position { tile_x: 0, tile_z: 0, x: 0.0, z: 0.0 };
                } else if in_abs {
                    match name.as_str() {
                        "Provider" => provider.clear(),
                        "Product" => product.clear(),
                        "BlueprintID" => id.clear(),
                        _ => {}
                    }
                }
                stack.push(name);
            }
            Event::Text(t) => {
                let text = t.into_inner();
                let Some(top) = stack.last() else {
                    buf.clear();
                    continue;
                };
                if in_abs {
                    match top.as_str() {
                        "Provider" => provider.push_str(&fix_serz_text(&text)),
                        "Product" => product.push_str(&fix_serz_text(&text)),
                        "BlueprintID" => id.push_str(&fix_serz_text(&text)),
                        _ => {}
                    }
                } else if top == "Distance" && stack.iter().any(|s| s == "cFarVector2") {
                    let axis_x = stack.iter().rev().find(|s| *s == "X" || *s == "Z").map(|s| s == "X");
                    let in_route = stack.iter().any(|s| s == "RouteCoordinate");
                    let in_tile = stack.iter().any(|s| s == "TileCoordinate");
                    let value = text.trim();
                    match (axis_x, in_route, in_tile) {
                        (Some(true), true, _) => pos.tile_x = value.parse().unwrap_or(0),
                        (Some(false), true, _) => pos.tile_z = value.parse().unwrap_or(0),
                        (Some(true), _, true) => pos.x = value.parse().unwrap_or(0.0),
                        (Some(false), _, true) => pos.z = value.parse().unwrap_or(0.0),
                        _ => {}
                    }
                }
            }
            Event::GeneralRef(r) if in_abs => {
                if let (Some(top), Some(s)) = (stack.last(), resolve_ref(&r)) {
                    match top.as_str() {
                        "Provider" => provider.push_str(&s),
                        "Product" => product.push_str(&s),
                        "BlueprintID" => id.push_str(&s),
                        _ => {}
                    }
                }
            }
            Event::End(e) => {
                let name = { let ln = e.local_name(); let n: &str = ln.as_ref(); n.to_string() };
                stack.pop();
                if name == "cFarVector2" {
                    last = Some(pos);
                } else if name == "iBlueprintLibrary-cAbsoluteBlueprintID" && in_abs {
                    in_abs = false;
                    let id = id.trim();
                    if !id.is_empty() {
                        out.push((
                            BlueprintRef {
                                provider: provider.trim().to_string(),
                                product: product.trim().to_string(),
                                id: id.to_string(),
                            },
                            last.take(),
                        ));
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<r><cDynamicEntity><cPosOri><cFarVector2>
<X><cFarCoordinate><RouteCoordinate><cRouteCoordinate><Distance>-47</Distance></cRouteCoordinate></RouteCoordinate>
<TileCoordinate><cTileCoordinate><Distance>803.939</Distance></cTileCoordinate></TileCoordinate></cFarCoordinate></X>
<Z><cFarCoordinate><RouteCoordinate><cRouteCoordinate><Distance>8</Distance></cRouteCoordinate></RouteCoordinate>
<TileCoordinate><cTileCoordinate><Distance>556.461</Distance></cTileCoordinate></TileCoordinate></cFarCoordinate></Z>
</cFarVector2></cPosOri>
<BlueprintID><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID>
<Provider>GSI</Provider><Product>Scenery</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID>
<BlueprintID>A\b.xml</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></BlueprintID>
<ReskinBlueprintID><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintID></BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></ReskinBlueprintID>
</cDynamicEntity>
<Other><iBlueprintLibrary-cAbsoluteBlueprintID><BlueprintSetID><iBlueprintLibrary-cBlueprintSetID><Provider>P</Provider><Product>Q</Product></iBlueprintLibrary-cBlueprintSetID></BlueprintSetID><BlueprintID>c.xml</BlueprintID></iBlueprintLibrary-cAbsoluteBlueprintID></Other></r>"#;

    #[test]
    fn reads_tile_and_position_and_does_not_reuse_it() {
        let list = extract_placements(XML).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].0.path(), "GSI\\Scenery\\A\\b.xml");
        let p = list[0].1.unwrap();
        assert_eq!((p.tile_x, p.tile_z), (-47, 8));
        assert!((p.x - 803.939).abs() < 1e-3 && (p.z - 556.461).abs() < 1e-3);
        assert!(list[1].1.is_none());
    }
}
