//! The yearly budget: the expected cost of each provider and the amount for the monetary fund.
//! What each owner pays is derived from it (see `condo_core::budget`), never stored.

use chrono::{Months, NaiveDate};
use condo_core::budget::{instalments, plan};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::json;

use crate::audit_events;
use crate::error::{text, ServiceError, ServiceResult};
use crate::write_tx;

const NOT_FOUND: &str = "Linha do orçamento não encontrada.";
const BAD_LABEL: &str = "A descrição deve ter entre 1 e 160 caracteres.";
const BAD_AMOUNT: &str = "Indique um montante positivo.";
const BAD_YEAR: &str = "Ano inválido.";
const NOT_EMPTY: &str = "Este ano já tem despesas no orçamento.";
const NOTHING_TO_COPY: &str = "O ano anterior não tem orçamento para copiar.";

/// One expected expense of the year.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub id: i64,
    pub provider_id: Option<i64>,
    /// The provider's current name, when the line is linked to one.
    pub provider_name: Option<String>,
    pub label: String,
    /// Cents for the whole year.
    pub amount: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Budget {
    pub year: i32,
    /// Cents set aside for the fund.
    pub fund: i64,
    /// In the order they were added.
    pub lines: Vec<Line>,
    /// When the owners' quotas were issued from it (an ISO timestamp), if they were.
    pub emitted_at: Option<String>,
}

impl Budget {
    pub fn expenses(&self) -> i64 {
        self.lines.iter().map(|l| l.amount).sum()
    }
}

/// What a person enters for one line.
#[derive(Debug, Clone)]
pub struct LineInput {
    pub provider_id: Option<i64>,
    pub label: String,
    /// Positive cents.
    pub amount: i64,
}

