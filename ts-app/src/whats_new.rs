//! "What's new": the changelog built into the program, shown once after an update and from the settings.

use super::*;
use crate::i18n::{tf, tr};
use crate::theme::*;
use crate::vehicle_pictures::{save_setting, setting};
use ts_core::update::Version;

const GERMAN: &str = include_str!("../../CHANGELOG.de.md");
const ENGLISH: &str = include_str!("../../CHANGELOG.md");
const ALL_RELEASES: &str = "https://github.com/kaffeekode/OpenTS-Tools/releases";
const SEEN: &str = "seen_version";

/// One version of the changelog: its number and its lines (headings start with `###`, entries with `-`).
pub(crate) struct Section {
    version: String,
    lines: Vec<String>,
}

/// The sections of a changelog, newest first as written.
fn parse(text: &str) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(v) = line.strip_prefix("## ") {
            out.push(Section { version: v.trim().to_string(), lines: Vec::new() });
        } else if let Some(s) = out.last_mut() {
            s.lines.push(line.to_string());
        }
    }
    out
}

/// What to show after a start: the sections newer than the one seen last. Without a note of that, a program that was
/// used before (`used`) gets the newest section; a new installation gets nothing.
fn unseen(mut all: Vec<Section>, seen: Option<&str>, used: bool) -> Vec<Section> {
    match seen.and_then(Version::parse) {
        Some(seen) => all.retain(|s| Version::parse(&s.version).is_some_and(|v| v > seen)),
        None => all.truncate(usize::from(used)),
    }
    all
}

fn changelog(language: &str) -> Vec<Section> {
    parse(if language == "German" { GERMAN } else { ENGLISH })
}

/// Whether the program has been used here before: it has written one of its files next to itself.
fn used_before() -> bool {
    let dir = std::env::current_exe().ok().and_then(|p| p.parent().map(std::path::Path::to_path_buf)).unwrap_or_default();
    ["view_settings.txt", "update_settings.txt", "vehicle_cache.txt", "blueprint_heads.txt", "weather_list.txt", "vehicle_template.txt"].iter().any(|f| dir.join(f).is_file())
}

impl App {
    /// At start: opens the dialog after an update; a new installation only notes the version.
    pub(crate) fn whats_new_at_start(&mut self) {
        let new = unseen(changelog(&self.language), setting(SEEN).as_deref(), used_before());
        if new.is_empty() {
            self.whats_new_seen();
        } else {
            self.whats_new = Some(new);
        }
    }

    /// From the settings: the whole changelog.
    pub(crate) fn whats_new_open(&mut self) {
        self.whats_new = Some(changelog(&self.language));
    }

    fn whats_new_seen(&mut self) {
        if let Some(newest) = changelog(&self.language).first() {
            if setting(SEEN).as_deref() != Some(newest.version.as_str()) {
                if let Err(e) = save_setting(SEEN, &newest.version) {
                    self.status = e.to_string();
                }
            }
        }
    }

    pub(crate) fn whats_new_dialog(&mut self, ctx: &egui::Context) {
        let Some(sections) = &self.whats_new else { return };
        let mut close = false;
        let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(egui::Margin::symmetric(32, 28));
        let modal = egui::Modal::new(egui::Id::unique("whats_new_dialog")).frame(frame).show(ctx, |ui| {
            ui.set_width(520.0_f32.min(ui.ctx().content_rect().width() - 100.0));
            let title = sections.first().map(|s| tf("Neu in Version {}", &[&s.version])).unwrap_or_default();
            ui.label(RichText::new(title).size(20.0).strong());
            let height = (ui.ctx().content_rect().height() - 220.0).max(120.0);
            egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
                for (i, s) in sections.iter().enumerate() {
                    if i > 0 {
                        ui.add_space(12.0);
                        ui.label(RichText::new(&s.version).size(16.0).strong().color(ACCENT));
                    }
                    for line in &s.lines {
                        if let Some(h) = line.strip_prefix("### ") {
                            ui.add_space(8.0);
                            ui.label(RichText::new(h).strong());
                        } else {
                            ui.horizontal_top(|ui| {
                                ui.label(RichText::new("•").color(MUTED));
                                ui.add(egui::Label::new(line.trim_start_matches("- ")).wrap());
                            });
                        }
                    }
                }
            });
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.hyperlink_to(tr("Alle Änderungen auf GitHub"), ALL_RELEASES);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = primary_button(ui, &tr("Alles klar")).clicked();
                });
            });
        });
        if close || modal.should_close() {
            self.whats_new = None;
            self.whats_new_seen();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn versions(s: &[Section]) -> Vec<&str> {
        s.iter().map(|s| s.version.as_str()).collect()
    }

    #[test]
    fn only_unseen_versions_are_shown() {
        let log = "# x\n## 2026.12.27\n- b\n## 2026.12.25\n- a\n";
        assert_eq!(versions(&unseen(parse(log), Some("2026.12.25"), true)), ["2026.12.27"]);
        assert!(unseen(parse(log), Some("2026.12.27"), true).is_empty());
        assert_eq!(versions(&unseen(parse(log), None, true)), ["2026.12.27"]);
        assert!(unseen(parse(log), None, false).is_empty());
    }

    #[test]
    fn both_changelogs_have_the_same_versions() {
        let (de, en) = (parse(GERMAN), parse(ENGLISH));
        assert_eq!(versions(&de), versions(&en));
        assert!(de.iter().all(|s| Version::parse(&s.version).is_some() && !s.lines.is_empty()));
    }
}
