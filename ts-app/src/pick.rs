//! "Wählen …" next to a path field: the system's file and folder dialogs, so that nobody has to type a path.

use crate::i18n::tr;
use eframe::egui;
use raw_window_handle::{DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle, WindowHandle};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

thread_local! {
    static WINDOW: Cell<Option<(RawWindowHandle, RawDisplayHandle)>> = const { Cell::new(None) };
    static HOME: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Remembers the app window (each frame), so that a dialog stays in front of it, and the folder a dialog for an
/// empty field starts in (the RailWorks folder).
pub(crate) fn set_context(frame: &eframe::Frame, home: &str) {
    HOME.with_borrow_mut(|h| {
        if h != home {
            *h = home.to_string();
        }
    });
    if let (Ok(w), Ok(d)) = (frame.window_handle(), frame.display_handle()) {
        WINDOW.set(Some((w.as_raw(), d.as_raw())));
    }
}

struct Window(RawWindowHandle, RawDisplayHandle);

// SAFETY: the handles are those of the app window, which outlives every dialog opened from its own UI code.
impl HasWindowHandle for Window {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        Ok(unsafe { WindowHandle::borrow_raw(self.0) })
    }
}

impl HasDisplayHandle for Window {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(unsafe { DisplayHandle::borrow_raw(self.1) })
    }
}

/// The folder a dialog starts in: the path itself or the nearest existing folder above it.
fn start_dir(current: &str) -> Option<PathBuf> {
    let current = current.trim();
    if current.is_empty() {
        return None;
    }
    Path::new(current).ancestors().find(|p| p.is_dir()).map(Path::to_path_buf)
}

fn dialog(current: &str) -> rfd::FileDialog {
    let mut d = rfd::FileDialog::new();
    if let Some((w, h)) = WINDOW.get() {
        d = d.set_parent(&Window(w, h));
    }
    if let Some(dir) = start_dir(current).or_else(|| HOME.with_borrow(|h| start_dir(h))) {
        d = d.set_directory(dir);
    }
    d
}

/// Asks for a folder.
pub(crate) fn ask_folder(current: &str) -> Option<String> {
    dialog(current).pick_folder().map(|p| p.display().to_string())
}

/// Asks for an existing file with one of the extensions (none: any file).
pub(crate) fn ask_file(current: &str, extensions: &[&str]) -> Option<String> {
    let mut d = dialog(current);
    if !extensions.is_empty() {
        d = d.add_filter(extensions.join(", "), extensions);
    }
    d.pick_file().map(|p| p.display().to_string())
}

/// Asks where to write a file.
pub(crate) fn ask_save(current: &str, extension: &str) -> Option<String> {
    dialog(current).add_filter(extension, &[extension]).save_file().map(|p| p.display().to_string())
}

/// "Wählen …" for a folder; true when `text` was changed.
pub(crate) fn folder(ui: &mut egui::Ui, text: &mut String) -> bool {
    let picked = ui.button(tr("Wählen …")).clicked().then(|| ask_folder(text)).flatten();
    picked.map(|p| *text = p).is_some()
}

/// "Wählen …" for a file; true when `text` was changed.
pub(crate) fn file(ui: &mut egui::Ui, text: &mut String, extensions: &[&str]) -> bool {
    let picked = ui.button(tr("Wählen …")).clicked().then(|| ask_file(text, extensions)).flatten();
    picked.map(|p| *text = p).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialogs_start_in_the_nearest_existing_folder() {
        let tmp = std::env::temp_dir();
        assert_eq!(start_dir(&tmp.join("gibt-es-nicht").join("x.txt").display().to_string()), Some(tmp.clone()));
        assert_eq!(start_dir("  "), None);
    }
}
