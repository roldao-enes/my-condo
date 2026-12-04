//! What the Finanças screen shows, as plain data. Ports the filtering and summing that
//! `inertia/pages/finances/index.tsx` did inline.

use std::collections::BTreeSet;

use chrono::{Datelike, NaiveDate};
use condo_core::balances::{finance_balances, Balances};
use condo_core::budget::plan;
use condo_core::locale::{collate_pt, date, money};
use condo_core::names::MatchType;
use condo_core::report::UNEXPECTED;
use condo_db::budget::Budget;
use condo_db::finance::{FinanceData, ShareView, TransactionView};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Transactions,
    Expenses,
    Debt,
    Budget,
    Tags,
}

impl View {
    pub const ALL: [View; 5] = [
        View::Transactions,
        View::Expenses,
        View::Debt,
        View::Budget,
        View::Tags,
    ];

    pub fn from_index(index: i32) -> Self {
        Self::ALL
            .get(index.max(0) as usize)
            .copied()
            .unwrap_or(Self::Transactions)
    }

    pub fn search_hint(self) -> &'static str {
        match self {
            Self::Tags => "Pesquisar nome no extrato...",
            Self::Debt => "Pesquisar proprietário ou quota...",
            Self::Budget => "",
            _ => "Pesquisar movimento...",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CategoryFilter {
    All,
    /// An expense not yet linked to a provider.
    Unlinked,
    /// An expense paid to a provider.
    Linked,
    /// Income whose payer is not identified.
    Unmatched,
    /// Income from an identified owner.
    OwnerPayment,
}

/// The choices of the classification filter for a view, label first.
pub fn category_filters(view: View) -> Vec<(&'static str, CategoryFilter)> {
    let mut filters = vec![
        ("Todos os movimentos", CategoryFilter::All),
        ("Despesas imprevistas", CategoryFilter::Unlinked),
        ("Despesas com fornecedor", CategoryFilter::Linked),
    ];
    if view == View::Transactions {
        filters.push(("Entradas sem proprietário", CategoryFilter::Unmatched));
        filters.push(("Pagamentos de proprietários", CategoryFilter::OwnerPayment));
    }
    filters
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filters {
    pub view: View,
    /// `YYYY-MM`, or `None` for the whole history.
    pub month: Option<String>,
    pub query: String,
    pub category: CategoryFilter,
    /// The one year the screen shows, or `None` for every year. Debt is not limited to it: it is
    /// what is really owed today, so unpaid quotas of earlier years stay in until paid.
    pub year: Option<i32>,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            view: View::Transactions,
            month: None,
            query: String::new(),
            category: CategoryFilter::All,
            year: None,
        }
    }
}

fn contains(haystack: &str, query: &str) -> bool {
    haystack.to_lowercase().contains(&query.to_lowercase())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tile {
    pub label: String,
    pub value: String,
    pub caption: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Breakdown {
    pub label: String,
    pub amount: String,
    /// Share of the period's expenses, 0 to 1.
    pub share: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxRow {
    pub id: i64,
    pub date: String,
    pub value_date: String,
    pub description: String,
    pub tag: String,
    /// The tag is a provider's (shown in its own colour).
    pub tag_provider: bool,
    pub amount: String,
    pub negative: bool,
    pub balance: String,
    pub expense: bool,
    /// Expenses: the classification. Income: who paid, or "Proprietário por identificar".
    pub who: String,
    /// Income: "Identificar pagador" or "Alterar pagador". Empty for expenses.
    pub action: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountRow {
    pub name: String,
    pub unit: String,
    pub outstanding: String,
    pub overdue: String,
    pub has_overdue: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChargeRow {
    pub id: i64,
    pub name: String,
    pub unit: String,
    pub description: String,
    pub due: String,
    pub amount: String,
    pub paid: String,
    pub outstanding: String,
    pub status: &'static str,
    /// "green" | "rose" | "neutral"
    pub tone: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagRow {
    pub id: i64,
    pub name: String,
    pub pattern: String,
    pub matching: &'static str,
    pub category: &'static str,
    /// The provider the name stands for, or empty.
    pub provider: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FinancePage {
    pub subtitle: String,
    /// `YYYY-MM` keys (newest first) and their `MM/YYYY` labels, after "Todo o histórico".
    pub month_keys: Vec<String>,
    pub month_labels: Vec<String>,
    pub last_statement: String,
    pub tiles: Vec<Tile>,
    pub breakdown: Vec<Breakdown>,
    pub transactions: Vec<TxRow>,
    pub accounts: Vec<AccountRow>,
    pub charges: Vec<ChargeRow>,
    pub tags: Vec<TagRow>,
    pub can_charge: bool,
    pub empty_text: String,
}

pub fn balances(data: &FinanceData, today: NaiveDate) -> Balances {
    finance_balances(&data.charges, &data.credits, today)
}

/// Who a split income came from: "Maria Silva · 1.º Esq. + 2.º Dto." for one owner of several
/// units, otherwise each owner with their unit.
fn split_label(shares: &[ShareView]) -> String {
    let same_owner = shares.windows(2).all(|w| w[0].owner_id == w[1].owner_id);
    match shares.first() {
        Some(first) if same_owner => {
            let units: Vec<&str> = shares.iter().map(|s| s.unit_label.as_str()).collect();
            format!("{} · {}", first.owner_name, units.join(" + "))
        }
        _ => shares
            .iter()
            .map(|s| format!("{} · {}", s.owner_name, s.unit_label))
            .collect::<Vec<_>>()
            .join(" + "),
    }
}

/// The accounts, and how much of the income to propose for each, when an income is about to be
/// split. An income already split proposes its current shares. Otherwise, when the payer owns
/// several units, it proposes their oldest outstanding quotas first, as the income would cover
/// them if it were linked to each in turn; units with nothing outstanding are left at zero.
/// Fewer than two accounts means there is nothing to propose.
pub fn suggest_split(
    data: &FinanceData,
    t: &TransactionView,
    today: NaiveDate,
) -> Vec<((i64, i64), i64)> {
    if t.is_split() {
        return t
            .shares
            .iter()
            .map(|s| ((s.owner_id, s.unit_id), s.amount))
            .collect();
    }
    let Some(owner) = t.owner_id else {
        return Vec::new();
    };
    let mine: Vec<(i64, i64)> = data
        .accounts
        .iter()
        .filter(|a| a.owner_id == owner)
        .map(|a| (a.owner_id, a.unit_id))
        .collect();
    if mine.len() < 2 {
        return t.unit_id.map(|u| ((owner, u), 0)).into_iter().collect();
    }
    // What the accounts owe without this movement counting for anything.
    let mut credits = data.credits.clone();
    if let Some(unit) = t.unit_id {
        if let Some(i) = credits
            .iter()
            .position(|c| c.owner_id == owner && c.unit_id == unit && c.amount == t.amount)
        {
            credits.remove(i);
        }
    }
    let balances = finance_balances(&data.charges, &credits, today);
    let owed = |account: (i64, i64)| {
        balances
            .accounts
            .iter()
            .find(|a| (a.owner_id, a.unit_id) == account)
            .map_or(0, |a| a.outstanding.max(0))
    };
    let oldest = |account: (i64, i64)| {
        balances
            .charges
            .iter()
            .filter(|c| (c.charge.owner_id, c.charge.unit_id) == account && c.outstanding > 0)
            .map(|c| c.charge.due_date)
            .min()
    };
    let mut ordered = mine;
    // Accounts with something to pay first, the one owed longest first.
    ordered.sort_by_key(|&a| (oldest(a).is_none(), oldest(a)));
    let mut left = t.amount;
    let mut proposal: Vec<((i64, i64), i64)> = Vec::new();
    for account in ordered {
        let share = owed(account).min(left);
        if share > 0 || proposal.len() < 2 {
            proposal.push((account, share));
            left -= share;
        }
    }
    proposal
}

pub fn tx_row(t: &TransactionView) -> TxRow {
    let expense = t.amount < 0;
    TxRow {
        id: t.id,
        date: date(t.date),
        value_date: date(t.value_date),
        description: t.description.clone(),
        tag: t.provider_name.clone().unwrap_or_default(),
        tag_provider: t.provider_name.is_some(),
        amount: format!("{}{}", if t.amount > 0 { "+" } else { "" }, money(t.amount)),
        negative: expense,
        balance: money(t.balance),
        expense,
        who: if expense {
            t.provider_name
                .clone()
                .unwrap_or_else(|| UNEXPECTED.to_owned())
        } else {
            match (&t.owner_name, &t.unit_label) {
                (Some(name), Some(unit)) => format!("{name} · {unit}"),
                (Some(name), None) => name.clone(),
                _ if t.is_split() => split_label(&t.shares),
                _ => "Proprietário por identificar".to_owned(),
            }
        },
        action: match (expense, t.is_identified()) {
            (true, _) => String::new(),
            (false, true) => "Alterar pagador".to_owned(),
            (false, false) => "Identificar pagador".to_owned(),
        },
    }
}

pub fn page(data: &FinanceData, today: NaiveDate, filters: &Filters) -> FinancePage {
    let balances = balances(data, today);

    // Movements of the year shown (all of them without one), newest first.
    let in_year: Vec<&TransactionView> = data
        .transactions
        .iter()
        .filter(|t| filters.year.is_none_or(|y| t.date.year() == y))
        .collect();

    let month_keys: Vec<String> = in_year
        .iter()
        .map(|t| t.date.format("%Y-%m").to_string())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .rev()
        .collect();
    let month_labels = month_keys
        .iter()
        .map(|key| format!("{}/{}", &key[5..], &key[..4]))
        .collect();

    let period: Vec<&TransactionView> = in_year
        .iter()
        .copied()
        .filter(|t| {
            filters
                .month
                .as_deref()
                .is_none_or(|m| t.date.format("%Y-%m").to_string() == m)
        })
        .collect();
    let income: i64 = period.iter().map(|t| t.amount.max(0)).sum();
    let expenses: i64 = period.iter().map(|t| -t.amount.min(0)).sum();
    let overdue: i64 = balances.charges.iter().map(|c| c.overdue).sum();
    let outstanding: i64 = balances.charges.iter().map(|c| c.outstanding).sum();
    let count = |keep: fn(i64) -> bool| period.iter().filter(|t| keep(t.amount)).count();
    let latest = in_year.first().copied();

    let tiles = vec![
        Tile {
            label: "Saldo do último extrato".into(),
            value: latest.map_or("—".to_owned(), |t| money(t.balance)),
            caption: latest.map_or("Sem saldo bancário".to_owned(), |t| date(t.date)),
        },
        Tile {
            label: "Entradas no período".into(),
            value: money(income),
            caption: format!("{} movimentos", count(|a| a > 0)),
        },
        Tile {
            label: "Saídas no período".into(),
            value: money(expenses),
            caption: format!("{} movimentos", count(|a| a < 0)),
        },
        Tile {
            label: "Dívida vencida · hoje".into(),
            value: money(overdue),
            caption: format!("{} por liquidar no total", money(outstanding)),
        },
    ];

    // What was spent on each provider in the period, what has no provider last.
    let mut spent: Vec<(String, i64)> = Vec::new();
    for t in period.iter().filter(|t| t.amount < 0) {
        let provider = t
            .provider_name
            .clone()
            .unwrap_or_else(|| UNEXPECTED.to_owned());
        match spent.iter_mut().find(|(name, _)| *name == provider) {
            Some((_, total)) => *total -= t.amount,
            None => spent.push((provider, -t.amount)),
        }
    }
    spent.sort_by(|a, b| {
        (a.0 == UNEXPECTED)
            .cmp(&(b.0 == UNEXPECTED))
            .then_with(|| collate_pt(&a.0, &b.0))
    });
    let breakdown = spent
        .into_iter()
        .map(|(label, total)| Breakdown {
            label,
            amount: money(total),
            share: if expenses > 0 {
                total as f32 / expenses as f32
            } else {
                0.0
            },
        })
        .collect();

    let query = filters.query.as_str();
    let transactions: Vec<TxRow> = period
        .iter()
        .filter(|t| filters.view != View::Expenses || t.amount < 0)
        .filter(|t| match filters.category {
            CategoryFilter::All => true,
            CategoryFilter::Unmatched => t.amount > 0 && !t.is_identified(),
            CategoryFilter::OwnerPayment => t.amount > 0 && t.is_identified(),
            CategoryFilter::Unlinked => t.amount < 0 && t.provider_id.is_none(),
            CategoryFilter::Linked => t.amount < 0 && t.provider_id.is_some(),
        })
        .filter(|t| {
            contains(
                &format!(
                    "{} {} {}",
                    t.description,
                    t.provider_name.as_deref().unwrap_or(""),
                    t.owner_name.as_deref().unwrap_or("")
                ),
                query,
            )
        })
        .map(|t| tx_row(t))
        .collect();

    let accounts = balances
        .accounts
        .iter()
        .filter(|a| contains(&format!("{} {}", a.name, a.unit_label), query))
        .map(|a| AccountRow {
            name: a.name.clone(),
            unit: a.unit_label.clone(),
            outstanding: money(a.outstanding),
            overdue: money(a.overdue),
            has_overdue: a.overdue > 0,
        })
        .collect();

    // The quotas that fell due in the year shown, and those of earlier years still unpaid, so that
    // nothing owed disappears from view when the year changes.
    let shown_year = |c: &condo_core::balances::ChargeBalance| match filters.year {
        None => true,
        Some(y) => {
            let due = c.charge.due_date.year();
            due == y || (due < y && c.outstanding != 0)
        }
    };
    let charges = balances
        .charges
        .iter()
        .filter(|c| shown_year(c))
        .filter(|c| {
            contains(
                &format!(
                    "{} {} {}",
                    c.charge.name, c.charge.unit_label, c.charge.description
                ),
                query,
            )
        })
        .map(|c| {
            let (status, tone) = if c.outstanding < 0 {
                ("Crédito", "green")
            } else if c.outstanding == 0 {
                ("Liquidada", "green")
            } else if c.overdue > 0 {
                ("Vencida", "rose")
            } else {
                ("Pendente", "neutral")
            };
            ChargeRow {
                id: c.charge.id,
                name: c.charge.name.clone(),
                unit: c.charge.unit_label.clone(),
                description: c.charge.description.clone(),
                due: date(c.charge.due_date),
                amount: money(c.charge.amount),
                paid: money(c.paid),
                outstanding: money(c.outstanding),
                status,
                tone,
            }
        })
        .collect();

    let tags = data
        .names
        .iter()
        .filter(|n| {
            contains(
                &format!(
                    "{} {} {} {}",
                    n.name.pattern,
                    n.provider_name.as_deref().unwrap_or(""),
                    n.owner_name.as_deref().unwrap_or(""),
                    n.unit_label.as_deref().unwrap_or("")
                ),
                query,
            )
        })
        .map(|n| {
            let (who, kind) = match (&n.provider_name, &n.owner_name, &n.unit_label) {
                (Some(provider), _, _) => (provider.clone(), "Fornecedor"),
                (_, Some(owner), Some(unit)) => (format!("{owner} · {unit}"), "Proprietário"),
                _ => ("—".to_owned(), "—"),
            };
            TagRow {
                id: n.name.id,
                name: who,
                pattern: n.name.pattern.clone(),
                matching: match n.name.match_type {
                    MatchType::Exact => "Descrição completa",
                    MatchType::Contains => "Contém nome",
                },
                category: kind,
                provider: n.provider_name.clone().unwrap_or_default(),
            }
        })
        .collect();

    let empty_text = match filters.view {
        View::Tags if data.names.is_empty() => "Ainda não existem nomes registados.",
        View::Tags => "Nenhum nome encontrado.",
        View::Debt if balances.charges.iter().all(|c| !shown_year(c)) => {
            "Ainda não existem quotas registadas."
        }
        View::Debt => "Nenhuma quota encontrada.",
        _ if in_year.is_empty() => "Ainda não existem movimentos bancários.",
        _ => "Nenhum movimento encontrado.",
    }
    .to_owned();

    FinancePage {
        subtitle: format!(
            "{} movimentos · {} quotas registadas",
            in_year.len(),
            balances.charges.iter().filter(|c| shown_year(c)).count()
        ),
        month_keys,
        month_labels,
        last_statement: latest.map_or("Sem extratos importados".to_owned(), |t| {
            format!("Último extrato: {}", date(t.date))
        }),
        tiles,
        breakdown,
        transactions,
        accounts,
        charges,
        tags,
        can_charge: !data.accounts.is_empty(),
        empty_text,
    }
}

// --- The yearly budget ---------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct BudgetRow {
    pub id: i64,
    pub label: String,
    /// The provider the line belongs to, or empty.
    pub provider: String,
    pub amount: String,
    /// Share of the year's expenses, 0 to 1.
    pub share: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BudgetPage {
    pub tiles: Vec<Tile>,
    pub fund: String,
    pub lines: Vec<BudgetRow>,
    /// Nothing planned yet, but the previous year can be taken as a starting point.
    pub can_copy: bool,
    /// The quotas can be issued now: not yet, and there is something to charge to someone.
    pub can_emit: bool,
    /// The day the quotas were issued, or empty.
    pub emitted: String,
    /// What issuing them does, for the confirmation: "2 proprietários × 1050,00 €".
    pub emit_summary: String,
    pub empty_text: String,
}

/// What the owners have to raise in `budget.year`, split equally between `owners`.
/// `previous_planned` tells whether the year before has a budget to copy.
pub fn budget_page(budget: &Budget, owners: i64, previous_planned: bool) -> BudgetPage {
    let plan = plan(budget.expenses(), budget.fund, owners);
    let share = |cents: i64| {
        if plan.expenses > 0 {
            cents as f32 / plan.expenses as f32
        } else {
            0.0
        }
    };
    let count = budget.lines.len();
    let tiles = vec![
        Tile {
            label: "Despesas previstas".into(),
            value: money(plan.expenses),
            caption: match count {
                0 => "Sem despesas planeadas".to_owned(),
                1 => "1 despesa".to_owned(),
                n => format!("{n} despesas"),
            },
        },
        Tile {
            label: "Fundo".into(),
            value: money(plan.fund),
            caption: "Reforço do fundo monetário".into(),
        },
        Tile {
            label: "Total a cobrir".into(),
            value: money(plan.total),
            caption: "Despesas e fundo".into(),
        },
        Tile {
            label: "Por proprietário".into(),
            value: if owners > 0 {
                money(plan.per_owner)
            } else {
                "—".to_owned()
            },
            caption: match owners {
                0 => "Sem proprietários registados".to_owned(),
                1 => format!("{} por mês · 1 proprietário", money(plan.per_month)),
                n => format!("{} por mês · {n} proprietários", money(plan.per_month)),
            },
        },
    ];
    BudgetPage {
        tiles,
        fund: money(plan.fund),
        lines: budget
            .lines
            .iter()
            .map(|l| BudgetRow {
                id: l.id,
                label: l.label.clone(),
                provider: l.provider_name.clone().unwrap_or_default(),
                amount: money(l.amount),
                share: share(l.amount),
            })
            .collect(),
        can_copy: budget.lines.is_empty() && previous_planned,
        can_emit: budget.emitted_at.is_none() && owners > 0 && plan.total > 0,
        emitted: budget
            .emitted_at
            .as_deref()
            .and_then(|at| NaiveDate::parse_from_str(at.get(..10)?, "%Y-%m-%d").ok())
            .map(date)
            .unwrap_or_default(),
        emit_summary: format!("{owners} proprietários × {}", money(plan.per_owner)),
        empty_text: if previous_planned {
            "Ainda não há despesas planeadas para este ano. Pode partir das do ano anterior."
        } else {
            "Ainda não há despesas planeadas para este ano. Adicione as despesas previstas de cada fornecedor."
        }
        .to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use condo_core::balances::{Charge, Credit};
    use condo_core::names::{LinkName, LinkTarget};
    use condo_db::finance::{Account, NameView, ShareView};

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn tx(
        id: i64,
        day: NaiveDate,
        description: &str,
        amount: i64,
        balance: i64,
    ) -> TransactionView {
        TransactionView {
            id,
            date: day,
            value_date: day,
            description: description.into(),
            amount,
            balance,
            provider_id: None,
            provider_name: None,
            owner_id: None,
            unit_id: None,
            owner_name: None,
            unit_label: None,
            shares: Vec::new(),
        }
    }

    fn data() -> FinanceData {
        let mut rent = tx(3, d(2025, 6, 10), "TRF Maria Silva", 5000, 9000);
        rent.owner_id = Some(1);
        rent.unit_id = Some(1);
        rent.owner_name = Some("Maria Silva".into());
        rent.unit_label = Some("1.º Esq.".into());
        let mut power = tx(2, d(2025, 6, 2), "EDP Comercial", -3000, 4000);
        power.provider_id = Some(1);
        power.provider_name = Some("Eletricidade".into());
        let old = tx(1, d(2025, 5, 20), "Limpeza", -1000, 7000);
        FinanceData {
            transactions: vec![rent, power, old],
            charges: vec![
                Charge {
                    id: 1,
                    owner_id: 1,
                    unit_id: 1,
                    name: "Maria Silva".into(),
                    unit_label: "1.º Esq.".into(),
                    description: "Quota junho".into(),
                    due_date: d(2025, 6, 8),
                    amount: 8000,
                },
                Charge {
                    id: 2,
                    owner_id: 1,
                    unit_id: 1,
                    name: "Maria Silva".into(),
                    unit_label: "1.º Esq.".into(),
                    description: "Quota julho".into(),
                    due_date: d(2025, 7, 8),
                    amount: 8000,
                },
            ],
            credits: vec![Credit {
                owner_id: 1,
                unit_id: 1,
                amount: 3000,
            }],
            accounts: vec![Account {
                owner_id: 1,
                unit_id: 1,
                name: "Maria Silva".into(),
                unit_label: "1.º Esq.".into(),
            }],
            names: vec![NameView {
                name: LinkName {
                    id: 1,
                    pattern: "EDP COMERCIAL".into(),
                    match_type: MatchType::Contains,
                    target: LinkTarget::Provider(1),
                },
                provider_name: Some("Eletricidade".into()),
                owner_name: None,
                unit_label: None,
            }],
        }
    }

    #[test]
    fn tiles_and_breakdown_sum_the_whole_history() {
        let page = page(&data(), d(2025, 6, 15), &Filters::default());
        assert_eq!(page.tiles[0].value, money(9000));
        assert_eq!(page.tiles[1].value, money(5000));
        assert_eq!(page.tiles[2].value, money(4000));
        assert_eq!(page.tiles[2].caption, "2 movimentos");
        // Charge 1: 8000 - 3000 paid, due 8 June (overdue on the 15th); charge 2 not yet due.
        assert_eq!(page.tiles[3].value, money(5000));
        assert_eq!(
            page.tiles[3].caption,
            format!("{} por liquidar no total", money(13000))
        );
        // By provider, with what has none last.
        let power = &page.breakdown[0];
        assert_eq!(
            (power.label.as_str(), power.amount.as_str()),
            ("Eletricidade", money(3000).as_str())
        );
        assert!((power.share - 0.75).abs() < 1e-6);
        assert_eq!(page.breakdown[1].label, "Imprevista");
        assert_eq!(page.month_labels, ["06/2025", "05/2025"]);
    }

    #[test]
    fn a_year_limits_what_is_listed_but_debt_is_the_real_total_and_accumulates() {
        let mut data = data();
        // 2024: a movement, and a quota of 4000 of which 1000 was paid then; 1500 more only in 2025.
        let mut paid_in_2024 = tx(0, d(2024, 12, 20), "TRF Maria Silva", 1000, 6000);
        paid_in_2024.owner_id = Some(1);
        paid_in_2024.unit_id = Some(1);
        let mut paid_in_2025 = tx(4, d(2025, 2, 1), "TRF Maria Silva", 1500, 9500);
        paid_in_2025.owner_id = Some(1);
        paid_in_2025.unit_id = Some(1);
        data.transactions.push(paid_in_2024);
        data.transactions.insert(0, paid_in_2025);
        data.charges.insert(
            0,
            Charge {
                id: 0,
                owner_id: 1,
                unit_id: 1,
                name: "Maria Silva".into(),
                unit_label: "1.º Esq.".into(),
                description: "Quota dezembro 2024".into(),
                due_date: d(2024, 12, 8),
                amount: 4000,
            },
        );
        // The account has paid 1000 in 2024 and 1500 in 2025, nothing else.
        data.credits = [1000, 1500]
            .into_iter()
            .map(|amount| Credit {
                owner_id: 1,
                unit_id: 1,
                amount,
            })
            .collect();
        let today = d(2025, 6, 15);
        let in_year = |year| Filters {
            year: Some(year),
            view: View::Debt,
            ..Filters::default()
        };

        // What is owed today: 1500 left of the 2024 quota and 8000 of June, which are overdue,
        // and 8000 of July, not yet due. The income covers the oldest quota first.
        let (overdue, total) = (
            money(9500),
            format!("{} por liquidar no total", money(17500)),
        );

        // 2024 lists only its own movement and quota, yet the debt is the real one.
        let past = page(&data, today, &in_year(2024));
        assert_eq!(past.month_labels, ["12/2024"]);
        assert_eq!(past.subtitle, "1 movimentos · 1 quotas registadas");
        assert_eq!(past.charges.len(), 1);
        assert_eq!(
            (&past.tiles[3].value, &past.tiles[3].caption),
            (&overdue, &total)
        );

        // 2025 lists its own quotas and the unpaid one carried over from 2024.
        let current = page(&data, today, &in_year(2025));
        assert_eq!(current.month_labels, ["06/2025", "05/2025", "02/2025"]);
        assert_eq!(current.charges.len(), 3);
        assert_eq!(
            (&current.tiles[3].value, &current.tiles[3].caption),
            (&overdue, &total)
        );

        // The year after has nothing of its own but inherits what is unpaid.
        let next = page(&data, today, &in_year(2026));
        assert!(next.transactions.is_empty());
        assert_eq!(next.charges.len(), 3);
        assert_eq!(
            (&next.tiles[3].value, &next.tiles[3].caption),
            (&overdue, &total)
        );

        // Paying the rest of the 2024 quota takes it out of every later year's list.
        data.credits.push(Credit {
            owner_id: 1,
            unit_id: 1,
            amount: 1500,
        });
        assert_eq!(page(&data, today, &in_year(2025)).charges.len(), 2);
        assert_eq!(page(&data, today, &in_year(2026)).charges.len(), 2);
        assert_eq!(page(&data, today, &in_year(2024)).charges.len(), 1);
    }

    #[test]
    fn the_month_filter_limits_the_period() {
        let filters = Filters {
            month: Some("05".into()),
            ..Filters::default()
        };
        // Only a full `YYYY-MM` key selects anything.
        assert!(page(&data(), d(2025, 6, 15), &filters)
            .transactions
            .is_empty());
        let filters = Filters {
            month: Some("2025-05".into()),
            ..Filters::default()
        };
        let page = page(&data(), d(2025, 6, 15), &filters);
        assert_eq!(page.transactions.len(), 1);
        assert_eq!(page.tiles[1].value, money(0));
        assert_eq!(page.tiles[2].value, money(1000));
    }

    #[test]
    fn rows_show_signs_payers_and_what_can_be_done_with_them() {
        let page = page(&data(), d(2025, 6, 15), &Filters::default());
        let income = &page.transactions[0];
        assert_eq!(income.amount, format!("+{}", money(5000)));
        assert_eq!(income.who, "Maria Silva · 1.º Esq.");
        assert_eq!(income.action, "Alterar pagador");
        let expense = &page.transactions[1];
        assert!(expense.negative && expense.expense);
        assert_eq!(
            (expense.who.as_str(), expense.tag.as_str()),
            ("Eletricidade", "Eletricidade")
        );
        assert_eq!(expense.action, "");
    }

    #[test]
    fn filters_by_view_category_and_search() {
        let d0 = data();
        let today = d(2025, 6, 15);
        let expenses = Filters {
            view: View::Expenses,
            ..Filters::default()
        };
        assert_eq!(page(&d0, today, &expenses).transactions.len(), 2);

        let unmatched = Filters {
            category: CategoryFilter::Unmatched,
            ..Filters::default()
        };
        // The only income is identified; one with no payer is what the filter finds.
        assert_eq!(page(&d0, today, &unmatched).transactions.len(), 0);
        let mut with_stranger = data();
        with_stranger
            .transactions
            .push(tx(9, d(2025, 6, 11), "TRF desconhecido", 700, 9700));
        assert_eq!(
            page(&with_stranger, today, &unmatched).transactions[0].id,
            9
        );

        let owners = Filters {
            category: CategoryFilter::OwnerPayment,
            ..Filters::default()
        };
        assert_eq!(page(&d0, today, &owners).transactions[0].id, 3);

        let linked = Filters {
            category: CategoryFilter::Linked,
            ..Filters::default()
        };
        assert_eq!(page(&d0, today, &linked).transactions[0].id, 2);
        let unlinked = Filters {
            category: CategoryFilter::Unlinked,
            ..Filters::default()
        };
        assert_eq!(page(&d0, today, &unlinked).transactions[0].id, 1);

        // Searches descriptions, tag names and owner names, ignoring case.
        for (query, found) in [("edp", 1), ("ELETRICIDADE", 1), ("maria", 1), ("nada", 0)] {
            let filters = Filters {
                query: query.into(),
                ..Filters::default()
            };
            assert_eq!(
                page(&d0, today, &filters).transactions.len(),
                found,
                "{query}"
            );
        }
        // The extra classification choices only exist on the movements tab.
        assert_eq!(category_filters(View::Transactions).len(), 5);
        assert_eq!(category_filters(View::Expenses).len(), 3);
    }

    #[test]
    fn debt_and_tag_tables() {
        let page = page(
            &data(),
            d(2025, 6, 15),
            &Filters {
                view: View::Debt,
                ..Filters::default()
            },
        );
        assert_eq!(page.accounts.len(), 1);
        assert!(page.accounts[0].has_overdue);
        assert_eq!(page.charges[0].status, "Vencida");
        assert_eq!(page.charges[1].status, "Pendente");
        assert_eq!(page.tags[0].matching, "Contém nome");
        assert_eq!(page.tags[0].name, "Eletricidade");
        assert_eq!(page.tags[0].category, "Fornecedor");
        assert!(page.can_charge);
    }

    #[test]
    fn empty_messages_say_why() {
        let empty = FinanceData {
            transactions: vec![],
            charges: vec![],
            credits: vec![],
            accounts: vec![],
            names: vec![],
        };
        let view = |v| Filters {
            view: v,
            ..Filters::default()
        };
        let today = d(2025, 6, 15);
        assert_eq!(
            page(&empty, today, &view(View::Transactions)).empty_text,
            "Ainda não existem movimentos bancários."
        );
        assert_eq!(
            page(&empty, today, &view(View::Debt)).empty_text,
            "Ainda não existem quotas registadas."
        );
        assert_eq!(
            page(&empty, today, &view(View::Tags)).empty_text,
            "Ainda não existem nomes registados."
        );
        let p = page(&empty, today, &Filters::default());
        assert_eq!(p.tiles[0].value, "—");
        assert!(!p.can_charge);
        assert_eq!(p.last_statement, "Sem extratos importados");
    }

    #[test]
    fn the_budget_is_split_equally_between_the_owners() {
        use condo_db::budget::{Budget, Line};
        let line = |id, label: &str, amount| Line {
            id,
            provider_id: None,
            provider_name: (id == 1).then(|| "Limpezas Brilhante".to_owned()),
            label: label.into(),
            amount,
        };
        let budget = Budget {
            year: 2026,
            fund: 300_000,
            lines: vec![line(1, "Limpeza", 600_000), line(2, "Elevador", 300_000)],
            emitted_at: None,
        };
        let page = budget_page(&budget, 12, false);
        assert_eq!(page.tiles[0].value, money(900_000));
        assert_eq!(page.tiles[0].caption, "2 despesas");
        assert_eq!(page.tiles[2].value, money(1_200_000));
        assert_eq!(page.tiles[3].value, money(100_000));
        assert_eq!(
            page.tiles[3].caption,
            format!("{} por mês · 12 proprietários", money(8_334))
        );
        assert_eq!(page.lines[0].provider, "Limpezas Brilhante");
        assert!((page.lines[0].share - 2.0 / 3.0).abs() < 1e-6);
        assert!(!page.can_copy);
        assert!(page.can_emit);
        assert_eq!(
            page.emit_summary,
            format!("12 proprietários × {}", money(100_000))
        );

        // Once issued it cannot be again, and the day is shown.
        let issued = Budget {
            emitted_at: Some("2026-03-04T10:00:00.000Z".into()),
            ..budget
        };
        let page = budget_page(&issued, 12, false);
        assert!(!page.can_emit);
        assert_eq!(page.emitted, "04/03/2026");
    }

    #[test]
    fn an_empty_budget_offers_the_previous_year_and_without_owners_shows_no_share() {
        let empty = Budget {
            year: 2026,
            fund: 0,
            lines: vec![],
            emitted_at: None,
        };
        let page = budget_page(&empty, 0, true);
        assert!(page.can_copy);
        assert_eq!(page.lines.len(), 0);
        assert_eq!(page.tiles[3].value, "—");
        assert_eq!(page.tiles[3].caption, "Sem proprietários registados");
        assert!(!budget_page(&empty, 3, false).can_copy);
        // Nothing to charge, or nobody to charge it to.
        assert!(!budget_page(&empty, 3, false).can_emit);
        assert!(!page.can_emit);
    }

    fn owner_of_two_units() -> FinanceData {
        let charge = |id, unit_id, label: &str, due, amount| Charge {
            id,
            owner_id: 1,
            unit_id,
            name: "Maria Silva".into(),
            unit_label: label.into(),
            description: "Quota".into(),
            due_date: due,
            amount,
        };
        let account = |unit_id, label: &str| Account {
            owner_id: 1,
            unit_id,
            name: "Maria Silva".into(),
            unit_label: label.into(),
        };
        FinanceData {
            transactions: vec![],
            charges: vec![
                charge(1, 2, "2.º Dto.", d(2025, 2, 28), 8000),
                charge(2, 1, "1.º Esq.", d(2025, 3, 31), 10000),
            ],
            credits: vec![],
            accounts: vec![account(1, "1.º Esq."), account(2, "2.º Dto.")],
            names: vec![],
        }
    }

    fn income_for(owner: Option<i64>, unit: Option<i64>, amount: i64) -> TransactionView {
        let mut t = tx(9, d(2025, 4, 1), "TRF Maria Silva", amount, 20000);
        t.owner_id = owner;
        t.unit_id = unit;
        t
    }

    #[test]
    fn a_split_is_proposed_from_what_each_unit_owes_oldest_quota_first() {
        let mut data = owner_of_two_units();
        // The 150 € is linked to one unit, so the movement is already counted for that unit; it
        // must not count towards the proposal.
        let income = income_for(Some(1), Some(1), 15000);
        data.credits.push(Credit {
            owner_id: 1,
            unit_id: 1,
            amount: 15000,
        });
        assert_eq!(
            suggest_split(&data, &income, d(2025, 6, 15)),
            [((1, 2), 8000), ((1, 1), 7000)]
        );
        // More than the units owe: the rest is left for the person to place.
        let big = income_for(Some(1), Some(1), 25000);
        data.credits[0].amount = 25000;
        let proposal = suggest_split(&data, &big, d(2025, 6, 15));
        assert_eq!(proposal, [((1, 2), 8000), ((1, 1), 10000)]);
    }

    #[test]
    fn a_split_with_nothing_to_propose_still_offers_the_payers_other_units() {
        let data = owner_of_two_units();
        // Nothing is owed on either unit as of an early date? Quotas always count: so make the
        // movement small, leaving the second unit at zero but still offered.
        let small = income_for(Some(1), Some(1), 3000);
        assert_eq!(
            suggest_split(&data, &small, d(2025, 6, 15)),
            [((1, 2), 3000), ((1, 1), 0)]
        );
        // An unidentified income has no payer to start from; one owner of a single unit gives
        // only that unit.
        assert!(suggest_split(&data, &income_for(None, None, 3000), d(2025, 6, 15)).is_empty());
        let mut single = owner_of_two_units();
        single.accounts.truncate(1);
        assert_eq!(
            suggest_split(&single, &income_for(Some(1), Some(1), 3000), d(2025, 6, 15)),
            [((1, 1), 0)]
        );
    }

    #[test]
    fn a_split_income_shows_its_units_counts_as_identified_and_is_changed_by_the_same_action() {
        let mut split = income_for(None, None, 15000);
        let share = |unit_id, label: &str, amount| ShareView {
            owner_id: 1,
            unit_id,
            owner_name: "Maria Silva".into(),
            unit_label: label.into(),
            amount,
        };
        split.shares = vec![share(1, "1.º Esq.", 10000), share(2, "2.º Dto.", 5000)];
        let row = tx_row(&split);
        assert_eq!(row.who, "Maria Silva · 1.º Esq. + 2.º Dto.");
        assert_eq!(row.action, "Alterar pagador");
        // Two different owners keep their own names.
        split.shares[1].owner_id = 2;
        split.shares[1].owner_name = "João".into();
        assert_eq!(
            tx_row(&split).who,
            "Maria Silva · 1.º Esq. + João · 2.º Dto."
        );
        // Not "income without owner" in the list's filters.
        let mut data = owner_of_two_units();
        data.transactions = vec![split];
        let filters = |category| Filters {
            category,
            ..Filters::default()
        };
        assert_eq!(
            page(&data, d(2025, 6, 15), &filters(CategoryFilter::Unmatched))
                .transactions
                .len(),
            0
        );
        assert_eq!(
            page(
                &data,
                d(2025, 6, 15),
                &filters(CategoryFilter::OwnerPayment)
            )
            .transactions
            .len(),
            1
        );
    }
}
