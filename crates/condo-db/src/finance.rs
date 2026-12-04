//! Bank statements, links from movements to providers and owners, owner quotas (charges) and the
//! statement names that make those links automatic. Ported from `app/finances/finance_service.ts`.
//!
//! Money is integer EUR cents. Every mutation is one `BEGIN IMMEDIATE` transaction that also
//! writes its `audit_events` row, so it commits or rolls back as a unit.

use std::collections::HashMap;

use chrono::NaiveDate;
use condo_core::balances::{Charge, Credit};
use condo_core::locale::collate_pt;
use condo_core::names::{match_name, normalize_name, LinkName, LinkTarget, MatchType};
use condo_core::report::BankTransaction;
use condo_core::statement::parse_statement;
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::audit_events;
use crate::error::{text, ServiceError, ServiceResult};
use crate::write_tx;

pub const MAX_STATEMENT_BYTES: usize = 2 * 1024 * 1024;
/// Description of every opening-balance charge.
pub const OPENING_DESCRIPTION: &str = "Saldo transitado de anos anteriores";
/// The day before year 0 (2026): carried-over debt falls due then, so it belongs to no year the
/// app manages, is always the oldest charge and is overdue from the first day.
pub const OPENING_DUE_DATE: &str = "2025-12-31";
/// Same ceiling as one bank movement (FIN-5).
const MAX_OPENING_BALANCE: i64 = 2_000_000_000;
const NO_RELATIONSHIP: &str = "A pessoa indicada não é proprietária desta fração.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportSummary {
    pub imported: usize,
    pub skipped: usize,
}

fn newest_first(rows: &[condo_core::statement::StatementRow]) -> bool {
    // Look at the first pair of rows on different dates; if the order is only same-day, use the
    // running balance to tell which row came first.
    match (1..rows.len()).find(|&i| rows[i].date != rows[i - 1].date) {
        Some(i) => rows[i].date < rows[i - 1].date,
        None => rows.len() > 1 && rows[1].balance + rows[0].amount == rows[0].balance,
    }
}

fn sha256_hex(input: &str) -> String {
    Sha256::digest(input.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn load_names(conn: &Connection) -> rusqlite::Result<Vec<LinkName>> {
    conn.prepare("SELECT id, pattern, match_type, provider_id, owner_id, unit_id FROM link_names")?
        .query_map([], name_from_row)?
        .collect()
}

/// Columns: id, pattern, match type, provider, owner, unit.
fn name_from_row(row: &Row) -> rusqlite::Result<LinkName> {
    let provider: Option<i64> = row.get(3)?;
    let owner: Option<i64> = row.get(4)?;
    let unit: Option<i64> = row.get(5)?;
    let target = match (provider, owner, unit) {
        (Some(provider), _, _) => LinkTarget::Provider(provider),
        (None, Some(owner_id), Some(unit_id)) => LinkTarget::Owner { owner_id, unit_id },
        _ => {
            return Err(rusqlite::Error::FromSqlConversionFailure(
                3,
                rusqlite::types::Type::Null,
                "a name that stands for nothing".into(),
            ))
        }
    };
    Ok(LinkName {
        id: row.get(0)?,
        pattern: row.get(1)?,
        match_type: enum_column(row, 2, MatchType::parse)?,
        target,
    })
}

fn enum_column<T>(row: &Row, index: usize, parse: fn(&str) -> Option<T>) -> rusqlite::Result<T> {
    let value: String = row.get(index)?;
    parse(&value).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            format!("unknown value {value:?}").into(),
        )
    })
}

