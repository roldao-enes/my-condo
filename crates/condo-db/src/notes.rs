//! The administrator's post-its and task backlog. A note is a free-form post-it; a task is a
//! post-it that can be ticked off. They belong to the condominium, not to a year.
//!
//! The audit trail records the kind and the title, never the body.

use condo_core::notes::{NoteColor, NoteKind};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::json;

use crate::audit_events;
use crate::error::{text, ServiceError, ServiceResult};
use crate::write_tx;

pub const MAX_TITLE_CHARS: usize = 160;
pub const MAX_BODY_CHARS: usize = 2000;

const NOT_FOUND: &str = "Nota não encontrada.";
const NOT_A_TASK: &str = "Só as tarefas podem ser concluídas.";

/// What a person types about a post-it.
#[derive(Debug, Clone)]
pub struct NoteInput {
    pub kind: NoteKind,
    pub title: String,
    /// May be blank.
    pub body: String,
    pub color: NoteColor,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub id: i64,
    pub kind: NoteKind,
    pub title: String,
    pub body: String,
    pub color: NoteColor,
    pub done: bool,
    pub pinned: bool,
    /// Stored instants (RFC 3339, UTC).
    pub created_at: String,
    pub updated_at: String,
    pub done_at: Option<String>,
}

struct Checked {
    kind: NoteKind,
    title: String,
    body: Option<String>,
    color: NoteColor,
}

fn check(input: &NoteInput) -> ServiceResult<Checked> {
    let title = text(
        &input.title,
        1,
        MAX_TITLE_CHARS,
        "O título deve ter entre 1 e 160 caracteres.",
    )?;
    let body = input.body.trim();
    if body.chars().count() > MAX_BODY_CHARS {
        return Err(ServiceError::InvalidInput(
            "O texto não pode ter mais de 2000 caracteres.".into(),
        ));
    }
    Ok(Checked {
        kind: input.kind,
        title,
        body: Some(body.to_owned()).filter(|b| !b.is_empty()),
        color: input.color,
    })
}

fn audit_details(note: &Checked) -> serde_json::Value {
    json!({ "kind": note.kind.as_str(), "title": note.title })
}

pub fn create(conn: &mut Connection, actor_id: i64, input: &NoteInput) -> ServiceResult<i64> {
    let note = check(input)?;
    let tx = write_tx(conn)?;
    tx.execute(
        "INSERT INTO notes (kind, title, body, color) VALUES (?1, ?2, ?3, ?4)",
        params![
            note.kind.as_str(),
            note.title,
            note.body,
            note.color.as_str()
        ],
    )?;
    let id = tx.last_insert_rowid();
    audit_events::record(
        &tx,
        actor_id,
        "note.created",
        "note",
        id,
        Some(&audit_details(&note)),
    )?;
    tx.commit()?;
    Ok(id)
}

/// Saves the content of a post-it. Turning a task into a note drops its done state (a note is
/// never done); turning a note into a task makes it an open one.
pub fn update(
    conn: &mut Connection,
    actor_id: i64,
    id: i64,
    input: &NoteInput,
) -> ServiceResult<()> {
    let note = check(input)?;
    let tx = write_tx(conn)?;
    let changed = tx.execute(
        "UPDATE notes
            SET kind = ?1, title = ?2, body = ?3, color = ?4,
                status = CASE WHEN ?1 = 'task' THEN status ELSE 'open' END,
                done_at = CASE WHEN ?1 = 'task' THEN done_at ELSE NULL END,
                updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
          WHERE id = ?5",
        params![
            note.kind.as_str(),
            note.title,
            note.body,
            note.color.as_str(),
            id
        ],
    )?;
    if changed == 0 {
        return Err(ServiceError::NotFound(NOT_FOUND.into()));
    }
    audit_events::record(
        &tx,
        actor_id,
        "note.updated",
        "note",
        id,
        Some(&audit_details(&note)),
    )?;
    tx.commit()?;
    Ok(())
}

