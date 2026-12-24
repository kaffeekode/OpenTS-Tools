//! Named copies of the running save (`CurrentSave.bin`) of the open scenario: the list inside the existing save card of
//! the file tab, and the three dialogs (save as, take over as the running save, delete).

use super::*;
use crate::i18n::{tf, tr};
use crate::scenario_editor_view::Dialog;
use crate::scenario_list_view::{dialog, ScenUi};
use crate::theme::*;
use ts_core::scenario_saves as saves;

/// `1.4 MB` / `320 KB` / `12 B`.
pub(crate) fn size_text(bytes: u64) -> String {
    if bytes >= 1 << 20 {
        format!("{:.1} MB", bytes as f64 / (1u64 << 20) as f64)
    } else if bytes >= 1 << 10 {
        format!("{} KB", bytes >> 10)
    } else {
        format!("{bytes} B")
    }
}

/// The part of the save card: "Speichern unter …" and the list of the copies with their buttons.
pub(crate) fn saves_block(ui: &mut egui::Ui, st: &mut ScenUi, route_dir: &std::path::Path, folder: &str, has_save: bool) {
    let copies = saves::list_copies(route_dir, folder);
    ui.horizontal_wrapped(|ui| {
        let r = ui.add_enabled(has_save, egui::Button::new(tr("Speichern unter …"))).on_hover_text(tr("Legt eine benannte Kopie des laufenden Spielstands im Szenario-Ordner ab (CurrentSave_<Name>.bin)."));
        if r.clicked() {
            st.ed.dialog = Some(Dialog::SaveCopyAs(String::new(), false));
        }
    });
    if copies.is_empty() {
        return;
    }
    ui.add_space(4.0);
    ui.label(RichText::new(tr("Gespeicherte Kopien")).color(MUTED).size(12.0));
    for c in &copies {
        ui.horizontal(|ui| {
            ui.label(RichText::new(&c.name).strong());
            ui.label(RichText::new(size_text(c.bytes)).color(MUTED).size(12.0));
            if ui.button(tr("Als Spielstand übernehmen …")).on_hover_text(tr("Ersetzt CurrentSave.bin durch diese Kopie. Der bisherige Spielstand wird vorher als .bak gesichert.")).clicked() {
                st.ed.dialog = Some(Dialog::RestoreCopy(c.file.clone(), c.name.clone()));
            }
            if ui.button(RichText::new(tr("Löschen …")).color(BAD)).clicked() {
                st.ed.dialog = Some(Dialog::DeleteCopy(c.file.clone(), c.name.clone()));
            }
        });
    }
}

/// "Speichern unter": the name field. `exists` tells whether a copy of that name is already there.
pub(crate) fn save_as_dialog(ctx: &egui::Context, name: &mut String, overwrite: &mut bool, exists: bool) -> Option<bool> {
    dialog(ctx, &tr("Spielstand speichern unter"), &tr("Legt eine Kopie von CurrentSave.bin als CurrentSave_<Name>.bin im Szenario-Ordner ab. Der laufende Spielstand bleibt unverändert."), &tr("Speichern"), false, |ui| {
        ui.horizontal(|ui| {
            ui.label(tr("Name"));
            ui.add(egui::TextEdit::singleline(name).desired_width(300.0));
        });
        if exists {
            ui.colored_label(WARN, tr("Unter diesem Namen gibt es schon eine Kopie."));
            ui.checkbox(overwrite, tr("Vorhandene Kopie überschreiben (die alte bleibt als .bak)"));
        }
    })
}

pub(crate) fn restore_dialog(ctx: &egui::Context, name: &str) -> Option<bool> {
    dialog(ctx, &tf("Kopie «{}» als Spielstand übernehmen?", &[&name]), &tr("CurrentSave.bin wird durch die Kopie ersetzt. Der bisherige Spielstand wird vorher als CurrentSave.bin.bak (oder .bak1 …) gesichert."), &tr("Übernehmen"), true, |_| {})
}

pub(crate) fn delete_dialog(ctx: &egui::Context, name: &str) -> Option<bool> {
    dialog(ctx, &tf("Kopie «{}» löschen?", &[&name]), &tr("Die Datei CurrentSave_<Name>.bin wird endgültig gelöscht."), &tr("Löschen"), true, |_| {})
}

/// Does a copy of this name exist already?
pub(crate) fn copy_exists(route_dir: &std::path::Path, folder: &str, name: &str) -> bool {
    saves::copy_file_name(name).is_some_and(|f| route_dir.join("Scenarios").join(folder).join(f).exists())
}

/// Runs the answered dialog; the text for the message bar.
pub(crate) fn run_save_dialog(route_dir: &std::path::Path, folder: &str, d: Dialog) -> Result<String, String> {
    match d {
        Dialog::SaveCopyAs(name, overwrite) => {
            let name = name.trim().to_string();
            if saves::copy_file_name(&name).is_none() {
                return Err(tr("Bitte einen Namen eintragen (höchstens 60 Zeichen, ohne Sonderzeichen wie / : * ?)."));
            }
            saves::save_copy(route_dir, folder, &name, overwrite).map(|_| tf("Spielstand als Kopie «{}» gespeichert.", &[&name])).map_err(|e| tf("Speichern fehlgeschlagen: {}", &[&e]))
        }
        Dialog::RestoreCopy(file, name) => match saves::restore_copy(route_dir, folder, &file) {
            Ok(Some(b)) => Ok(tf("Kopie «{}» ist jetzt der Spielstand (Sicherung: {}).", &[&name, &b.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()])),
            Ok(None) => Ok(tf("Kopie «{}» ist jetzt der Spielstand (es gab keinen bisherigen).", &[&name])),
            Err(e) => Err(tf("Übernehmen fehlgeschlagen: {}", &[&e])),
        },
        Dialog::DeleteCopy(file, name) => saves::delete_copy(route_dir, folder, &file).map(|()| tf("Kopie «{}» gelöscht.", &[&name])).map_err(|e| tf("Löschen fehlgeschlagen: {}", &[&e])),
        _ => Err(String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(size_text(12), "12 B");
        assert_eq!(size_text(2048), "2 KB");
        assert_eq!(size_text(3 << 19), "1.5 MB");
    }

    #[test]
    fn dialogs_run_against_the_core() {
        let root = std::env::temp_dir().join("ts-tools-saves-view-test");
        let _ = std::fs::remove_dir_all(&root);
        let sc = root.join("Scenarios").join("s1");
        std::fs::create_dir_all(&sc).unwrap();
        std::fs::write(sc.join("CurrentSave.bin"), b"A").unwrap();
        assert!(run_save_dialog(&root, "s1", Dialog::SaveCopyAs("a/b".into(), false)).is_err());
        assert!(!copy_exists(&root, "s1", "x"));
        assert!(run_save_dialog(&root, "s1", Dialog::SaveCopyAs(" x ".into(), false)).is_ok());
        assert!(copy_exists(&root, "s1", "x"));
        assert!(run_save_dialog(&root, "s1", Dialog::SaveCopyAs("x".into(), false)).is_err());
        let file = saves::list_copies(&root, "s1")[0].file.clone();
        assert!(run_save_dialog(&root, "s1", Dialog::RestoreCopy(file.clone(), "x".into())).unwrap().contains("CurrentSave.bin.bak"));
        assert!(run_save_dialog(&root, "s1", Dialog::DeleteCopy(file, "x".into())).is_ok());
        assert!(!copy_exists(&root, "s1", "x"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
