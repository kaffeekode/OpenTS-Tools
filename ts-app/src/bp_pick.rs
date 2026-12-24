//! Searchable pick list of blueprint paths (`Provider\Product\…\name.xml`) from the asset index, as a small button next
//! to a path field. The field itself stays free text.

use crate::i18n::{tf, tr};
use crate::theme::MUTED;
use eframe::egui::{self, RichText};
use std::cell::RefCell;
use std::path::Path;
use std::sync::{Arc, Weak};
use ts_core::AssetIndex;

/// Which blueprints the list offers.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Kind<'a> {
    Vehicle,
    /// Everything else (scenery, track furniture …), for replacing objects of a route. With the `Assets` folder: the
    /// index knows these only in lower case, a pick gets the spelling of its provider and product folders.
    Object(&'a Path),
}

/// `(path, lower case path)` per blueprint.
type List = Arc<Vec<(String, String)>>;

#[derive(Default)]
struct Search {
    query: String,
    /// The list and query `hits` belong to.
    made_for: Option<(egui::Id, usize, String)>,
    hits: Vec<usize>,
}

thread_local! {
    static LISTS: RefCell<Vec<(Weak<AssetIndex>, bool, List)>> = const { RefCell::new(Vec::new()) };
    static SEARCH: RefCell<Search> = RefCell::new(Search::default());
}

/// The blueprint path a file of the index is referred to by (`.bin` is the compiled `.xml`).
fn reference(file: &str) -> Option<String> {
    let (stem, ext) = file.rsplit_once('.')?;
    match ext.to_ascii_lowercase().as_str() {
        "xml" => Some(file.to_string()),
        "bin" => Some(format!("{stem}.xml")),
        "proxybin" => Some(format!("{stem}.proxyxml")),
        _ => None,
    }
}

/// The references of `files` below a `Provider\Product` folder, each once, sorted.
fn references<'a>(files: impl Iterator<Item = &'a str>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = files
        .filter(|f| f.splitn(3, '\\').count() == 3)
        .filter_map(reference)
        .map(|p| {
            let lower = p.to_lowercase();
            (p, lower)
        })
        .collect();
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out.dedup_by(|a, b| a.1 == b.1);
    out
}

fn list(index: &Arc<AssetIndex>, kind: Kind) -> List {
    let vehicles = matches!(kind, Kind::Vehicle);
    LISTS.with_borrow_mut(|lists| {
        lists.retain(|(i, _, _)| i.strong_count() > 0);
        if let Some((_, _, l)) = lists.iter().find(|(i, k, _)| *k == vehicles && std::ptr::eq(i.as_ptr(), Arc::as_ptr(index))) {
            return l.clone();
        }
        let built = Arc::new(match kind {
            Kind::Vehicle => references(index.vehicle_paths()),
            Kind::Object(_) => references(index.keys_under("").into_iter().filter(|k| (k.ends_with(".bin") || k.ends_with(".proxybin")) && !k.contains("\\railvehicles\\"))),
        });
        lists.push((Arc::downgrade(index), vehicles, built.clone()));
        built
    })
}

/// Whether the lower case path contains every word of the (lower case) query.
fn matches(path: &str, query: &str) -> bool {
    query.split_whitespace().all(|w| path.contains(w))
}

/// The button with its list; true when a path was put into `text`.
pub(crate) fn button(ui: &mut egui::Ui, index: Option<&Arc<AssetIndex>>, kind: Kind, enabled: bool, text: &mut String) -> bool {
    let r = ui
        .add_enabled(enabled && index.is_some(), egui::Button::new("🔍"))
        .on_hover_text(tr("Aus dem Asset-Index wählen"))
        .on_disabled_hover_text(tr("Asset-Index noch nicht geladen"));
    let Some(index) = index else { return false };
    let opened = r.clicked();
    let mut picked = false;
    egui::Popup::from_toggle_button_response(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.set_width(520.0);
        let all = list(index, kind);
        SEARCH.with_borrow_mut(|s| {
            let field = ui.add(egui::TextEdit::singleline(&mut s.query).hint_text(tr("Suchen …")).desired_width(f32::INFINITY));
            if opened {
                field.request_focus();
            }
            let key = (r.id, Arc::as_ptr(&all) as usize, s.query.to_lowercase());
            if s.made_for.as_ref() != Some(&key) {
                s.hits = (0..all.len()).filter(|&i| matches(&all[i].1, &key.2)).collect();
                s.made_for = Some(key);
            }
            ui.label(RichText::new(tf("{} Treffer", &[&s.hits.len()])).color(MUTED).size(12.0));
            let row = ui.spacing().interact_size.y;
            egui::ScrollArea::vertical().id_salt("bp_pick").max_height(280.0).auto_shrink([false, false]).show_rows(ui, row, s.hits.len(), |ui, range| {
                for &i in &s.hits[range] {
                    let path = &all[i].0;
                    if ui.add(egui::Button::selectable(false, RichText::new(path).size(12.5)).truncate()).on_hover_text(path).clicked() {
                        *text = match kind {
                            Kind::Vehicle => path.clone(),
                            Kind::Object(assets) => ts_core::trackswap::blueprint_from_key(assets, &path.to_ascii_lowercase()).map_or_else(|| path.clone(), |b| b.path()),
                        };
                        picked = true;
                        ui.close();
                    }
                }
            });
        });
    });
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_files_become_blueprint_references() {
        let files = [r"P\Q\RailVehicles\b.bin", r"P\Q\RailVehicles\B.xml", r"P\Q\a.proxybin", r"P\Q\a.GeoPcDx", r"P\x.bin"];
        let got: Vec<String> = references(files.into_iter()).into_iter().map(|p| p.0).collect();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0], r"P\Q\a.proxyxml");
        assert!(got[1].eq_ignore_ascii_case(r"P\Q\RailVehicles\b.xml"));
    }

    #[test]
    fn every_word_has_to_be_in_the_path() {
        assert!(matches(r"ap\class66\railvehicles\ews.xml", "ews class66"));
        assert!(matches("x", ""));
        assert!(!matches(r"ap\class66\x.xml", "ews"));
    }
}
