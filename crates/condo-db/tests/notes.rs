//! The administrator's post-its and task backlog.

use condo_core::notes::{NoteColor, NoteKind};
use condo_db::notes::{self, NoteInput};
use condo_db::{open_in_memory, users, ServiceError};
use rusqlite::Connection;

fn world() -> (Connection, i64) {
    let conn = open_in_memory().unwrap();
    let actor = users::insert(&conn, None, "notes@example.test", "hash").unwrap();
    (conn, actor)
}

fn input(kind: NoteKind, title: &str) -> NoteInput {
    NoteInput {
        kind,
        title: title.into(),
        body: "  Três propostas.  ".into(),
        color: NoteColor::Blue,
    }
}

fn audited(conn: &Connection) -> Vec<(String, String)> {
    conn.prepare("SELECT action, metadata FROM audit_events WHERE entity_type = 'note' ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn a_post_it_is_saved_trimmed_and_audited_without_its_body() {
    let (mut conn, actor) = world();
    let id = notes::create(
        &mut conn,
        actor,
        &input(NoteKind::Task, "  Pedir orçamento  "),
    )
    .unwrap();
    let all = notes::list(&conn).unwrap();
    assert_eq!(all.len(), 1);
    let note = &all[0];
    assert_eq!(note.id, id);
    assert_eq!((note.kind, note.color), (NoteKind::Task, NoteColor::Blue));
    assert_eq!(note.title, "Pedir orçamento");
    assert_eq!(note.body, "Três propostas.");
    assert!(!note.done && !note.pinned && note.done_at.is_none());

    let trail = audited(&conn);
    assert_eq!(trail.len(), 1);
    assert_eq!(trail[0].0, "note.created");
    assert!(trail[0].1.contains("Pedir orçamento"));
    assert!(
        !trail[0].1.contains("propostas"),
        "the body stays out of the audit"
    );
}

#[test]
fn a_blank_body_is_allowed_and_a_bad_title_or_body_is_refused() {
    let (mut conn, actor) = world();
    let mut blank = input(NoteKind::Note, "Só título");
    blank.body = "   ".into();
    notes::create(&mut conn, actor, &blank).unwrap();
    assert_eq!(notes::list(&conn).unwrap()[0].body, "");

    for title in ["", "   ", &"x".repeat(161)] {
        let error = notes::create(&mut conn, actor, &input(NoteKind::Note, title)).unwrap_err();
        assert!(matches!(error, ServiceError::InvalidInput(_)), "{title:?}");
    }
    let mut long = input(NoteKind::Note, "Longa");
    long.body = "y".repeat(2001);
    assert!(matches!(
        notes::create(&mut conn, actor, &long),
        Err(ServiceError::InvalidInput(_))
    ));
    long.body = "y".repeat(2000);
    notes::create(&mut conn, actor, &long).unwrap();
    // Nothing was audited for what was refused.
    assert_eq!(audited(&conn).len(), 2);
}

#[test]
fn ticking_a_task_stamps_when_and_reopening_clears_it() {
    let (mut conn, actor) = world();
    let id = notes::create(&mut conn, actor, &input(NoteKind::Task, "Pintar o hall")).unwrap();

    notes::set_done(&mut conn, actor, id, true).unwrap();
    let done = notes::list(&conn).unwrap().remove(0);
    assert!(done.done);
    let stamp = done.done_at.clone().expect("a done task has a time");

    // Ticking again keeps the first time.
    notes::set_done(&mut conn, actor, id, true).unwrap();
    assert_eq!(
        notes::list(&conn).unwrap()[0].done_at.as_deref(),
        Some(stamp.as_str())
    );

    notes::set_done(&mut conn, actor, id, false).unwrap();
    let open = notes::list(&conn).unwrap().remove(0);
    assert!(!open.done && open.done_at.is_none());

    let actions: Vec<_> = audited(&conn).into_iter().map(|a| a.0).collect();
    assert_eq!(
        actions,
        ["note.created", "note.done", "note.done", "note.reopened"]
    );
}

#[test]
fn a_plain_note_cannot_be_ticked_off() {
    let (mut conn, actor) = world();
    let id = notes::create(&mut conn, actor, &input(NoteKind::Note, "Lembrete")).unwrap();
    assert!(matches!(
        notes::set_done(&mut conn, actor, id, true),
        Err(ServiceError::Rejected(_))
    ));
    assert!(!notes::list(&conn).unwrap()[0].done);
}

#[test]
fn turning_a_done_task_into_a_note_makes_it_open_again_and_back() {
    let (mut conn, actor) = world();
    let id = notes::create(&mut conn, actor, &input(NoteKind::Task, "Rever contrato")).unwrap();
    notes::set_done(&mut conn, actor, id, true).unwrap();

    notes::update(
        &mut conn,
        actor,
        id,
        &input(NoteKind::Note, "Rever contrato"),
    )
    .unwrap();
    let note = notes::list(&conn).unwrap().remove(0);
    assert_eq!(note.kind, NoteKind::Note);
    assert!(!note.done && note.done_at.is_none());

    notes::update(
        &mut conn,
        actor,
        id,
        &input(NoteKind::Task, "Rever contrato"),
    )
    .unwrap();
    let task = notes::list(&conn).unwrap().remove(0);
    assert_eq!(task.kind, NoteKind::Task);
    assert!(!task.done, "it comes back open");
}

#[test]
fn editing_keeps_a_done_task_done_and_its_creation_time() {
    let (mut conn, actor) = world();
    let id = notes::create(&mut conn, actor, &input(NoteKind::Task, "Limpar telhado")).unwrap();
    notes::set_done(&mut conn, actor, id, true).unwrap();
    let before = notes::list(&conn).unwrap().remove(0);

    let mut edit = input(NoteKind::Task, "Limpar o telhado");
    edit.color = NoteColor::Rose;
    notes::update(&mut conn, actor, id, &edit).unwrap();
    let after = notes::list(&conn).unwrap().remove(0);
    assert_eq!(after.title, "Limpar o telhado");
    assert_eq!(after.color, NoteColor::Rose);
    assert!(after.done);
    assert_eq!(after.done_at, before.done_at);
    assert_eq!(after.created_at, before.created_at);
}

#[test]
fn pinning_and_deleting_are_audited_and_unknown_ids_are_not_found() {
    let (mut conn, actor) = world();
    let id = notes::create(&mut conn, actor, &input(NoteKind::Note, "Fixe")).unwrap();
    notes::set_pinned(&mut conn, actor, id, true).unwrap();
    assert!(notes::list(&conn).unwrap()[0].pinned);
    notes::set_pinned(&mut conn, actor, id, false).unwrap();
    assert!(!notes::list(&conn).unwrap()[0].pinned);
    notes::delete(&mut conn, actor, id).unwrap();
    assert!(notes::list(&conn).unwrap().is_empty());

    let actions: Vec<_> = audited(&conn).into_iter().map(|a| a.0).collect();
    assert_eq!(
        actions,
        [
            "note.created",
            "note.pinned",
            "note.unpinned",
            "note.deleted"
        ]
    );

    let before = audited(&conn).len();
    assert!(matches!(
        notes::delete(&mut conn, actor, id),
        Err(ServiceError::NotFound(_))
    ));
    assert!(matches!(
        notes::set_pinned(&mut conn, actor, id, true),
        Err(ServiceError::NotFound(_))
    ));
    assert!(matches!(
        notes::set_done(&mut conn, actor, id, true),
        Err(ServiceError::NotFound(_))
    ));
    assert!(matches!(
        notes::update(&mut conn, actor, id, &input(NoteKind::Note, "x")),
        Err(ServiceError::NotFound(_))
    ));
    assert_eq!(audited(&conn).len(), before, "failures leave no audit row");
}

#[test]
fn the_schema_itself_refuses_a_done_note() {
    let (conn, _) = world();
    let bad = conn.execute(
        "INSERT INTO notes (kind, title, status, done_at) VALUES ('note', 'x', 'done', '2026-01-01T00:00:00.000Z')",
        [],
    );
    assert!(bad.is_err());
    let bad = conn.execute(
        "INSERT INTO notes (kind, title, status) VALUES ('task', 'x', 'done')",
        [],
    );
    assert!(bad.is_err(), "done needs a time");
}