/// Imports a bank statement atomically. Rows already imported (same fingerprint) are skipped,
/// so overlapping statements and re-imports are safe; the whole file is validated before any write.
pub fn import_statement(
    conn: &mut Connection,
    actor_id: i64,
    content: &str,
) -> ServiceResult<ImportSummary> {
    if content.len() > MAX_STATEMENT_BYTES {
        return Err(ServiceError::InvalidInput(
            "Selecione um ficheiro CSV válido (máx. 2 MB).".into(),
        ));
    }
    let mut rows = parse_statement(content)?;
    if newest_first(&rows) {
        rows.reverse();
    }

    let tx = write_tx(conn)?;
    let names = load_names(&tx)?;
    let mut occurrences: HashMap<String, u32> = HashMap::new();
    let mut imported = 0;
    {
        let mut insert = tx.prepare(
            "INSERT INTO finance_transactions
               (fingerprint, date, value_date, description, amount, balance, imported_by,
                provider_id, owner_id, unit_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT (fingerprint) DO NOTHING",
        )?;
        for row in &rows {
            // The occurrence index keeps genuinely repeated identical rows distinct within a file.
            let key = json!([
                row.date.to_string(),
                row.value_date.to_string(),
                row.description,
                row.amount,
                row.balance
            ])
            .to_string();
            let occurrence = occurrences.entry(key.clone()).or_insert(0);
            *occurrence += 1;
            let target = match_name(&row.description, row.amount, &names).map(|n| n.target);
            imported += insert.execute(params![
                sha256_hex(&format!("{key}:{occurrence}")),
                row.date,
                row.value_date,
                row.description,
                row.amount,
                row.balance,
                actor_id,
                match target {
                    Some(LinkTarget::Provider(id)) => Some(id),
                    _ => None,
                },
                match target {
                    Some(LinkTarget::Owner { owner_id, .. }) => Some(owner_id),
                    _ => None,
                },
                match target {
                    Some(LinkTarget::Owner { unit_id, .. }) => Some(unit_id),
                    _ => None,
                },
            ])?;
        }
    }
    let skipped = rows.len() - imported;
    audit_events::record(
        &tx,
        actor_id,
        "finance.imported",
        "statement",
        0,
        Some(&json!({ "imported": imported, "skipped": skipped })),
    )?;
    tx.commit()?;
    Ok(ImportSummary { imported, skipped })
}

// --- Reading -----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransactionView {
    pub id: i64,
    pub date: NaiveDate,
    pub value_date: NaiveDate,
    pub description: String,
    pub amount: i64,
    pub balance: i64,
    /// The provider an expense was paid to.
    pub provider_id: Option<i64>,
    pub provider_name: Option<String>,
    pub owner_id: Option<i64>,
    pub unit_id: Option<i64>,
    pub owner_name: Option<String>,
    pub unit_label: Option<String>,
    /// The accounts a split income came from, with what each paid. Empty for every other
    /// movement: an income linked to one account has its owner and unit above instead.
    pub shares: Vec<ShareView>,
}

/// What one account paid of a split income.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareView {
    pub owner_id: i64,
    pub unit_id: i64,
    pub owner_name: String,
    pub unit_label: String,
    pub amount: i64,
}

impl TransactionView {
    /// An income is identified when it is linked to one account or split between several.
    pub fn is_identified(&self) -> bool {
        self.owner_id.is_some() || !self.shares.is_empty()
    }

    pub fn is_split(&self) -> bool {
        !self.shares.is_empty()
    }

    /// The shape the financial report works with.
    pub fn to_bank_transaction(&self) -> BankTransaction {
        BankTransaction {
            id: self.id,
            date: self.date,
            value_date: self.value_date,
            description: self.description.clone(),
            amount: self.amount,
            balance: self.balance,
            provider_name: self.provider_name.clone(),
            account: self.owner_id.zip(self.unit_id),
            shares: self
                .shares
                .iter()
                .map(|s| (s.owner_id, s.unit_id, s.amount))
                .collect(),
        }
    }
}

/// An owner of a unit, for pickers (distinct over all ownerships, past and present).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub owner_id: i64,
    pub unit_id: i64,
    pub name: String,
    pub unit_label: String,
}

/// A name in the bank statement and who it stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameView {
    pub name: LinkName,
    pub provider_name: Option<String>,
    pub owner_name: Option<String>,
    pub unit_label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinanceData {
    /// Newest first.
    pub transactions: Vec<TransactionView>,
    /// By due date.
    pub charges: Vec<Charge>,
    /// Income linked to an account, oldest first.
    pub credits: Vec<Credit>,
    pub accounts: Vec<Account>,
    pub names: Vec<NameView>,
}

/// The years that have any bank movement, quota or announcement, oldest first. An opening
/// balance (dated the day before year 0) does not make a year of its own.
pub fn years(conn: &Connection) -> rusqlite::Result<Vec<i32>> {
    conn.prepare(
        "SELECT DISTINCT CAST(substr(d, 1, 4) AS INTEGER) AS y FROM (
           SELECT date AS d FROM finance_transactions
           UNION ALL SELECT due_date FROM finance_charges WHERE opening = 0
           UNION ALL SELECT created_at FROM announcements
         ) ORDER BY y",
    )?
    .query_map([], |row| row.get(0))?
    .collect()
}