/// The budget of `year`; an empty one when nothing was planned yet.
pub fn get(conn: &Connection, year: i32) -> rusqlite::Result<Budget> {
    let (fund, emitted_at) = conn
        .query_row(
            "SELECT fund, emitted_at FROM budgets WHERE year = ?1",
            [year],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .unwrap_or((0, None));
    let lines = conn
        .prepare(
            "SELECT l.id, l.provider_id, p.name, l.label, l.amount
               FROM budget_lines l LEFT JOIN providers p ON p.id = l.provider_id
              WHERE l.year = ?1 ORDER BY l.id",
        )?
        .query_map([year], |row| {
            Ok(Line {
                id: row.get(0)?,
                provider_id: row.get(1)?,
                provider_name: row.get(2)?,
                label: row.get(3)?,
                amount: row.get(4)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(Budget {
        year,
        fund,
        lines,
        emitted_at,
    })
}

fn check_year(year: i32) -> ServiceResult<()> {
    if (1900..=9999).contains(&year) {
        Ok(())
    } else {
        Err(ServiceError::InvalidInput(BAD_YEAR.into()))
    }
}

/// Sets what goes into the fund this year (0 or more cents).
pub fn set_fund(conn: &mut Connection, actor_id: i64, year: i32, fund: i64) -> ServiceResult<()> {
    check_year(year)?;
    if fund < 0 {
        return Err(ServiceError::InvalidInput(
            "O fundo não pode ser negativo.".into(),
        ));
    }
    let tx = write_tx(conn)?;
    tx.execute(
        "INSERT INTO budgets (year, fund) VALUES (?1, ?2)
         ON CONFLICT (year) DO UPDATE
            SET fund = excluded.fund, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
        params![year, fund],
    )?;
    audit_events::record(
        &tx,
        actor_id,
        "budget.fund_set",
        "budget",
        i64::from(year),
        Some(&json!({ "fund": fund })),
    )?;
    tx.commit()?;
    Ok(())
}

/// Adds a line to the budget of `year`, or (with `id`) changes that line.
pub fn save_line(
    conn: &mut Connection,
    actor_id: i64,
    year: i32,
    id: Option<i64>,
    input: &LineInput,
) -> ServiceResult<i64> {
    check_year(year)?;
    let label = text(&input.label, 1, 160, BAD_LABEL)?;
    if input.amount <= 0 {
        return Err(ServiceError::InvalidInput(BAD_AMOUNT.into()));
    }
    let tx = write_tx(conn)?;
    if let Some(provider) = input.provider_id {
        let exists: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM providers WHERE id = ?1)",
            [provider],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(ServiceError::NotFound("Fornecedor não encontrado.".into()));
        }
    }
    let (line_id, action) = match id {
        Some(id) => {
            let changed = tx.execute(
                "UPDATE budget_lines SET provider_id = ?1, label = ?2, amount = ?3
                  WHERE id = ?4 AND year = ?5",
                params![input.provider_id, label, input.amount, id, year],
            )?;
            if changed == 0 {
                return Err(ServiceError::NotFound(NOT_FOUND.into()));
            }
            (id, "budget.line_updated")
        }
        None => {
            tx.execute(
                "INSERT INTO budget_lines (year, provider_id, label, amount)
                 VALUES (?1, ?2, ?3, ?4)",
                params![year, input.provider_id, label, input.amount],
            )?;
            (tx.last_insert_rowid(), "budget.line_added")
        }
    };
    audit_events::record(
        &tx,
        actor_id,
        action,
        "budget_line",
        line_id,
        Some(&json!({
            "year": year, "providerId": input.provider_id, "label": label, "amount": input.amount,
        })),
    )?;
    tx.commit()?;
    Ok(line_id)
}

pub fn delete_line(conn: &mut Connection, actor_id: i64, id: i64) -> ServiceResult<()> {
    let tx = write_tx(conn)?;
    let found: Option<(i32, String, i64)> = tx
        .query_row(
            "SELECT year, label, amount FROM budget_lines WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((year, label, amount)) = found else {
        return Err(ServiceError::NotFound(NOT_FOUND.into()));
    };
    tx.execute("DELETE FROM budget_lines WHERE id = ?1", [id])?;
    audit_events::record(
        &tx,
        actor_id,
        "budget.line_deleted",
        "budget_line",
        id,
        Some(&json!({ "year": year, "label": label, "amount": amount })),
    )?;
    tx.commit()?;
    Ok(())
}

/// Starts the budget of `year` from the previous year's: its lines and its fund. Only for a year
/// with no lines yet, so nothing already planned is overwritten. Returns how many lines it copied.
pub fn copy_from_previous(conn: &mut Connection, actor_id: i64, year: i32) -> ServiceResult<usize> {
    check_year(year)?;
    let tx = write_tx(conn)?;
    let has_lines: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM budget_lines WHERE year = ?1)",
        [year],
        |row| row.get(0),
    )?;
    if has_lines {
        return Err(ServiceError::Rejected(NOT_EMPTY.into()));
    }
    let copied = tx.execute(
        "INSERT INTO budget_lines (year, provider_id, label, amount)
         SELECT ?1, provider_id, label, amount FROM budget_lines WHERE year = ?2 ORDER BY id",
        params![year, year - 1],
    )?;
    if copied == 0 {
        return Err(ServiceError::Rejected(NOTHING_TO_COPY.into()));
    }
    tx.execute(
        "INSERT INTO budgets (year, fund)
         SELECT ?1, fund FROM budgets WHERE year = ?2
         ON CONFLICT (year) DO UPDATE
            SET fund = excluded.fund, updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
        params![year, year - 1],
    )?;
    audit_events::record(
        &tx,
        actor_id,
        "budget.copied",
        "budget",
        i64::from(year),
        Some(&json!({ "from": year - 1, "lines": copied })),
    )?;
    tx.commit()?;
    Ok(copied)
}

/// How the quotas of a budget are issued.
#[derive(Debug, Clone)]
pub struct Emission {
    /// Name of the quotas; with several instalments each is numbered ("Quota 2026 (2/4)").
    pub description: String,
    /// When the first instalment falls due; the others follow monthly.
    pub first_due: NaiveDate,
    /// 1 to 12.
    pub instalments: u32,
}

/// What an emission did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Emitted {
    pub owners: i64,
    pub charges: usize,
    /// Cents each owner was charged in all.
    pub per_owner: i64,
}

