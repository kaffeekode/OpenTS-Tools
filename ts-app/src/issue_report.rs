//! The "Problem melden" button: opens a prefilled new issue page on GitHub in the browser. The program sends
//! nothing itself; the user reads, edits and submits the text there. Only the program version, the Windows version
//! and the UI language are filled in: no paths, names or logs.

use eframe::egui;

use crate::i18n::{tf, tr};
use crate::update_view::{CURRENT, REPO_URL};

/// Keys of the prefilled texts (see `locales/update_view.tsv`).
const TITLE: &str = "Kurze Beschreibung des Problems";
const BODY: &str = "**Was hast du gemacht?**\n\n\n**Was ist passiert?**\n\n\n**Was hattest du erwartet?**\n\n\n---\nOpenTS-Tools: {}\nWindows: {}\nSprache der Oberfläche: {}";

/// The address of GitHub's "new issue" page of `repo` with title and body filled in.
fn issue_url(repo: &str, title: &str, body: &str) -> String {
    format!("{repo}/issues/new?title={}&body={}", percent_encode(title), percent_encode(body))
}

/// Encodes every UTF-8 byte except the unreserved characters of RFC 3986.
fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The number in the output of `ver` (`Microsoft Windows [Version 10.0.26100.1]`).
fn parse_ver(output: &str) -> Option<String> {
    let inside = output.split_once('[')?.1.split_once(']')?.0;
    let number = inside.split_whitespace().last()?;
    number.chars().all(|c| c.is_ascii_digit() || c == '.').then(|| number.to_string())
}

/// The Windows version, or an empty text for the user to fill in.
fn windows_version() -> String {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let output = std::process::Command::new("cmd").args(["/c", "ver"]).creation_flags(CREATE_NO_WINDOW).output();
        if let Some(v) = output.ok().and_then(|o| parse_ver(&String::from_utf8_lossy(&o.stdout))) {
            return v;
        }
    }
    String::new()
}

/// The button; `language` is the UI language.
pub(crate) fn issue_button(ui: &mut egui::Ui, language: &str) {
    let hint = tr("Öffnet im Browser ein vorausgefülltes neues Issue auf GitHub. Dafür ist ein GitHub-Konto nötig. Das Programm selbst sendet nichts: du kannst alles ändern und schickst es selbst ab.");
    if ui.button(tr("Problem melden")).on_hover_text(hint).clicked() {
        let body = tf(BODY, &[&CURRENT, &windows_version(), &language]);
        ui.ctx().open_url(egui::OpenUrl::new_tab(issue_url(REPO_URL, &tr(TITLE), &body)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_and_body_are_percent_encoded() {
        assert_eq!(
            issue_url("https://example.org/r", "a b&c", "x\n#y ä Ü 100%+"),
            "https://example.org/r/issues/new?title=a%20b%26c&body=x%0A%23y%20%C3%A4%20%C3%9C%20100%25%2B"
        );
    }

    #[test]
    fn windows_version_is_read_from_ver() {
        assert_eq!(parse_ver("\r\nMicrosoft Windows [Version 10.0.26100.1]\r\n").as_deref(), Some("10.0.26100.1"));
        assert_eq!(parse_ver("no brackets"), None);
    }

    #[test]
    fn every_translation_fits_into_a_browser_address() {
        let rows = crate::i18n::parse(include_str!("../locales/update_view.tsv"));
        let row = |key: &str| &rows.iter().find(|(de, _)| de == key).expect("translated").1;
        for (title, body) in row(TITLE).iter().zip(row(BODY)) {
            assert!(!title.is_empty() && !body.is_empty());
            let url = issue_url(REPO_URL, title, body);
            assert!(url.len() < 2000, "{} characters", url.len());
        }
    }
}