/// Ticks a task off, or reopens it. Ticking one that is done already changes nothing.
pub fn set_done(conn: &mut Connection, actor_id: i64, id: i64, done: bool) -> ServiceResult<()> {
    let tx = write_tx(conn)?;
    let (kind, title) = identify(&tx, id)?;
    if kind != NoteKind::Task {
        return Err(ServiceError::Rejected(NOT_A_TASK.into()));
    }
    tx.execute(
        "UPDATE notes
            SET status = ?1,
                done_at = CASE
                  WHEN ?2 THEN coalesce(done_at, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
                  ELSE NULL END,
                updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
          WHERE id = ?3",
        params![if done { "done" } else { "open" }, done, id],
    )?;
    audit_events::record(
        &tx,
        actor_id,
        if done { "note.done" } else { "note.reopened" },
        "note",
        id,
        Some(&json!({ "kind": kind.as_str(), "title": title })),
    )?;
    tx.commit()?;
    Ok(())
}

pub fn set_pinned(
    conn: &mut Connection,
    actor_id: i64,
    id: i64,
    pinned: bool,
) -> ServiceResult<()> {
    let tx = write_tx(conn)?;
    let (kind, title) = identify(&tx, id)?;
    tx.execute(
        "UPDATE notes SET pinned = ?1, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
          WHERE id = ?2",
        params![pinned, id],
    )?;
    audit_events::record(
        &tx,
        actor_id,
        if pinned {
            "note.pinned"
        } else {
            "note.unpinned"
        },
        "note",
        id,
        Some(&json!({ "kind": kind.as_str(), "title": title })),
    )?;
    tx.commit()?;
    Ok(())
}

pub fn delete(conn: &mut Connection, actor_id: i64, id: i64) -> ServiceResult<()> {
    let tx = write_tx(conn)?;
    let (kind, title) = identify(&tx, id)?;
    tx.execute("DELETE FROM notes WHERE id = ?1", [id])?;
    audit_events::record(
        &tx,
        actor_id,
        "note.deleted",
        "note",
        id,
        Some(&json!({ "kind": kind.as_str(), "title": title })),
    )?;
    tx.commit()?;
    Ok(())
}

fn identify(conn: &Connection, id: i64) -> ServiceResult<(NoteKind, String)> {
    let found: Option<(String, String)> = conn
        .query_row("SELECT kind, title FROM notes WHERE id = ?1", [id], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    let (kind, title) = found.ok_or_else(|| ServiceError::NotFound(NOT_FOUND.into()))?;
    let kind = NoteKind::parse(&kind).ok_or_else(|| {
        ServiceError::Database(rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            format!("unknown value {kind:?}").into(),
        ))
    })?;
    Ok((kind, title))
}

/// Every post-it, oldest first. How they are grouped and ordered on screen is up to the caller.
pub fn list(conn: &Connection) -> rusqlite::Result<Vec<Note>> {
    let unknown = |index: usize, value: &str| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            format!("unknown value {value:?}").into(),
        )
    };
    conn.prepare(
        "SELECT id, kind, title, body, color, status, pinned, created_at, updated_at, done_at
           FROM notes ORDER BY created_at, id",
    )?
    .query_map([], |row| {
        let (kind, color, status): (String, String, String) =
            (row.get(1)?, row.get(4)?, row.get(5)?);
        Ok(Note {
            id: row.get(0)?,
            kind: NoteKind::parse(&kind).ok_or_else(|| unknown(1, &kind))?,
            title: row.get(2)?,
            body: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
            color: NoteColor::parse(&color).ok_or_else(|| unknown(4, &color))?,
            done: status == "done",
            pinned: row.get(6)?,
            created_at: row.get(7)?,
            updated_at: row.get(8)?,
            done_at: row.get(9)?,
        })
    })?
    .collect()
}
