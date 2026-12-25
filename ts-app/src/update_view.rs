//! Version and updates: the settings card, the status bar chip and the network part of the self-updater.
//!
//! Checking asks the GitHub API once for the latest published release (one GET, User-Agent `OpenTS-Tools/<version>`,
//! nothing else). The check at start is on by default and can be switched off (`update_settings.txt` next to the
//! program); it is silent on every error. Downloading and installing happen only after a click and a confirmation:
//! the checksum file of the release is required, the zip is verified against it, and only `OpenTS-Tools.exe` is taken
//! from it (see [`ts_core::update`]). Only HTTPS to GitHub hosts is used, redirects are followed by hand and checked.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use eframe::egui::{self, RichText, Sense};
use ts_core::update::{self as up, Release, UpdateError, Version};

use crate::i18n::{tf, tr};
use crate::theme::{self, ACCENT, BAD, MUTED, OK};
use crate::{App, Job, Tab};

/// Where the guide lives (opened by the "Hilfe" button).
const HELP_URL: &str = "https://github.com/kaffeekode/OpenTS-Tools/tree/master/docs";
/// The repository, shown in the about dialog and used for reporting problems.
pub(crate) const REPO_URL: &str = "https://github.com/kaffeekode/OpenTS-Tools";

/// The version of this build.
pub(crate) const CURRENT: &str = env!("OPENTS_VERSION");

/// Results of the background threads.
pub(crate) enum UpdateMsg {
    /// A check finished; `manual` checks report their errors, the check at start stays silent.
    Checked { manual: bool, result: Result<Release, String> },
    /// The install finished with the installed version, or a text saying what happened.
    Installed(Result<String, String>),
}

/// State of the updater.
pub(crate) struct UpdateUi {
    /// The program file as it was at start (after an install the running file is the `.old` one).
    exe: Option<PathBuf>,
    pub(crate) check_on_start: bool,
    /// The check at start is still to be started (once per run).
    start_pending: bool,
    checking: bool,
    installing: bool,
    confirm: bool,
    /// The "new version" dialog after the check at start is open.
    popup: bool,
    latest: Option<Release>,
    /// The last error of a manual check or of an install.
    error: Option<String>,
    installed: Option<String>,
    /// The "Über OpenTS-Tools" dialog is open.
    about: bool,
}

impl UpdateUi {
    /// Reads the setting, deletes the leftovers of an earlier update and plans the check at start.
    pub(crate) fn load() -> Self {
        let exe = std::env::current_exe().ok();
        if let Some(e) = &exe {
            if !up::is_dev_build(e) {
                up::remove_leftovers(e);
            }
        }
        let check_on_start = exe.as_deref().map(settings_path).and_then(|p| std::fs::read_to_string(p).ok()).map_or(true, |t| up::parse_check_on_start(&t));
        Self { exe, check_on_start, start_pending: check_on_start, checking: false, installing: false, confirm: false, popup: false, latest: None, error: None, installed: None, about: false }
    }

    fn dev_build(&self) -> bool {
        self.exe.as_deref().map_or(true, up::is_dev_build)
    }

    /// The release found by the last check when it is newer than this build.
    fn newer(&self) -> Option<&Release> {
        let current = Version::parse(CURRENT);
        self.latest.as_ref().filter(|r| current.map_or(true, |c| r.version > c))
    }

    pub(crate) fn busy(&self) -> bool {
        self.checking || self.installing
    }
}

/// `update_settings.txt` next to the program.
fn settings_path(exe: &Path) -> PathBuf {
    exe.parent().map(Path::to_path_buf).unwrap_or_default().join(up::SETTINGS_FILE)
}

/// What went wrong on the way to GitHub.
enum NetError {
    NotFound,
    RateLimited,
    Status(u16),
    TooLarge,
    NotAllowed(String),
    Network(String),
}

fn net_text(e: &NetError) -> String {
    match e {
        NetError::NotFound => tr("Keine veröffentlichte Version gefunden"),
        NetError::RateLimited => tr("GitHub nimmt gerade keine weiteren Anfragen an (Limit erreicht). In einer Stunde erneut versuchen."),
        NetError::Status(s) => tf("GitHub antwortet mit Fehler {}. Später erneut versuchen.", &[s]),
        NetError::TooLarge => tr("Die Antwort ist größer als erwartet, abgebrochen. Nichts wurde geändert."),
        NetError::NotAllowed(u) => tf("Unerwartete Adresse ({}), abgebrochen. Nichts wurde geändert.", &[u]),
        NetError::Network(m) => tf("Keine Verbindung zu GitHub ({}). Internetverbindung prüfen und erneut versuchen.", &[m]),
    }
}

