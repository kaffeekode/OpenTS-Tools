//! Extras of the editor's text field: XML colouring and the element tree.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use eframe::egui::{self, text::LayoutJob, RichText};
use ts_core::xml_view::{self, Kind, Node};

use crate::i18n::{tf, tr};
use crate::theme::*;

/// Above this size the text stays one colour: colouring is redone on every change.
const COLOR_LIMIT: usize = 200_000;
/// Children shown per element in the tree.
const CHILD_LIMIT: usize = 500;

pub(crate) fn layouter(ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_width: f32) -> Arc<egui::Galley> {
    let text = buf.as_str();
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let plain = ui.visuals().widgets.inactive.text_color();
    let mut job = LayoutJob::default();
    if text.len() <= COLOR_LIMIT && text.trim_start().starts_with('<') {
        for (range, kind) in xml_view::highlight(text) {
            let color = match kind {
                Kind::Text => TEXT,
                Kind::Tag => ACCENT,
                Kind::Attribute => MUTED,
                Kind::Value => OK,
                Kind::Comment => WARN,
            };
            job.append(&text[range], 0.0, egui::TextFormat::simple(font.clone(), color));
        }
    } else {
        job.append(text, 0.0, egui::TextFormat::simple(font, plain));
    }
    job.wrap.max_width = wrap_width;
    ui.fonts_mut(|f| f.layout_job(job))
}

/// Draws the tree of `text`; returns the clicked element's opening tag as character positions.
pub(crate) fn tree_ui(ui: &mut egui::Ui, text: &str, cache: &mut Option<(u64, Vec<Node>)>) -> Option<(usize, usize)> {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    let key = h.finish();
    if cache.as_ref().is_none_or(|(k, _)| *k != key) {
        *cache = Some((key, xml_view::tree(text)));
    }
    let (_, nodes) = cache.as_ref()?;
    if nodes.is_empty() {
        ui.label(RichText::new(tr("Keine XML-Elemente in diesem Text.")).color(MUTED));
        return None;
    }
    let mut clicked = None;
    level(ui, nodes, &mut clicked);
    clicked.map(|(a, b): (usize, usize)| {
        let start = text[..a].chars().count();
        (start, start + text[a..b].chars().count())
    })
}

fn level(ui: &mut egui::Ui, nodes: &[Node], clicked: &mut Option<(usize, usize)>) {
    for n in nodes.iter().take(CHILD_LIMIT) {
        let label = if n.text.is_empty() { n.name.clone() } else { format!("{}: {}", n.name, n.text) };
        let jump = tr("Klick: im Text anzeigen");
        if n.children.is_empty() {
            if ui.selectable_label(false, RichText::new(label).monospace()).on_hover_text(jump).clicked() {
                *clicked = Some((n.start, n.end));
            }
        } else {
            let id = ui.make_persistent_id(("xml_node", n.start));
            egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false)
                .show_header(ui, |ui| {
                    if ui.selectable_label(false, RichText::new(label).monospace()).on_hover_text(jump).clicked() {
                        *clicked = Some((n.start, n.end));
                    }
                })
                .body(|ui| level(ui, &n.children, clicked));
        }
    }
    if nodes.len() > CHILD_LIMIT {
        ui.label(RichText::new(tf("… {} weitere Elemente", &[&(nodes.len() - CHILD_LIMIT)])).color(MUTED));
    }
}
