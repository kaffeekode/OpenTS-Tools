//! UI localisation. The source strings in the code are German and act as the lookup key.
//!
//! Translations live in `locales/<module>.tsv`, one row per string, 8 tab-separated columns in the order of
//! [`ts_core::LANGUAGES`]: German, English, French, Italian, Spanish, Dutch, Polish, Russian.
//! `\n` inside a cell is a line break, a literal backslash is `\\`; `{}` placeholders must appear in every column
//! the same number of times. A missing row or empty cell falls back to the German text.
//!
//! * [`tr`] looks a plain text up.
//! * [`tf`] looks a text with `{}` placeholders up and fills them with the given arguments in order.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

static CURRENT: AtomicUsize = AtomicUsize::new(0);

/// All locale files, embedded.
const FILES: &[&str] = &[
    include_str!("../locales/asset_list_view.tsv"),
    include_str!("../locales/consist_build_view.tsv"),
    include_str!("../locales/editor_view.tsv"),
    include_str!("../locales/graphs_view.tsv"),
    include_str!("../locales/image_viewer.tsv"),
    include_str!("../locales/main.tsv"),
    include_str!("../locales/multi_replace_view.tsv"),
    include_str!("../locales/packaging_view.tsv"),
    include_str!("../locales/physics_view.tsv"),
    include_str!("../locales/qd_view.tsv"),
    include_str!("../locales/route_edit.tsv"),
    include_str!("../locales/route_extra.tsv"),
    include_str!("../locales/route_missing_view.tsv"),
    include_str!("../locales/route_park_view.tsv"),
    include_str!("../locales/route_view.tsv"),
    include_str!("../locales/scenario_details_view.tsv"),
    include_str!("../locales/scenario_editor_consists.tsv"),
    include_str!("../locales/scenario_editor_view.tsv"),
    include_str!("../locales/scenario_grid_view.tsv"),
    include_str!("../locales/scenario_list_view.tsv"),
    include_str!("../locales/scenario_pending.tsv"),
    include_str!("../locales/scenario_replace.tsv"),
    include_str!("../locales/scenario_saves_view.tsv"),
    include_str!("../locales/scenario_sets_view.tsv"),
    include_str!("../locales/scenario_swap_rules.tsv"),
    include_str!("../locales/scenario_vehicle_swap.tsv"),
    include_str!("../locales/scenario_workspace.tsv"),
    include_str!("../locales/small_tools_view.tsv"),
    include_str!("../locales/stock_view.tsv"),
    include_str!("../locales/view.tsv"),
    include_str!("../locales/theme.tsv"),
    include_str!("../locales/train_sets_view.tsv"),
    include_str!("../locales/update_view.tsv"),
    include_str!("../locales/vehicle_store.tsv"),
    include_str!("../locales/weather_pick.tsv"),
];

fn unescape(cell: &str) -> String {
    let mut out = String::with_capacity(cell.len());
    let mut it = cell.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') => out.push('\n'),
                Some('\\') => out.push('\\'),
                Some(o) => {
                    out.push('\\');
                    out.push(o);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Parses one locale file into `(german, [8 texts])` rows; malformed rows are skipped.
pub fn parse(text: &str) -> Vec<(String, Vec<String>)> {
    text.lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let cols: Vec<String> = l.split('\t').map(unescape).collect();
            (cols.len() == 8 && !cols[0].is_empty()).then(|| (cols[0].clone(), cols))
        })
        .collect()
}

fn table() -> &'static HashMap<String, Vec<String>> {
    static T: OnceLock<HashMap<String, Vec<String>>> = OnceLock::new();
    T.get_or_init(|| FILES.iter().flat_map(|f| parse(f)).collect())
}

/// Sets the UI language (a name from [`ts_core::LANGUAGES`]); unknown names keep German.
pub fn set_language(name: &str) {
    let i = ts_core::LANGUAGES.iter().position(|l| *l == name).unwrap_or(0);
    CURRENT.store(i, Ordering::Relaxed);
}

/// Translates `de` into the current UI language (German source text if there is no translation).
pub fn tr(de: &str) -> String {
    let i = CURRENT.load(Ordering::Relaxed);
    if i == 0 {
        return de.to_string();
    }
    match table().get(de).and_then(|r| r.get(i)) {
        Some(t) if !t.is_empty() => t.clone(),
        _ => de.to_string(),
    }
}

/// Translates a text with `{}` placeholders and fills them in order with `args`.
pub fn tf(de: &str, args: &[&dyn std::fmt::Display]) -> String {
    let t = tr(de);
    let mut out = String::with_capacity(t.len() + 16);
    let mut n = 0;
    let mut rest = t.as_str();
    while let Some(p) = rest.find("{}") {
        out.push_str(&rest[..p]);
        if let Some(a) = args.get(n) {
            out.push_str(&a.to_string());
        }
        n += 1;
        rest = &rest[p + 2..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_is_consistent() {
        for f in FILES {
            for line in f.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')) {
                assert_eq!(line.split('\t').count(), 8, "need 8 columns: {line}");
            }
            for (de, cols) in parse(f) {
                let n = de.matches("{}").count();
                for (i, c) in cols.iter().enumerate() {
                    assert!(c.is_empty() || c.matches("{}").count() == n, "placeholder count differs in column {i}: {de}");
                }
            }
        }
    }

    #[test]
    fn placeholders_are_filled() {
        assert_eq!(tf("a {} b {}", &[&1, &"x"]), "a 1 b x");
    }
}
