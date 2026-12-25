//! Closing the window: unsaved consist edits ask like the editor does, and running write jobs are waited for.
//! The editor and the scenario marks have their own guards (`editor_guard`, `scenario_guard`), which run first.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::*;
use crate::editor_view::{ed_ask_dialog, needs_question, EdAnswer};
use crate::i18n::tr;
use crate::theme::MUTED;

static WRITERS: AtomicUsize = AtomicUsize::new(0);

/// Held by a background thread as long as it writes files; created before the thread is started.
pub(crate) struct WriteJob(());

impl WriteJob {
    pub(crate) fn start() -> Self {
        WRITERS.fetch_add(1, Ordering::SeqCst);
        WriteJob(())
    }
}

impl Drop for WriteJob {
    fn drop(&mut self) {
        WRITERS.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(crate) fn writing() -> bool {
    WRITERS.load(Ordering::SeqCst) > 0
}

/// Which question of this module the pending window close waits for.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CloseWait {
    #[default]
    None,
    Consist,
    Writes,
}

impl App {
    fn consist_unsaved(&self) -> bool {
        self.cons.edit.as_ref().is_some_and(ConsistEdit::changed)
    }

    fn scenario_held(&self) -> bool {
        let p = &self.scen.ed.ws.pend;
        !p.swaps().is_empty() || p.is_saving()
    }

    /// Anything a window close would lose or interrupt (used before the restart after an update).
    pub(crate) fn close_would_lose(&self) -> bool {
        self.scenario_held() || needs_question(self.ed.dirty, &self.ed.text) || self.consist_unsaved() || writing()
    }

    /// Once per frame, after the other guards.
    pub(crate) fn close_guard(&mut self, ctx: &egui::Context) {
        // while another guard asks, this one stays quiet: its Close comes through here again
        let others = needs_question(self.ed.dirty, &self.ed.text) || self.ed.ask.is_some() || self.scenario_held();
        if ctx.input(|i| i.viewport().close_requested()) {
            let wait = if others {
                CloseWait::None
            } else if self.consist_unsaved() {
                CloseWait::Consist
            } else if writing() {
                CloseWait::Writes
            } else {
                CloseWait::None
            };
            // unsaved text and marks are held back by their own guards
            if wait != CloseWait::None {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
            self.close_wait = wait;
        }
        match self.close_wait {
            CloseWait::None => {}
            CloseWait::Consist => self.ask_consist(ctx),
            CloseWait::Writes => self.wait_for_writes(ctx),
        }
    }

    fn ask_consist(&mut self, ctx: &egui::Context) {
        let Some(mut ed) = self.cons.edit.take() else {
            self.close_wait = CloseWait::None;
            return;
        };
        let name = if ed.set.is_some() { ed.name.clone() } else { ed.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() };
        match ed_ask_dialog(ctx, &name) {
            None => self.cons.edit = Some(ed),
            Some(EdAnswer::Cancel) => {
                self.cons.edit = Some(ed);
                self.close_wait = CloseWait::None;
            }
            Some(EdAnswer::Discard) => {
                self.close_wait = CloseWait::None;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            // a failed save keeps the window open and the changes in the editor
            Some(EdAnswer::Save) => {
                self.close_wait = CloseWait::None;
                if self.save_consist_edit(&mut ed) {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                self.cons.edit = Some(ed);
            }
        }
    }

    fn wait_for_writes(&mut self, ctx: &egui::Context) {
        if !writing() {
            self.close_wait = CloseWait::None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let mut stay = false;
        let r = egui::Modal::new(egui::Id::unique("close_waits_for_writes")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(tr("Schreibvorgang läuft")).size(16.0).strong());
            });
            ui.label(RichText::new(tr("Das Programm wird geschlossen, sobald alle Dateien geschrieben sind.")).color(MUTED).size(12.5));
            ui.add_space(10.0);
            stay = ui.button(tr("Abbrechen")).clicked();
        });
        if stay || r.should_close() {
            self.close_wait = CloseWait::None;
        }
        // the job ends without any input: look again soon
        ctx.request_repaint_after(Duration::from_millis(200));
    }
}