/// A text for the user: what happened and what to do.
fn error_text(e: &UpdateError) -> String {
    use UpdateError::*;
    match e {
        BadJson(_) | BadVersion(_) => tf("Die Antwort von GitHub ist nicht lesbar ({}). Später erneut versuchen.", &[e]),
        NoZip(name) => tf("Das Release enthält keine Datei {}. Nichts wurde geändert; die Version kann von der Release-Seite geladen werden.", &[name]),
        NoChecksums | NoChecksumFor(_) => tr("Installation abgelehnt: zu diesem Release gibt es keine Prüfsumme (SHA256SUMS.txt). Nichts wurde geändert."),
        ChecksumMismatch => tr("Die Prüfsumme des Downloads stimmt nicht. Nichts wurde geändert. Später erneut versuchen."),
        UrlNotAllowed(u) => tf("Unerwartete Adresse ({}), abgebrochen. Nichts wurde geändert.", &[u]),
        BadZip(_) | NoExeInZip | DuplicateExe | UnsafeName(_) | TooLarge | NotAnExe => tf("Das heruntergeladene Paket ist ungültig ({}). Nichts wurde geändert.", &[e]),
        Stage(m) | Replace(m) => tf("OpenTS-Tools.exe konnte nicht ersetzt werden ({}). Nichts wurde geändert. Ist der Programmordner beschreibbar?", &[m]),
        RolledBack(m) => tf("Ersetzen fehlgeschlagen ({}); die bisherige Version wurde wiederhergestellt.", &[m]),
        RollbackFailed(m) => tf("Ersetzen fehlgeschlagen ({}). Im Programmordner OpenTS-Tools.exe.old wieder in OpenTS-Tools.exe umbenennen.", &[m]),
    }
}

/// The HTTP client: HTTPS only, own User-Agent and nothing else, no automatic redirects, timeouts.
// ring's provider is deprecated in rustls only for lacking post-quantum key exchange; used to avoid aws-lc's C build.
#[allow(deprecated)]
fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder().unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider())).build();
    ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .user_agent(format!("OpenTS-Tools/{CURRENT}"))
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(120)))
        .tls_config(tls)
        .build()
        .into()
}