/// Every charge (by due date) and every income linked to an account.
pub fn ledger(conn: &Connection) -> rusqlite::Result<(Vec<Charge>, Vec<Credit>)> {
    let charges = conn
        .prepare(
            "SELECT c.id, c.owner_id, c.unit_id, r.name, u.label, c.description, c.due_date,
                    CASE c.credit WHEN 1 THEN -c.amount ELSE c.amount END
               FROM finance_charges c
               JOIN people r ON r.id = c.owner_id
               JOIN units u ON u.id = c.unit_id
              ORDER BY c.due_date, c.id",
        )?
        .query_map([], |row| {
            Ok(Charge {
                id: row.get(0)?,
                owner_id: row.get(1)?,
                unit_id: row.get(2)?,
                name: row.get(3)?,
                unit_label: row.get(4)?,
                description: row.get(5)?,
                due_date: row.get(6)?,
                amount: row.get(7)?,
            })
        })?
        .collect::<Result<_, _>>()?;

    let credits = conn
        .prepare(
            "SELECT owner_id, unit_id, amount, date, id FROM (
               SELECT owner_id, unit_id, amount, date, id FROM finance_transactions
                WHERE amount > 0 AND owner_id IS NOT NULL AND unit_id IS NOT NULL
               UNION ALL
               SELECT s.owner_id, s.unit_id, s.amount, t.date, t.id
                 FROM finance_income_shares s JOIN finance_transactions t ON t.id = s.transaction_id)
              ORDER BY date, id, owner_id, unit_id",
        )?
        .query_map([], |row| {
            Ok(Credit {
                owner_id: row.get(0)?,
                unit_id: row.get(1)?,
                amount: row.get(2)?,
            })
        })?
        .collect::<Result<_, _>>()?;

    Ok((charges, credits))
}

