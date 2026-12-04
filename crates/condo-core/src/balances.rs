//! Owner debt, derived: what an owner has paid is the income linked to their account, and it
//! covers their quotas oldest due date first. Nothing is allocated to a quota by hand.
//!
//! A charge stays with the owner it was issued to, so a new owner never inherits an earlier
//! owner's debt.

use std::collections::HashMap;

use chrono::NaiveDate;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Charge {
    pub id: i64,
    pub owner_id: i64,
    pub unit_id: i64,
    pub name: String,
    pub unit_label: String,
    pub description: String,
    pub due_date: NaiveDate,
    /// Positive cents. Negative only for an opening credit (an owner who had paid ahead before the
    /// app took over): it can never be paid, and it offsets the account's debt.
    pub amount: i64,
}

/// Income linked to an account: what its owner has paid for the unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credit {
    pub owner_id: i64,
    pub unit_id: i64,
    /// Positive cents.
    pub amount: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChargeBalance {
    pub charge: Charge,
    pub paid: i64,
    pub outstanding: i64,
    /// Equal to `outstanding` when the due date is before `today`, otherwise 0.
    pub overdue: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountBalance {
    pub owner_id: i64,
    pub unit_id: i64,
    pub name: String,
    pub unit_label: String,
    /// How many quotas were charged to this owner for this unit, and how many of them are paid
    /// in full.
    pub quotas: usize,
    pub quotas_paid: usize,
    /// Everything charged to this owner for this unit, whatever the year.
    pub charged: i64,
    /// What their income and any opening credit have covered of it.
    pub paid: i64,
    /// What is still owed; negative when the owner has paid more than was charged.
    pub outstanding: i64,
    /// Overdue debt; never negative.
    pub overdue: i64,
}

impl AccountBalance {
    /// How much of what was charged is settled, 0 to 1; `None` when nothing was ever charged.
    pub fn progress(&self) -> Option<f32> {
        (self.charged > 0).then(|| (self.paid as f32 / self.charged as f32).clamp(0.0, 1.0))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Balances {
    pub charges: Vec<ChargeBalance>,
    /// One per (owner, unit), in order of first appearance.
    pub accounts: Vec<AccountBalance>,
}

/// The balance of every charge and account. Each account's income (and any opening credit, held
/// as a negative charge) covers its quotas oldest due date first. An account that has paid more
/// than it was charged is in credit: its outstanding is negative.
pub fn finance_balances(charges: &[Charge], credits: &[Credit], today: NaiveDate) -> Balances {
    finance_balances_within(charges, credits, today, None)
}

/// Like [`finance_balances`], but reporting only the charges due within `period` (inclusive).
/// The income of every date still covers the account's quotas oldest first, so a quota paid
/// ahead of time is not shown as owed; the unused credit of an account belongs to no period.
pub fn finance_balances_within(
    charges: &[Charge],
    credits: &[Credit],
    today: NaiveDate,
    period: Option<(NaiveDate, NaiveDate)>,
) -> Balances {
    // What each account has to cover its quotas with: its income and its opening credit.
    let mut pool: HashMap<(i64, i64), i64> = HashMap::new();
    for credit in credits {
        *pool.entry((credit.owner_id, credit.unit_id)).or_default() += credit.amount;
    }
    for charge in charges.iter().filter(|c| c.amount < 0) {
        *pool.entry((charge.owner_id, charge.unit_id)).or_default() -= charge.amount;
    }
    let total_pool = pool.clone();

    // Quotas oldest first, within each account.
    let mut order: Vec<usize> = (0..charges.len())
        .filter(|&i| charges[i].amount > 0)
        .collect();
    order.sort_by_key(|&i| (charges[i].due_date, charges[i].id));
    let mut covered = vec![0i64; charges.len()];
    for i in order {
        let left = pool
            .entry((charges[i].owner_id, charges[i].unit_id))
            .or_default();
        covered[i] = (*left).min(charges[i].amount);
        *left -= covered[i];
    }

    let in_period = |charge: &Charge| {
        period.is_none_or(|(start, end)| charge.due_date >= start && charge.due_date <= end)
    };
    let balances: Vec<ChargeBalance> = charges
        .iter()
        .enumerate()
        .filter(|(_, charge)| in_period(charge))
        .map(|(i, charge)| {
            // An opening credit has been absorbed into the account's income above.
            let outstanding = if charge.amount > 0 {
                charge.amount - covered[i]
            } else {
                0
            };
            ChargeBalance {
                charge: charge.clone(),
                paid: covered[i],
                outstanding,
                overdue: if charge.due_date < today {
                    outstanding
                } else {
                    0
                },
            }
        })
        .collect();

    let mut accounts: Vec<AccountBalance> = Vec::new();
    let mut index: HashMap<(i64, i64), usize> = HashMap::new();
    for balance in &balances {
        let charge = &balance.charge;
        let i = *index
            .entry((charge.owner_id, charge.unit_id))
            .or_insert_with(|| {
                accounts.push(AccountBalance {
                    owner_id: charge.owner_id,
                    unit_id: charge.unit_id,
                    name: charge.name.clone(),
                    unit_label: charge.unit_label.clone(),
                    quotas: 0,
                    quotas_paid: 0,
                    charged: 0,
                    paid: 0,
                    outstanding: 0,
                    overdue: 0,
                });
                accounts.len() - 1
            });
        // An opening credit is not a quota: it only adds to what covers them.
        if charge.amount > 0 {
            accounts[i].quotas += 1;
            accounts[i].quotas_paid += usize::from(balance.outstanding <= 0);
            accounts[i].charged += charge.amount;
            accounts[i].paid += balance.paid;
            accounts[i].outstanding += balance.outstanding;
        }
        accounts[i].overdue += balance.overdue;
    }
    if period.is_none() {
        // Over the whole history, what an account paid beyond its quotas is credit.
        for account in &mut accounts {
            let pooled = total_pool
                .get(&(account.owner_id, account.unit_id))
                .copied()
                .unwrap_or(0);
            account.outstanding = account.charged - pooled;
        }
    }

    Balances {
        charges: balances,
        accounts,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn charge(id: i64, owner_id: i64, amount: i64, due: NaiveDate) -> Charge {
        Charge {
            id,
            owner_id,
            unit_id: 1,
            name: format!("Owner {owner_id}"),
            unit_label: "1A".into(),
            description: "Quota".into(),
            due_date: due,
            amount,
        }
    }

    fn credit(owner_id: i64, amount: i64) -> Credit {
        Credit {
            owner_id,
            unit_id: 1,
            amount,
        }
    }

    #[test]
    fn income_covers_the_oldest_quotas_first_and_keeps_historical_responsibility() {
        let charges = [
            charge(1, 1, 10_000, d(2025, 1, 31)),
            charge(2, 1, 10_000, d(2025, 3, 31)),
            charge(3, 2, 10_000, d(2025, 2, 1)),
        ];
        // The new owner's income never reaches the previous owner's debt, and vice versa.
        let balances = finance_balances(&charges, &[credit(1, 4_000)], d(2025, 2, 1));

        assert_eq!(balances.charges[0].outstanding, 6_000);
        assert_eq!(balances.charges[0].overdue, 6_000);
        assert_eq!(balances.charges[1].overdue, 0);
        // Due exactly today is not yet overdue.
        assert_eq!(balances.charges[2].overdue, 0);
        assert_eq!(balances.accounts.len(), 2);
        assert_eq!(balances.accounts[0].outstanding, 16_000);
        assert_eq!(balances.accounts[1].outstanding, 10_000);
        assert_eq!(balances.accounts[0].charged, 20_000);
        assert_eq!(balances.accounts[0].paid, 4_000);
        assert_eq!(balances.accounts[0].progress(), Some(0.2));
        // Two quotas, neither paid in full: part-paid does not count as paid.
        assert_eq!(
            (
                balances.accounts[0].quotas,
                balances.accounts[0].quotas_paid
            ),
            (2, 0)
        );
        assert_eq!(balances.accounts[1].progress(), Some(0.0));
    }

    #[test]
    fn an_owner_never_charged_has_no_progress() {
        let balances = finance_balances(&[], &[], d(2025, 1, 1));
        assert!(balances.accounts.is_empty());
        let none = AccountBalance {
            owner_id: 1,
            unit_id: 1,
            name: String::new(),
            unit_label: String::new(),
            quotas: 0,
            quotas_paid: 0,
            charged: 0,
            paid: 0,
            outstanding: 0,
            overdue: 0,
        };
        assert_eq!(none.progress(), None);
    }

    #[test]
    fn quotas_paid_counts_only_those_settled_in_full() {
        let charges: Vec<_> = (1..=4)
            .map(|i| charge(i, 1, 10_000, d(2025, i as u32, 28)))
            .collect();
        // Two payments adding up to 250 €: two quotas in full and a third by half.
        let credits = [credit(1, 10_000), credit(1, 15_000)];
        let account = &finance_balances(&charges, &credits, d(2025, 6, 1)).accounts[0];
        assert_eq!((account.quotas, account.quotas_paid), (4, 2));
        assert_eq!(account.paid, 25_000);
        assert_eq!(account.progress(), Some(0.625));
        assert_eq!(account.outstanding, 15_000);
    }

    #[test]
    fn income_ahead_of_the_quotas_pays_them_when_they_exist_and_the_rest_is_credit() {
        let charges = [charge(1, 1, 10_000, d(2025, 1, 31))];
        let account = &finance_balances(&charges, &[credit(1, 25_000)], d(2025, 6, 1)).accounts[0];
        assert_eq!((account.quotas_paid, account.paid), (1, 10_000));
        assert_eq!((account.outstanding, account.overdue), (-15_000, 0));
        // Charged later, the credit covers the next quota too.
        let more = [charges[0].clone(), charge(2, 1, 10_000, d(2025, 7, 31))];
        let account = &finance_balances(&more, &[credit(1, 25_000)], d(2025, 6, 1)).accounts[0];
        assert_eq!((account.quotas_paid, account.outstanding), (2, -5_000));
    }

    #[test]
    fn an_opening_credit_offsets_overdue_debt_without_going_below_zero_or_counting_as_a_quota() {
        let today = d(2026, 3, 1);
        let credit_charge = charge(1, 1, -20_000, d(2025, 12, 31));
        let account =
            |charges: &[Charge]| finance_balances(charges, &[], today).accounts[0].clone();

        let debt = account(&[credit_charge.clone(), charge(2, 1, 50_000, d(2026, 1, 31))]);
        assert_eq!((debt.outstanding, debt.overdue), (30_000, 30_000));
        assert_eq!(
            (debt.quotas, debt.quotas_paid, debt.charged),
            (1, 0, 50_000)
        );

        // More credit than debt: the owner is in credit and nothing is overdue.
        let ahead = account(&[credit_charge, charge(2, 1, 5_000, d(2026, 1, 31))]);
        assert_eq!((ahead.outstanding, ahead.overdue), (-15_000, 0));
    }

    #[test]
    fn a_period_shows_only_its_quotas_but_earlier_income_still_counts() {
        let charges = [
            charge(1, 1, 10_000, d(2024, 12, 31)),
            charge(2, 1, 10_000, d(2025, 6, 30)),
        ];
        // 150 € paid: the 2024 quota in full, the 2025 one by half.
        let year = (d(2025, 1, 1), d(2025, 12, 31));
        let balances =
            finance_balances_within(&charges, &[credit(1, 15_000)], d(2026, 1, 1), Some(year));
        assert_eq!(balances.charges.len(), 1);
        assert_eq!(balances.accounts[0].paid, 5_000);
        assert_eq!(balances.accounts[0].outstanding, 5_000);
    }
}