/// One GET of `url` (redirects followed by hand, each target checked against the allowed hosts), at most `limit` bytes.
fn get(agent: &ureq::Agent, url: &str, limit: u64) -> Result<Vec<u8>, NetError> {
    let mut url = url.to_string();
    for _ in 0..5 {
        if !up::allowed_url(&url) {
            return Err(NetError::NotAllowed(url));
        }
        let mut resp = agent.get(&url).call().map_err(|e| NetError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        match status {
            200 => {
                return resp.body_mut().with_config().limit(limit).read_to_vec().map_err(|e| match e {
                    ureq::Error::BodyExceedsLimit(_) => NetError::TooLarge,
                    e => NetError::Network(e.to_string()),
                });
            }
            301 | 302 | 303 | 307 | 308 => {
                url = resp.headers().get("location").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            }
            404 => return Err(NetError::NotFound),
            403 | 429 => return Err(NetError::RateLimited),
            s => return Err(NetError::Status(s)),
        }
    }
    Err(NetError::Network(tr("zu viele Weiterleitungen")))
}

/// Asks the API for the latest published release.
fn check_latest() -> Result<Release, String> {
    let body = get(&agent(), up::LATEST_RELEASE_URL, up::MAX_JSON_BYTES).map_err(|e| net_text(&e))?;
    up::parse_release(&String::from_utf8_lossy(&body)).map_err(|e| error_text(&e))
}

/// Downloads the release's checksum file and zip, verifies the zip, takes `OpenTS-Tools.exe` out of it and puts it in
/// place of `exe`.
fn download_and_install(release: &Release, exe: &Path) -> Result<String, String> {
    let (zip, sums) = release.assets_for_install().map_err(|e| error_text(&e))?;
    let sums = sums.ok_or_else(|| error_text(&UpdateError::NoChecksums))?;
    for a in [zip, sums] {
        if !up::asset_url_ok(&a.url) {
            return Err(error_text(&UpdateError::UrlNotAllowed(a.url.clone())));
        }
    }
    if zip.size > up::MAX_EXE_BYTES {
        return Err(error_text(&UpdateError::TooLarge));
    }
    let agent = agent();
    let sums_text = get(&agent, &sums.url, up::MAX_SUMS_BYTES).map_err(|e| net_text(&e))?;
    let expected = up::expected_sha256(&String::from_utf8_lossy(&sums_text), &zip.name).ok_or_else(|| error_text(&UpdateError::NoChecksumFor(zip.name.clone())))?;
    let bytes = get(&agent, &zip.url, up::MAX_EXE_BYTES).map_err(|e| net_text(&e))?;
    if !up::verify_sha256(&bytes, &expected) {
        return Err(error_text(&UpdateError::ChecksumMismatch));
    }
    let new_exe = up::extract_exe(&bytes, up::MAX_EXE_BYTES).map_err(|e| error_text(&e))?;
    up::install_exe(exe, &new_exe).map_err(|e| error_text(&e))?;
    Ok(release.version.to_string())
}

impl App {
    /// Once per frame: starts the check at start (once per run, when switched on).
    pub(crate) fn update_tick(&mut self, ctx: &egui::Context) {
        if std::mem::take(&mut self.upd.start_pending) {
            self.start_update_check(ctx, false);
        }
    }

    fn start_update_check(&mut self, ctx: &egui::Context, manual: bool) {
        if self.upd.busy() {
            return;
        }
        self.upd.checking = true;
        if manual {
            self.upd.error = None;
        }
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        thread::spawn(move || {
            let _ = tx.send(Job::Update(UpdateMsg::Checked { manual, result: check_latest() }));
            ctx.request_repaint();
        });
    }

    fn start_update_install(&mut self, ctx: &egui::Context) {
        let (Some(release), Some(exe)) = (self.upd.newer().cloned(), self.upd.exe.clone()) else { return };
        if self.upd.busy() || self.upd.dev_build() {
            return;
        }
        self.upd.installing = true;
        self.upd.error = None;
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        let job = crate::close_guard::WriteJob::start();
        thread::spawn(move || {
            let _job = job;
            let _ = tx.send(Job::Update(UpdateMsg::Installed(download_and_install(&release, &exe))));
            ctx.request_repaint();
        });
    }

    pub(crate) fn on_update_msg(&mut self, msg: UpdateMsg) {
        match msg {
            UpdateMsg::Checked { manual, result } => {
                self.upd.checking = false;
                match result {
                    Ok(r) => {
                        self.upd.latest = Some(r);
                        self.upd.error = None;
                        // the check at start announces a newer version; a manual one is answered in the settings
                        self.upd.popup = !manual && self.upd.newer().is_some();
                    }
                    Err(e) if manual => self.upd.error = Some(e),
                    Err(_) => {}
                }
            }
            UpdateMsg::Installed(result) => {
                self.upd.installing = false;
                match result {
                    Ok(v) => {
                        self.status = tf("Version {} ist installiert. Neu starten, um sie zu verwenden.", &[&v]);
                        self.upd.installed = Some(v);
                    }
                    Err(e) => self.upd.error = Some(e),
                }
            }
        }
    }

    /// The small "Update verfügbar" chip in the status bar; a click opens the settings page.
    pub(crate) fn update_chip(&mut self, ui: &mut egui::Ui) {
        if self.upd.installed.is_some() || self.upd.newer().is_none() {
            return;
        }
        let r = theme::chip(ui, tr("Update verfügbar"), ACCENT);
        let r = ui.interact(r.rect, egui::Id::unique("update_chip"), Sense::click()).on_hover_text(tr("Einstellungen → Version und Updates"));
        if r.clicked() && self.tab != Tab::Settings {
            self.ask_leave(crate::scenario_pending::Leave::Nav(Tab::Settings));
        }
    }

    /// The checkbox "check at start", saved at once.
    fn check_on_start_box(&mut self, ui: &mut egui::Ui) {
        if ui.checkbox(&mut self.upd.check_on_start, tr("Beim Start nach Updates suchen")).changed() {
            if let Some(exe) = &self.upd.exe {
                if let Err(e) = std::fs::write(settings_path(exe), up::format_settings(self.upd.check_on_start)) {
                    self.status = tf("Einstellung nicht gespeichert: {}", &[&e]);
                }
            }
        }
    }

    /// Starts the installed version and closes this one.
    fn restart_updated(&mut self, ctx: &egui::Context) {
        let Some(exe) = self.upd.exe.clone() else { return };
        match std::process::Command::new(&exe).current_dir(exe.parent().unwrap_or(Path::new("."))).spawn() {
            Ok(_) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Err(e) => self.upd.error = Some(tf("Neustart fehlgeschlagen ({}). Das Programm bitte selbst neu starten.", &[&e])),
        }
    }

    /// "A new version is there": update now or close. Opened by the check at start, after "What's new" is closed.
    pub(crate) fn update_popup(&mut self, ctx: &egui::Context) {
        if !self.upd.popup || self.whats_new.is_some() {
            return;
        }
        let Some(r) = self.upd.newer().cloned() else { return };
        let (dev, has_sums) = (self.upd.dev_build(), r.asset(up::SUMS_NAME).is_some());
        let (mut install, mut restart, mut close) = (false, false, false);
        let held = self.close_would_lose();
        let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(egui::Margin::symmetric(32, 28));
        let modal = egui::Modal::new(egui::Id::unique("update_popup")).frame(frame).show(ctx, |ui| {
            ui.set_width(440.0_f32.min(ui.ctx().content_rect().width() - 100.0));
            ui.label(RichText::new(tr("Neue Version verfügbar")).size(20.0).strong());
            ui.add_space(8.0);
            ui.label(tf("Neue Version {} verfügbar (du hast {}).", &[&r.version, &CURRENT]));
            ui.add_space(4.0);
            ui.label(RichText::new(tr("Beim Aktualisieren wird OpenTS-Tools.exe ersetzt. Einstellungen und Zwischenspeicher bleiben erhalten.")).color(MUTED).size(12.5));
            if dev {
                ui.label(RichText::new(tr("Entwicklungs-Build: Installieren ist abgeschaltet, die Prüfung funktioniert.")).color(MUTED).size(12.5));
            } else if !has_sums {
                ui.label(RichText::new(tr("Installation abgelehnt: zu diesem Release gibt es keine Prüfsumme (SHA256SUMS.txt). Nichts wurde geändert.")).color(MUTED).size(12.5));
            }
            if self.upd.installing {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(tr("Wird heruntergeladen und geprüft …")).color(MUTED));
                });
            }
            if let Some(v) = &self.upd.installed {
                ui.label(RichText::new(tf("Version {} ist installiert. Neu starten, um sie zu verwenden.", &[v])).color(OK));
            }
            if let Some(e) = &self.upd.error {
                ui.label(RichText::new(e).color(BAD));
            }
            ui.add_space(12.0);
            self.check_on_start_box(ui);
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.upd.installed.is_some() {
                    let b = ui.add_enabled(!held, egui::Button::new(tr("Neu starten")));
                    restart = b.on_disabled_hover_text(tr("Erst offene Änderungen speichern oder verwerfen und laufende Schreibvorgänge abwarten.")).clicked();
                } else {
                    let can = !dev && has_sums && !self.upd.busy();
                    install = ui.add_enabled_ui(can, |ui| theme::primary_button(ui, &tr("Jetzt aktualisieren"))).inner.clicked();
                }
                close = ui.button(tr("Schließen")).clicked();
            });
        });
        if close || modal.should_close() {
            self.upd.popup = false;
        }
        if install {
            self.start_update_install(ctx);
        }
        if restart {
            self.restart_updated(ctx);
        }
    }

    /// The small "Über OpenTS-Tools" dialog: version, license, copyright, repository.
    fn about_dialog(&mut self, ctx: &egui::Context) {
        let mut close = false;
        let r = egui::Modal::new(egui::Id::unique("about_dialog")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.label(RichText::new("OpenTS-Tools").size(18.0).strong());
            ui.label(tf("Version {}", &[&CURRENT]));
            ui.add_space(6.0);
            ui.label(tr("Lizenz: AGPL-3.0-only"));
            ui.label("Copyright (C) 2026 kaffeekode");
            ui.add_space(4.0);
            ui.add(egui::Label::new(RichText::new(REPO_URL).monospace()).selectable(true));
            ui.add_space(6.0);
            ui.label(RichText::new(tr("Inspiriert vom Original; nicht alle Funktionen sind enthalten.")).color(MUTED));
            ui.add_space(8.0);
            if ui.button(tr("Schließen")).clicked() {
                close = true;
            }
        });
        if close || r.should_close() {
            self.upd.about = false;
        }
    }

    /// The settings card "Version und Updates".
    pub(crate) fn update_card(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let hint = tf(
            "Beim Start fragt das Programm einmal api.github.com nach der neuesten veröffentlichten Version. Gesendet wird nur diese Anfrage mit der Kennung OpenTS-Tools/{}, keine Namen, Pfade oder Daten. Abschalten mit dem Haken unten. Heruntergeladen und installiert wird nur nach einem Klick.",
            &[&CURRENT],
        );
        let mut check = false;
        let mut install = false;
        let mut restart = false;
        theme::titled_card(ui, &tr("Version und Updates"), &hint, |ui| {
            ui.label(RichText::new(tf("Version {}", &[&CURRENT])).strong());
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.button(tr("Hilfe")).on_hover_text(tr("Öffnet die Anleitung auf GitHub im Browser.")).clicked() {
                    ctx.open_url(egui::OpenUrl::new_tab(HELP_URL));
                }
                if ui.button(tr("Über OpenTS-Tools …")).clicked() {
                    self.upd.about = true;
                }
                crate::issue_report::issue_button(ui, &self.language);
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.add_enabled(!self.upd.busy(), egui::Button::new(tr("Nach Updates suchen"))).clicked() {
                    check = true;
                }
                if self.upd.checking {
                    ui.spinner();
                }
            });
            self.check_on_start_box(ui);
            ui.add_space(4.0);
            if let Some(v) = &self.upd.installed {
                ui.label(RichText::new(tf("Version {} ist installiert. Neu starten, um sie zu verwenden.", &[v])).color(OK));
                let held = self.close_would_lose();
                if ui
                    .add_enabled(!held, egui::Button::new(tr("Neu starten")))
                    .on_disabled_hover_text(tr("Erst offene Änderungen speichern oder verwerfen und laufende Schreibvorgänge abwarten."))
                    .clicked()
                {
                    restart = true;
                }
            } else if let Some(r) = self.upd.newer().cloned() {
                ui.label(RichText::new(tf("Neue Version {} verfügbar (du hast {}).", &[&r.version, &CURRENT])).color(ACCENT));
                let has_sums = r.asset(up::SUMS_NAME).is_some();
                let dev = self.upd.dev_build();
                ui.horizontal(|ui| {
                    let b = ui.add_enabled(!dev && has_sums && !self.upd.busy(), egui::Button::new(tr("Herunterladen und installieren …")));
                    let b = if dev {
                        b.on_disabled_hover_text(tr("Entwicklungs-Build: Installieren ist abgeschaltet, die Prüfung funktioniert."))
                    } else if !has_sums {
                        b.on_disabled_hover_text(tr("Installation abgelehnt: zu diesem Release gibt es keine Prüfsumme (SHA256SUMS.txt). Nichts wurde geändert."))
                    } else {
                        b
                    };
                    if b.clicked() {
                        self.upd.confirm = true;
                    }
                    if self.upd.installing {
                        ui.spinner();
                        ui.label(RichText::new(tr("Wird heruntergeladen und geprüft …")).color(MUTED));
                    }
                    if r.html_url.starts_with(&format!("https://github.com/{}/releases/", up::REPO)) {
                        ui.hyperlink_to(tr("Release-Seite"), &r.html_url);
                    }
                });
                if dev {
                    ui.label(RichText::new(tr("Entwicklungs-Build: Installieren ist abgeschaltet, die Prüfung funktioniert.")).color(MUTED).size(12.5));
                } else if !has_sums {
                    ui.label(RichText::new(tr("Installation abgelehnt: zu diesem Release gibt es keine Prüfsumme (SHA256SUMS.txt). Nichts wurde geändert.")).color(MUTED).size(12.5));
                }
            } else if self.upd.latest.is_some() {
                ui.label(RichText::new(tr("Aktuell: du hast die neueste Version.")).color(OK));
            }
            if let Some(e) = &self.upd.error {
                ui.label(RichText::new(e).color(BAD));
            }
        });
        if self.upd.about {
            self.about_dialog(&ctx);
        }
        if self.upd.confirm {
            let version = self.upd.newer().map(|r| r.version.to_string()).unwrap_or_default();
            let text = tf(
                "Version {} wird von GitHub geladen, die Prüfsumme wird geprüft und OpenTS-Tools.exe wird ersetzt. Einstellungen und Zwischenspeicher neben dem Programm bleiben erhalten.",
                &[&version],
            );
            match crate::scenario_list_view::dialog(&ctx, &tr("Update installieren?"), &text, &tr("Herunterladen und installieren"), false, |_| {}) {
                Some(true) => {
                    self.upd.confirm = false;
                    install = true;
                }
                Some(false) => self.upd.confirm = false,
                None => {}
            }
        }
        if check {
            self.start_update_check(&ctx, true);
        }
        if install {
            self.start_update_install(&ctx);
        }
        if restart {
            self.restart_updated(&ctx);
        }
    }
}