pub fn list(conn: &Connection) -> rusqlite::Result<FinanceData> {
    let transactions = conn
        .prepare(
            "SELECT t.id, t.date, t.value_date, t.description, t.amount, t.balance,
                    t.provider_id, v.name, t.owner_id, t.unit_id, r.name, u.label
               FROM finance_transactions t
               LEFT JOIN providers v ON v.id = t.provider_id
               LEFT JOIN people r ON r.id = t.owner_id
               LEFT JOIN units u ON u.id = t.unit_id
              ORDER BY t.date DESC, t.id DESC",
        )?
        .query_map([], |row| {
            Ok(TransactionView {
                id: row.get(0)?,
                date: row.get(1)?,
                value_date: row.get(2)?,
                description: row.get(3)?,
                amount: row.get(4)?,
                balance: row.get(5)?,
                provider_id: row.get(6)?,
                provider_name: row.get(7)?,
                owner_id: row.get(8)?,
                unit_id: row.get(9)?,
                owner_name: row.get(10)?,
                unit_label: row.get(11)?,
                shares: Vec::new(),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut transactions = transactions;
    let mut shares: std::collections::HashMap<i64, Vec<ShareView>> =
        std::collections::HashMap::new();
    for (transaction_id, share) in conn
        .prepare(
            "SELECT s.transaction_id, s.owner_id, s.unit_id, r.name, u.label, s.amount
               FROM finance_income_shares s
               JOIN people r ON r.id = s.owner_id
               JOIN units u ON u.id = s.unit_id
              ORDER BY s.transaction_id, s.id",
        )?
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                ShareView {
                    owner_id: row.get(1)?,
                    unit_id: row.get(2)?,
                    owner_name: row.get(3)?,
                    unit_label: row.get(4)?,
                    amount: row.get(5)?,
                },
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?
    {
        shares.entry(transaction_id).or_default().push(share);
    }
    for t in &mut transactions {
        t.shares = shares.remove(&t.id).unwrap_or_default();
    }

    let (charges, credits) = ledger(conn)?;

    let mut accounts: Vec<Account> = conn
        .prepare(
            "SELECT DISTINCT o.person_id, o.unit_id, r.name, u.label
               FROM occupancies o
               JOIN people r ON r.id = o.person_id
               JOIN units u ON u.id = o.unit_id
              WHERE o.role = 'owner'",
        )?
        .query_map([], |row| {
            Ok(Account {
                owner_id: row.get(0)?,
                unit_id: row.get(1)?,
                name: row.get(2)?,
                unit_label: row.get(3)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    accounts.sort_by(|a, b| {
        collate_pt(&a.name, &b.name).then_with(|| collate_pt(&a.unit_label, &b.unit_label))
    });

    let mut names: Vec<NameView> = conn
        .prepare(
            "SELECT n.id, n.pattern, n.match_type, n.provider_id, n.owner_id, n.unit_id,
                    p.name, r.name, u.label
               FROM link_names n
               LEFT JOIN providers p ON p.id = n.provider_id
               LEFT JOIN people r ON r.id = n.owner_id
               LEFT JOIN units u ON u.id = n.unit_id",
        )?
        .query_map([], |row| {
            Ok(NameView {
                name: name_from_row(row)?,
                provider_name: row.get(6)?,
                owner_name: row.get(7)?,
                unit_label: row.get(8)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    names.sort_by(|a, b| {
        let who = |n: &NameView| {
            n.provider_name
                .clone()
                .or_else(|| n.owner_name.clone())
                .unwrap_or_default()
        };
        collate_pt(&who(a), &who(b)).then_with(|| collate_pt(&a.name.pattern, &b.name.pattern))
    });

    Ok(FinanceData {
        transactions,
        charges,
        credits,
        accounts,
        names,
    })
}

// --- Statement names ---------------------------------------------------------------------

/// A name in the bank statement and who it stands for.
#[derive(Debug, Clone)]
pub struct NameInput {
    /// Free text; it is normalized before it is stored or matched.
    pub pattern: String,
    pub match_type: MatchType,
    pub target: LinkTarget,
}

fn account_exists(tx: &Transaction, owner_id: i64, unit_id: i64) -> rusqlite::Result<bool> {
    tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM occupancies
                         WHERE person_id = ?1 AND unit_id = ?2 AND role = 'owner')",
        [owner_id, unit_id],
        |row| row.get(0),
    )
}

/// The person must be (or have been) the owner of the unit: only owners hold an account.
fn validate_account(
    tx: &Transaction,
    owner_id: Option<i64>,
    unit_id: Option<i64>,
) -> ServiceResult<()> {
    match (owner_id, unit_id) {
        (Some(owner), Some(unit)) if owner > 0 && unit > 0 => {
            if account_exists(tx, owner, unit)? {
                return Ok(());
            }
            Err(ServiceError::Rejected(NO_RELATIONSHIP.into()))
        }
        _ => Err(ServiceError::Rejected(NO_RELATIONSHIP.into())),
    }
}

/// Applies the saved names to movements nobody has linked yet: expenses with no provider and
/// income not yet tied to an owner. What a person linked or identified by hand is never touched.
/// Returns how many movements were linked.
fn relink(tx: &Transaction) -> rusqlite::Result<usize> {
    let names = load_names(tx)?;
    let pending: Vec<(i64, String, i64)> = tx
        .prepare(
            "SELECT id, description, amount FROM finance_transactions
              WHERE (amount < 0 AND provider_id IS NULL)
                 OR (amount > 0 AND owner_id IS NULL
                     AND NOT EXISTS (SELECT 1 FROM finance_income_shares s
                                      WHERE s.transaction_id = finance_transactions.id))",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<_, _>>()?;
    let mut linked = 0;
    for (id, description, amount) in pending {
        let Some(name) = match_name(&description, amount, &names) else {
            continue;
        };
        linked += match name.target {
            LinkTarget::Owner { owner_id, unit_id } => tx.execute(
                "UPDATE finance_transactions SET owner_id = ?1, unit_id = ?2 WHERE id = ?3",
                params![owner_id, unit_id, id],
            )?,
            LinkTarget::Provider(provider) => tx.execute(
                "UPDATE finance_transactions SET provider_id = ?1 WHERE id = ?2",
                params![provider, id],
            )?,
        };
    }
    Ok(linked)
}

/// Creates or updates a name. Saving a name that already stands for a provider (or an account)
/// moves it to the one given.
pub(crate) fn write_name(
    tx: &Transaction,
    actor_id: i64,
    input: &NameInput,
    id: Option<i64>,
) -> ServiceResult<i64> {
    let pattern = normalize_name(&input.pattern);
    let length = pattern.chars().count();
    if !(3..=500).contains(&length) {
        return Err(ServiceError::Rejected(
            "Indique um nome com pelo menos 3 caracteres.".into(),
        ));
    }
    let (provider_id, owner_id, unit_id) = match input.target {
        LinkTarget::Provider(provider) => {
            let exists: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM providers WHERE id = ?1)",
                [provider],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(ServiceError::NotFound("Fornecedor não encontrado.".into()));
            }
            (Some(provider), None, None)
        }
        LinkTarget::Owner { owner_id, unit_id } => {
            validate_account(tx, Some(owner_id), Some(unit_id))?;
            (None, Some(owner_id), Some(unit_id))
        }
    };

    let name_id: i64 = match id {
        Some(id) => tx
            .query_row(
                "UPDATE link_names
                    SET pattern = ?1, match_type = ?2, provider_id = ?3, owner_id = ?4, unit_id = ?5
                  WHERE id = ?6 RETURNING id",
                params![
                    pattern,
                    input.match_type.as_str(),
                    provider_id,
                    owner_id,
                    unit_id,
                    id
                ],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| ServiceError::NotFound("Nome não encontrado.".into()))?,
        None => {
            let conflict = if provider_id.is_some() {
                "ON CONFLICT (pattern, match_type) WHERE provider_id IS NOT NULL"
            } else {
                "ON CONFLICT (pattern, match_type) WHERE provider_id IS NULL"
            };
            tx.query_row(
                &format!(
                    "INSERT INTO link_names
                       (pattern, match_type, provider_id, owner_id, unit_id, created_by)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     {conflict} DO UPDATE SET
                       provider_id = excluded.provider_id, owner_id = excluded.owner_id,
                       unit_id = excluded.unit_id
                     RETURNING id"
                ),
                params![
                    pattern,
                    input.match_type.as_str(),
                    provider_id,
                    owner_id,
                    unit_id,
                    actor_id
                ],
                |row| row.get(0),
            )?
        }
    };
    let linked = relink(tx)?;
    audit_events::record(
        tx,
        actor_id,
        "finance.name_saved",
        "link_name",
        name_id,
        Some(&json!({
            "pattern": pattern, "match_type": input.match_type.as_str(),
            "provider_id": provider_id, "owner_id": owner_id, "unit_id": unit_id,
            "linked": linked,
        })),
    )?;
    Ok(name_id)
}

pub fn save_name(
    conn: &mut Connection,
    actor_id: i64,
    input: &NameInput,
    id: Option<i64>,
) -> ServiceResult<i64> {
    let tx = write_tx(conn)?;
    let name_id = write_name(&tx, actor_id, input, id)?;
    tx.commit()?;
    Ok(name_id)
}

/// How a name is shown in a confirmation: what it matches in the statement.
pub fn name_label(conn: &Connection, id: i64) -> Option<String> {
    conn.query_row(
        "SELECT pattern FROM link_names WHERE id = ?1",
        [id],
        |row| row.get(0),
    )
    .ok()
}

/// Removes a name. Movements it linked keep their links.
pub fn delete_name(conn: &mut Connection, actor_id: i64, id: i64) -> ServiceResult<()> {
    let tx = write_tx(conn)?;
    let name: Option<serde_json::Value> = tx
        .query_row(
            "SELECT json_object('id', id, 'pattern', pattern, 'match_type', match_type,
                    'provider_id', provider_id, 'owner_id', owner_id, 'unit_id', unit_id,
                    'created_by', created_by)
               FROM link_names WHERE id = ?1",
            [id],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .and_then(|raw| serde_json::from_str(&raw).ok());
    let Some(name) = name else {
        return Err(ServiceError::NotFound("Nome não encontrado.".into()));
    };
    tx.execute("DELETE FROM link_names WHERE id = ?1", [id])?;
    audit_events::record(
        &tx,
        actor_id,
        "finance.name_deleted",
        "link_name",
        id,
        Some(&name),
    )?;
    tx.commit()?;
    Ok(())
}

/// Links an expense to the provider it was paid to, or (with `None`) unlinks it. With `remember`,
/// its bank name is also saved as an exact tag of that provider, so future imports link it on
/// their own.
pub fn link_provider(
    conn: &mut Connection,
    actor_id: i64,
    transaction_id: i64,
    provider_id: Option<i64>,
    remember: bool,
) -> ServiceResult<()> {
    let tx = write_tx(conn)?;
    let description: Option<String> = tx
        .query_row(
            "SELECT description FROM finance_transactions WHERE id = ?1 AND amount < 0",
            [transaction_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(description) = description else {
        return Err(ServiceError::NotFound("Despesa não encontrada.".into()));
    };
    if let Some(id) = provider_id {
        let exists: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM providers WHERE id = ?1)",
            [id],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(ServiceError::NotFound("Fornecedor não encontrado.".into()));
        }
    }
    let name_id = match (provider_id, remember) {
        (Some(provider), true) => Some(write_name(
            &tx,
            actor_id,
            &NameInput {
                pattern: description,
                match_type: MatchType::Exact,
                target: LinkTarget::Provider(provider),
            },
            None,
        )?),
        _ => None,
    };
    tx.execute(
        "UPDATE finance_transactions SET provider_id = ?1 WHERE id = ?2 AND amount < 0",
        params![provider_id, transaction_id],
    )?;
    audit_events::record(
        &tx,
        actor_id,
        "finance.provider_linked",
        "transaction",
        transaction_id,
        Some(&json!({ "providerId": provider_id, "nameId": name_id })),
    )?;
    tx.commit()?;
    Ok(())
}

/// An expense that looks like another one: same name in the statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimilarExpense {
    pub id: i64,
    pub amount: i64,
}

/// Other expenses with no provider whose bank name is the same as `transaction_id`'s (compared
/// the way tags are: ignoring case, accents, punctuation and spacing).
pub fn similar_unlinked_expenses(
    conn: &Connection,
    transaction_id: i64,
) -> rusqlite::Result<Vec<SimilarExpense>> {
    let Some(description) = conn
        .query_row(
            "SELECT description FROM finance_transactions WHERE id = ?1 AND amount < 0",
            [transaction_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?
    else {
        return Ok(Vec::new());
    };
    let name = normalize_name(&description);
    let candidates: Vec<(i64, String, i64)> = conn
        .prepare(
            "SELECT id, description, amount FROM finance_transactions
              WHERE amount < 0 AND provider_id IS NULL AND id <> ?1 ORDER BY date, id",
        )?
        .query_map([transaction_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<Result<_, _>>()?;
    Ok(candidates
        .into_iter()
        .filter(|(_, description, _)| normalize_name(description) == name)
        .map(|(id, _, amount)| SimilarExpense { id, amount })
        .collect())
}

/// Links several expenses to a provider in one step. Only expenses that have no provider yet are
/// touched; returns how many were linked.
pub fn link_provider_many(
    conn: &mut Connection,
    actor_id: i64,
    transaction_ids: &[i64],
    provider_id: i64,
) -> ServiceResult<usize> {
    let tx = write_tx(conn)?;
    let exists: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM providers WHERE id = ?1)",
        [provider_id],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(ServiceError::NotFound("Fornecedor não encontrado.".into()));
    }
    let mut linked = Vec::new();
    for id in transaction_ids {
        let changed = tx.execute(
            "UPDATE finance_transactions SET provider_id = ?1
              WHERE id = ?2 AND amount < 0 AND provider_id IS NULL",
            params![provider_id, id],
        )?;
        if changed > 0 {
            linked.push(*id);
        }
    }
    audit_events::record(
        &tx,
        actor_id,
        "finance.providers_linked",
        "provider",
        provider_id,
        Some(&json!({ "transactionIds": linked })),
    )?;
    tx.commit()?;
    Ok(linked.len())
}

// --- Charges ----------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct NewCharge {
    pub owner_id: i64,
    pub unit_id: i64,
    pub description: String,
    pub due_date: NaiveDate,
    /// Positive cents.
    pub amount: i64,
}

pub fn create_charge(
    conn: &mut Connection,
    actor_id: i64,
    input: &NewCharge,
) -> ServiceResult<i64> {
    let description = text(
        &input.description,
        1,
        200,
        "A descrição da quota deve ter entre 1 e 200 caracteres.",
    )?;
    if input.amount <= 0 {
        return Err(ServiceError::InvalidInput(
            "Indique um montante positivo e uma data válida.".into(),
        ));
    }
    let tx = write_tx(conn)?;
    if !account_exists(&tx, input.owner_id, input.unit_id)? {
        return Err(ServiceError::Rejected(NO_RELATIONSHIP.into()));
    }
    tx.execute(
        "INSERT INTO finance_charges (owner_id, unit_id, description, due_date, amount, created_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            input.owner_id,
            input.unit_id,
            description,
            input.due_date,
            input.amount,
            actor_id
        ],
    )?;
    let charge_id = tx.last_insert_rowid();
    audit_events::record(
        &tx,
        actor_id,
        "finance.charged",
        "charge",
        charge_id,
        Some(&json!({
            "ownerId": input.owner_id, "unitId": input.unit_id, "description": description,
            "dueDate": input.due_date.to_string(), "amount": input.amount,
        })),
    )?;
    tx.commit()?;
    Ok(charge_id)
}

/// Records (or corrects) what an account owed, or was owed, when the app took over: positive
/// `amount` cents of debt, negative of credit (an owner who had paid ahead). It is one charge,
/// flagged as the opening balance and due on [`OPENING_DUE_DATE`], so income covers a debt
/// oldest first, reaching it before any later quota, and it is overdue from the start. A credit
/// is held as a positive amount with `credit = 1` and adds to what covers the account's quotas.
///
/// There is one per account. Setting it again changes the amount (and may turn a debt into a
/// credit or back). **Zero is allowed**: the account carries nothing over, so an existing opening
/// charge is removed (audited as cleared) and, with none, nothing is written. Returns the charge
/// id, or `None` for a zero balance.
pub fn set_opening_balance(
    conn: &mut Connection,
    actor_id: i64,
    owner_id: i64,
    unit_id: i64,
    amount: i64,
) -> ServiceResult<Option<i64>> {
    if amount.abs() > MAX_OPENING_BALANCE {
        return Err(ServiceError::InvalidInput(
            "Indique um saldo transitado até 20.000.000,00 € (negativo se o proprietário tem crédito)."
                .into(),
        ));
    }
    let credit = i64::from(amount < 0);
    let cents = amount.abs();
    let tx = write_tx(conn)?;
    if !account_exists(&tx, owner_id, unit_id)? {
        return Err(ServiceError::Rejected(NO_RELATIONSHIP.into()));
    }
    let existing: Option<(i64, i64, i64)> = tx
        .query_row(
            "SELECT id, amount, credit FROM finance_charges
              WHERE owner_id = ?1 AND unit_id = ?2 AND opening = 1",
            [owner_id, unit_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    if amount == 0 {
        if let Some((id, previous, previous_credit)) = existing {
            tx.execute("DELETE FROM finance_charges WHERE id = ?1", [id])?;
            audit_events::record(
                &tx,
                actor_id,
                "finance.opening_balance_cleared",
                "charge",
                id,
                Some(&json!({
                    "ownerId": owner_id, "unitId": unit_id,
                    "previousAmount": if previous_credit == 1 { -previous } else { previous },
                })),
            )?;
        }
        tx.commit()?;
        return Ok(None);
    }
    let charge_id = match existing {
        Some((id, previous, previous_credit)) => {
            tx.execute(
                "UPDATE finance_charges SET amount = ?1, credit = ?2 WHERE id = ?3",
                params![cents, credit, id],
            )?;
            let signed = |credit: i64, cents: i64| if credit == 1 { -cents } else { cents };
            audit_events::record(
                &tx,
                actor_id,
                "finance.opening_balance_changed",
                "charge",
                id,
                Some(&json!({
                    "ownerId": owner_id, "unitId": unit_id,
                    "previousAmount": signed(previous_credit, previous), "amount": amount,
                })),
            )?;
            id
        }
        None => {
            tx.execute(
                "INSERT INTO finance_charges
                   (owner_id, unit_id, description, due_date, amount, created_by, opening, credit)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1, ?7)",
                params![
                    owner_id,
                    unit_id,
                    OPENING_DESCRIPTION,
                    OPENING_DUE_DATE,
                    cents,
                    actor_id,
                    credit
                ],
            )?;
            let id = tx.last_insert_rowid();
            audit_events::record(
                &tx,
                actor_id,
                "finance.opening_balance_set",
                "charge",
                id,
                Some(&json!({ "ownerId": owner_id, "unitId": unit_id, "amount": amount })),
            )?;
            id
        }
    };
    tx.commit()?;
    Ok(Some(charge_id))
}

/// Sets (or, with `None`/`None`, clears) which owner and unit an income movement came from.
pub fn identify(
    conn: &mut Connection,
    actor_id: i64,
    transaction_id: i64,
    owner_id: Option<i64>,
    unit_id: Option<i64>,
    remember: bool,
) -> ServiceResult<()> {
    let tx = write_tx(conn)?;
    let description: Option<String> = tx
        .query_row(
            "SELECT description FROM finance_transactions WHERE id = ?1 AND amount > 0",
            [transaction_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(description) = description else {
        return Err(ServiceError::NotFound("Entrada não encontrada.".into()));
    };
    if owner_id.is_some() || unit_id.is_some() {
        validate_account(&tx, owner_id, unit_id)?;
    }
    let name_id = match (owner_id, unit_id) {
        (Some(owner_id), Some(unit_id)) if remember => Some(write_name(
            &tx,
            actor_id,
            &NameInput {
                pattern: description,
                match_type: MatchType::Exact,
                target: LinkTarget::Owner { owner_id, unit_id },
            },
            None,
        )?),
        _ => None,
    };
    // Linking to one account (or to none) replaces any split the movement had.
    let was_split = tx.execute(
        "DELETE FROM finance_income_shares WHERE transaction_id = ?1",
        [transaction_id],
    )? > 0;
    tx.execute(
        "UPDATE finance_transactions SET owner_id = ?1, unit_id = ?2 WHERE id = ?3",
        params![owner_id, unit_id, transaction_id],
    )?;
    audit_events::record(
        &tx,
        actor_id,
        "finance.owner_identified",
        "transaction",
        transaction_id,
        Some(&json!({
            "ownerId": owner_id, "unitId": unit_id, "nameId": name_id, "wasSplit": was_split,
        })),
    )?;
    tx.commit()?;
    Ok(())
}

/// One account's part of a split income, in cents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShareInput {
    pub owner_id: i64,
    pub unit_id: i64,
    pub amount: i64,
}

/// Splits an income between several accounts (one transfer that pays for more than one unit).
/// Replaces whatever the movement was linked to. The shares must be for at least two different
/// accounts, each a positive amount, each person an owner (now or before) of the unit, and add
/// up to the movement exactly. The payer's name is not remembered: a split is always done by hand.
pub fn identify_split(
    conn: &mut Connection,
    actor_id: i64,
    transaction_id: i64,
    shares: &[ShareInput],
) -> ServiceResult<()> {
    let tx = write_tx(conn)?;
    let amount: Option<i64> = tx
        .query_row(
            "SELECT amount FROM finance_transactions WHERE id = ?1 AND amount > 0",
            [transaction_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(amount) = amount else {
        return Err(ServiceError::NotFound("Entrada não encontrada.".into()));
    };
    if shares.len() < 2 {
        return Err(ServiceError::InvalidInput(
            "Para dividir, indique pelo menos duas frações.".into(),
        ));
    }
    if shares.iter().any(|s| s.amount <= 0) {
        return Err(ServiceError::InvalidInput(
            "Cada parte tem de ter um montante superior a zero.".into(),
        ));
    }
    let mut accounts: Vec<(i64, i64)> = shares.iter().map(|s| (s.owner_id, s.unit_id)).collect();
    accounts.sort_unstable();
    if accounts.windows(2).any(|w| w[0] == w[1]) {
        return Err(ServiceError::InvalidInput(
            "Cada proprietário e fração só pode aparecer uma vez.".into(),
        ));
    }
    let total: i64 = shares.iter().map(|s| s.amount).sum();
    if total != amount {
        return Err(ServiceError::InvalidInput(
            "As partes têm de somar exatamente o valor da transferência.".into(),
        ));
    }
    for share in shares {
        validate_account(&tx, Some(share.owner_id), Some(share.unit_id))?;
    }
    tx.execute(
        "DELETE FROM finance_income_shares WHERE transaction_id = ?1",
        [transaction_id],
    )?;
    tx.execute(
        "UPDATE finance_transactions SET owner_id = NULL, unit_id = NULL WHERE id = ?1",
        [transaction_id],
    )?;
    for share in shares {
        tx.execute(
            "INSERT INTO finance_income_shares (transaction_id, owner_id, unit_id, amount)
             VALUES (?1, ?2, ?3, ?4)",
            params![transaction_id, share.owner_id, share.unit_id, share.amount],
        )?;
    }
    audit_events::record(
        &tx,
        actor_id,
        "finance.income_split",
        "transaction",
        transaction_id,
        Some(&json!({
            "shares": shares
                .iter()
                .map(|s| json!({ "ownerId": s.owner_id, "unitId": s.unit_id, "amount": s.amount }))
                .collect::<Vec<_>>(),
        })),
    )?;
    tx.commit()?;
    Ok(())
}
