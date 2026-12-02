//! The Notas screen: the administrator's post-its and task backlog, and the overview widget
//! that lists the open tasks.

use std::cell::RefCell;
use std::rc::Rc;

use condo_app::audit::quote;
use condo_core::notes::{NoteColor, NoteKind};
use condo_db::notes::{self, NoteInput};
use slint::ComponentHandle;

use super::{model, Controller, UNEXPECTED};
use crate::viewmodel::notes as vm;
use crate::{AppWindow, Backend, NoteDraft, NoteRow};

fn slint_row(r: &vm::NoteRow) -> NoteRow {
    NoteRow {
        id: r.id as i32,
        kind: r.kind.into(),
        title: r.title.clone().into(),
        body: r.body.clone().into(),
        color: r.color.into(),
        done: r.done,
        pinned: r.pinned,
        ago: r.ago.clone().into(),
    }
}

fn slint_rows(rows: &[vm::NoteRow]) -> slint::ModelRc<NoteRow> {
    model(rows.iter().map(slint_row).collect())
}

impl Controller {
    /// Loads the post-its, the backlog and the overview widget. Notes belong to no year, so
    /// the year being shown does not matter here.
    pub(super) fn refresh_notes(&mut self, ui: &AppWindow) {
        let backend = ui.global::<Backend>();
        let Ok(all) = notes::list(&self.conn) else {
            self.notice(ui, "error", UNEXPECTED);
            return;
        };
        let view = vm::view(&all, (self.now)());
        let (overview, open_count) = vm::overview_tasks(&view.open);
        backend.set_post_its(slint_rows(&view.post_its));
        backend.set_tasks_open(slint_rows(&view.open));
        backend.set_tasks_done(slint_rows(&view.done));
        backend.set_notes_subtitle(view.subtitle.into());
        backend.set_overview_tasks(slint_rows(&overview));
        backend.set_open_tasks_count(open_count as i32);
    }

    /// `id` of -1 starts a new one, of the kind at `kind_index` (0 note, 1 task).
    pub fn open_note(&mut self, ui: &AppWindow, id: i32, kind_index: i32) {
        let draft = if id < 0 {
            NoteDraft {
                id: -1,
                kind_index: kind_index.clamp(0, 1),
                title: "".into(),
                body: "".into(),
                color_index: 0,
            }
        } else {
            let Some(note) = notes::list(&self.conn)
                .unwrap_or_default()
                .into_iter()
                .find(|n| n.id == i64::from(id))
            else {
                return;
            };
            NoteDraft {
                id,
                kind_index: NoteKind::ALL
                    .iter()
                    .position(|k| *k == note.kind)
                    .unwrap_or(0) as i32,
                title: note.title.into(),
                body: note.body.into(),
                color_index: NoteColor::ALL
                    .iter()
                    .position(|c| *c == note.color)
                    .unwrap_or(0) as i32,
            }
        };
        ui.global::<Backend>().set_note_draft(draft);
        self.open_dialog(ui, "note");
    }

    pub fn save_note(
        &mut self,
        ui: &AppWindow,
        (id, kind, title, body, color): (i32, i32, &str, &str, i32),
    ) {
        let existing = (id >= 0).then_some(i64::from(id));
        let input = NoteInput {
            kind: NoteKind::ALL
                .get(kind.max(0) as usize)
                .copied()
                .unwrap_or(NoteKind::Note),
            title: title.to_owned(),
            body: body.to_owned(),
            color: NoteColor::ALL
                .get(color.max(0) as usize)
                .copied()
                .unwrap_or(NoteColor::Sand),
        };
        let event = if existing.is_some() {
            "note.update"
        } else {
            "note.create"
        };
        // The body stays out of the audit log.
        let summary = format!("{} {}", input.kind.as_str(), quote(title.trim(), 160));
        let notice = match input.kind {
            NoteKind::Note => "Nota guardada.",
            NoteKind::Task => "Tarefa guardada.",
        };
        self.mutate(
            ui,
            event,
            &format!("save the {summary}"),
            notice,
            move |conn, actor, _| match existing {
                Some(id) => notes::update(conn, actor, id, &input).map(|()| id),
                None => notes::create(conn, actor, &input),
            },
            move |id| format!("saved note #{id} ({summary})"),
        );
    }

    pub fn toggle_task(&mut self, ui: &AppWindow, id: i32, done: bool) {
        let id = i64::from(id);
        let (event, notice) = if done {
            ("note.done", "Tarefa concluída.")
        } else {
            ("note.reopen", "Tarefa reaberta.")
        };
        self.mutate(
            ui,
            event,
            &format!("{} task #{id}", if done { "complete" } else { "reopen" }),
            notice,
            move |conn, actor, _| notes::set_done(conn, actor, id, done),
            move |()| format!("task #{id} marked {}", if done { "done" } else { "open" }),
        );
    }

    pub fn toggle_pin(&mut self, ui: &AppWindow, id: i32, pinned: bool) {
        let id = i64::from(id);
        self.mutate(
            ui,
            if pinned { "note.pin" } else { "note.unpin" },
            &format!("{} note #{id}", if pinned { "pin" } else { "unpin" }),
            if pinned {
                "Fixada."
            } else {
                "Deixou de estar fixada."
            },
            move |conn, actor, _| notes::set_pinned(conn, actor, id, pinned),
            move |()| format!("note #{id} {}", if pinned { "pinned" } else { "unpinned" }),
        );
    }

    pub fn open_note_remove(&mut self, ui: &AppWindow, id: i32) {
        let Some(note) = notes::list(&self.conn)
            .unwrap_or_default()
            .into_iter()
            .find(|n| n.id == i64::from(id))
        else {
            return;
        };
        let backend = ui.global::<Backend>();
        backend.set_note_remove_id(id);
        backend.set_note_remove_name(format!("{} · {}", note.title, note.kind.label()).into());
        self.open_dialog(ui, "note-remove");
    }

    pub fn confirm_note_remove(&mut self, ui: &AppWindow, id: i32) {
        let id = i64::from(id);
        self.mutate(
            ui,
            "note.delete",
            &format!("remove note #{id}"),
            "Removida.",
            move |conn, actor, _| notes::delete(conn, actor, id),
            move |()| format!("removed note #{id}"),
        );
    }
}

/// Registers the notes callbacks of the window.
pub fn attach(ui: &AppWindow, controller: &Rc<RefCell<Controller>>) {
    let backend = ui.global::<Backend>();
    macro_rules! on {
        ($setter:ident, |$c:ident, $ui:ident $(, $arg:ident)*| $body:expr) => {{
            let (controller, weak) = (controller.clone(), ui.as_weak());
            backend.$setter(move |$($arg),*| {
                let $ui = weak.upgrade().expect("window outlives its callbacks");
                #[allow(unused_mut)]
                let mut $c = controller.borrow_mut();
                $body
            });
        }};
    }
    on!(on_open_note, |c, ui, id, kind| c.open_note(&ui, id, kind));
    on!(on_save_note, |c, ui, id, kind, title, body, color| c
        .save_note(
            &ui,
            (id, kind, title.as_str(), body.as_str(), color)
        ));
    on!(on_toggle_task, |c, ui, id, done| c
        .toggle_task(&ui, id, done));
    on!(on_toggle_pin, |c, ui, id, pinned| c
        .toggle_pin(&ui, id, pinned));
    on!(on_open_note_remove, |c, ui, id| c.open_note_remove(&ui, id));
    on!(on_confirm_note_remove, |c, ui, id| c
        .confirm_note_remove(&ui, id));
}