/// One owner per unit that has one today: the earliest of them, should a database upgraded from
/// before the one-owner rule hold several.
fn billed_owners(conn: &Connection) -> rusqlite::Result<Vec<(i64, i64)>> {
    conn.prepare(
        "SELECT o.person_id, o.unit_id FROM occupancies o
          WHERE o.role = 'owner' AND o.end_date IS NULL
            AND o.id = (SELECT o2.id FROM occupancies o2
                         WHERE o2.unit_id = o.unit_id AND o2.role = 'owner' AND o2.end_date IS NULL
                         ORDER BY o2.start_date, o2.id LIMIT 1)
          ORDER BY o.unit_id",
    )?
    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
    .collect()
}

/// How many owners would be billed.
pub fn owners_to_bill(conn: &Connection) -> rusqlite::Result<i64> {
    Ok(billed_owners(conn)?.len() as i64)
}

/// Issues each owner's equal share of the budget of `year` as quotas, in one step: either all of
/// them are created or none is. A budget can only be emitted once, so nobody is billed twice.
pub fn emit_quotas(
    conn: &mut Connection,
    actor_id: i64,
    year: i32,
    input: &Emission,
) -> ServiceResult<Emitted> {
    check_year(year)?;
    let description = text(
        &input.description,
        1,
        190,
        "A descrição da quota deve ter entre 1 e 190 caracteres.",
    )?;
    if !(1..=12).contains(&input.instalments) {
        return Err(ServiceError::InvalidInput(
            "Escolha entre 1 e 12 prestações.".into(),
        ));
    }
    let tx = write_tx(conn)?;
    let current = get(&tx, year)?;
    if current.emitted_at.is_some() {
        return Err(ServiceError::Conflict(
            "As quotas deste orçamento já foram emitidas.".into(),
        ));
    }
    let owners = billed_owners(&tx)?;
    if owners.is_empty() {
        return Err(ServiceError::Rejected(
            "Não há proprietários registados a quem cobrar.".into(),
        ));
    }
    let share = plan(current.expenses(), current.fund, owners.len() as i64).per_owner;
    if share <= 0 {
        return Err(ServiceError::Rejected(
            "O orçamento está vazio: não há nada a cobrar.".into(),
        ));
    }
    let parts = instalments(share, input.instalments);
    let mut charges = 0;
    for (owner_id, unit_id) in &owners {
        for (i, amount) in parts.iter().enumerate() {
            let due = input
                .first_due
                .checked_add_months(Months::new(i as u32))
                .ok_or_else(|| ServiceError::InvalidInput("Data inválida.".into()))?;
            let name = if parts.len() > 1 {
                format!("{description} ({}/{})", i + 1, parts.len())
            } else {
                description.clone()
            };
            tx.execute(
                "INSERT INTO finance_charges (owner_id, unit_id, description, due_date, amount, created_by)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![owner_id, unit_id, name, due, amount, actor_id],
            )?;
            charges += 1;
        }
    }
    tx.execute(
        "INSERT INTO budgets (year, fund, emitted_at)
         VALUES (?1, ?2, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
         ON CONFLICT (year) DO UPDATE
            SET emitted_at = excluded.emitted_at, updated_at = excluded.emitted_at",
        params![year, current.fund],
    )?;
    audit_events::record(
        &tx,
        actor_id,
        "budget.emitted",
        "budget",
        i64::from(year),
        Some(&json!({
            "owners": owners.len(), "charges": charges, "perOwner": share,
            "instalments": parts.len(), "firstDue": input.first_due.to_string(),
        })),
    )?;
    tx.commit()?;
    Ok(Emitted {
        owners: owners.len() as i64,
        charges,
        per_owner: share,
    })
}
