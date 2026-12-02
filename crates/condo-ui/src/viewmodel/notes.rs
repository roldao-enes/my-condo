//! What the Notas screen and the overview's task widget show, as plain data.

use chrono::{DateTime, Utc};
use condo_core::locale::time_ago;
use condo_core::notes::NoteKind;
use condo_db::notes::Note;

/// How many open tasks the overview shows.
pub const OVERVIEW_TASKS: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteRow {
    pub id: i64,
    pub kind: &'static str,
    pub title: String,
    pub body: String,
    pub color: &'static str,
    pub done: bool,
    pub pinned: bool,
    /// "há 3 dias"; for a done task "concluída há 3 dias".
    pub ago: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NotesView {
    /// Pinned first, then newest first.
    pub post_its: Vec<NoteRow>,
    /// The backlog: pinned first, then oldest first.
    pub open: Vec<NoteRow>,
    /// Most recently done first.
    pub done: Vec<NoteRow>,
    pub subtitle: String,
}

fn instant(stored: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(stored)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

fn row(note: &Note, now: DateTime<Utc>) -> NoteRow {
    let ago_of = |stored: &str| instant(stored).map(|t| time_ago(t, now));
    let ago = match (note.done, note.done_at.as_deref()) {
        (true, Some(done_at)) => ago_of(done_at).map(|ago| format!("concluída {ago}")),
        _ => ago_of(&note.created_at),
    };
    NoteRow {
        id: note.id,
        kind: note.kind.as_str(),
        title: note.title.clone(),
        body: note.body.clone(),
        color: note.color.as_str(),
        done: note.done,
        pinned: note.pinned,
        ago: ago.unwrap_or_default(),
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// `notes` as `condo_db::notes::list` returns them (oldest first).
pub fn view(notes: &[Note], now: DateTime<Utc>) -> NotesView {
    let rows_of =
        |keep: &dyn Fn(&Note) -> bool| -> Vec<&Note> { notes.iter().filter(|n| keep(n)).collect() };

    // Stable sorts: the pinned ones go first and the rest keep the order they came in.
    let mut open = rows_of(&|n| n.kind == NoteKind::Task && !n.done);
    open.sort_by_key(|n| !n.pinned);
    let mut post_its = rows_of(&|n| n.kind == NoteKind::Note);
    post_its.reverse();
    post_its.sort_by_key(|n| !n.pinned);
    let mut done = rows_of(&|n| n.kind == NoteKind::Task && n.done);
    done.sort_by(|a, b| b.done_at.cmp(&a.done_at));

    let subtitle = if notes.is_empty() {
        "Nada por aqui".to_owned()
    } else {
        format!(
            "{} · {}",
            count(post_its.len(), "nota", "notas"),
            match open.len() {
                0 => "sem tarefas por fazer".to_owned(),
                1 => "1 tarefa por fazer".to_owned(),
                n => format!("{n} tarefas por fazer"),
            }
        )
    };

    let rows = |list: &[&Note]| list.iter().map(|n| row(n, now)).collect();
    NotesView {
        post_its: rows(&post_its),
        open: rows(&open),
        done: rows(&done),
        subtitle,
    }
}

/// The open tasks the overview shows, and how many there are in all.
pub fn overview_tasks(open: &[NoteRow]) -> (Vec<NoteRow>, usize) {
    (
        open.iter().take(OVERVIEW_TASKS).cloned().collect(),
        open.len(),
    )
}

#[cfg(test)]
mod tests {
    use chrono::{Duration, TimeZone};
    use condo_core::notes::NoteColor;

    use super::*;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 2, 12, 0, 0).unwrap()
    }

    fn note(id: i64, kind: NoteKind, title: &str, days_old: i64) -> Note {
        let created = (now() - Duration::days(days_old)).to_rfc3339();
        Note {
            id,
            kind,
            title: title.into(),
            body: String::new(),
            color: NoteColor::Sand,
            done: false,
            pinned: false,
            created_at: created.clone(),
            updated_at: created,
            done_at: None,
        }
    }

    fn titles(rows: &[NoteRow]) -> Vec<&str> {
        rows.iter().map(|r| r.title.as_str()).collect()
    }

    #[test]
    fn the_backlog_puts_pinned_first_then_the_oldest() {
        let mut notes = vec![
            note(1, NoteKind::Task, "velha", 40),
            note(2, NoteKind::Task, "média", 10),
            note(3, NoteKind::Task, "fixa", 2),
            note(4, NoteKind::Task, "nova", 0),
        ];
        notes[2].pinned = true;
        let view = view(&notes, now());
        assert_eq!(titles(&view.open), ["fixa", "velha", "média", "nova"]);
        assert_eq!(view.open[0].ago, "há 2 dias");
        assert_eq!(view.open[1].ago, "há 1 mês");
        assert_eq!(view.open[3].ago, "hoje");
    }

    #[test]
    fn post_its_show_the_newest_first_and_tasks_stay_out_of_them() {
        let mut notes = vec![
            note(1, NoteKind::Note, "antiga", 9),
            note(2, NoteKind::Note, "nova", 1),
            note(3, NoteKind::Note, "fixa e antiga", 30),
            note(4, NoteKind::Task, "tarefa", 1),
        ];
        notes[2].pinned = true;
        let view = view(&notes, now());
        assert_eq!(titles(&view.post_its), ["fixa e antiga", "nova", "antiga"]);
        assert_eq!(view.post_its[1].ago, "ontem");
        assert_eq!(view.post_its[2].ago, "há 1 semana");
    }

    #[test]
    fn done_tasks_leave_the_backlog_and_read_when_they_were_done() {
        let mut notes = vec![
            note(1, NoteKind::Task, "feita há tempos", 50),
            note(2, NoteKind::Task, "feita ontem", 50),
            note(3, NoteKind::Task, "por fazer", 5),
        ];
        notes[0].done = true;
        notes[0].done_at = Some((now() - Duration::days(20)).to_rfc3339());
        notes[1].done = true;
        notes[1].done_at = Some((now() - Duration::days(1)).to_rfc3339());
        let view = view(&notes, now());
        assert_eq!(titles(&view.open), ["por fazer"]);
        assert_eq!(titles(&view.done), ["feita ontem", "feita há tempos"]);
        assert_eq!(view.done[0].ago, "concluída ontem");
        assert_eq!(view.done[1].ago, "concluída há 2 semanas");
    }

    #[test]
    fn the_subtitle_counts_notes_and_open_tasks() {
        assert_eq!(view(&[], now()).subtitle, "Nada por aqui");
        let notes = vec![note(1, NoteKind::Note, "a", 0)];
        assert_eq!(
            view(&notes, now()).subtitle,
            "1 nota · sem tarefas por fazer"
        );
        let notes = vec![
            note(1, NoteKind::Note, "a", 0),
            note(2, NoteKind::Note, "b", 0),
            note(3, NoteKind::Task, "c", 0),
        ];
        assert_eq!(view(&notes, now()).subtitle, "2 notas · 1 tarefa por fazer");
    }

    #[test]
    fn the_overview_shows_at_most_five_open_tasks_and_the_total() {
        let notes: Vec<Note> = (0..8)
            .map(|i| note(i, NoteKind::Task, &format!("t{i}"), 8 - i))
            .collect();
        let view = view(&notes, now());
        let (shown, total) = overview_tasks(&view.open);
        assert_eq!((shown.len(), total), (5, 8));
        assert_eq!(titles(&shown), ["t0", "t1", "t2", "t3", "t4"]);
    }
}
