//! Owner debt. Ported from `financeBalances` in `inertia/lib/finances.ts`.
//!
//! Only matched payments reduce a charge, and a charge stays with the owner it was issued
//! to, so a new owner never inherits an earlier owner's debt.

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Payment {
    pub id: i64,
    pub transaction_id: i64,
    pub charge_id: i64,
    pub amount: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChargeBalance {
    pub charge: Charge,
    pub paid: i64,
    pub outstanding: i64,
    /// Equal to `outstanding` when the due date is before `today`, otherwise 0. A credit is
    /// negative, so it takes away from the overdue debt it sits beside.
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
    /// What matched payments have settled of it.
    pub paid: i64,
    /// What is still owed, net of any opening credit; negative when the owner is in credit.
    pub outstanding: i64,
    /// Overdue debt net of any opening credit; never negative.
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

pub fn finance_balances(charges: &[Charge], payments: &[Payment], today: NaiveDate) -> Balances {
    let mut paid_by_charge: HashMap<i64, i64> = HashMap::new();
    for payment in payments {
        *paid_by_charge.entry(payment.charge_id).or_default() += payment.amount;
    }

    let balances: Vec<ChargeBalance> = charges
        .iter()
        .map(|charge| {
            let paid = paid_by_charge.get(&charge.id).copied().unwrap_or(0);
            let outstanding = charge.amount - paid;
            ChargeBalance {
                charge: charge.clone(),
                paid,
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
        // A credit is not a quota: it only offsets what is owed.
        if charge.amount > 0 {
            accounts[i].quotas += 1;
            accounts[i].quotas_paid += usize::from(balance.outstanding <= 0);
            accounts[i].charged += charge.amount;
            accounts[i].paid += balance.paid;
        }
        accounts[i].outstanding += balance.outstanding;
        accounts[i].overdue += balance.overdue;
    }

    for account in &mut accounts {
        account.overdue = account.overdue.max(0);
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

    #[test]
    fn owner_debt_uses_only_matched_payments_and_keeps_historical_responsibility() {
        let base = Charge {
            id: 0,
            owner_id: 1,
            unit_id: 1,
            name: "Owner".into(),
            unit_label: "1A".into(),
            description: "Quota".into(),
            due_date: d(2025, 1, 31),
            amount: 10_000,
        };
        let charges = [
            Charge {
                id: 1,
                due_date: d(2025, 1, 31),
                ..base.clone()
            },
            Charge {
                id: 2,
                due_date: d(2025, 3, 31),
                ..base.clone()
            },
            Charge {
                id: 3,
                owner_id: 2,
                name: "New owner".into(),
                due_date: d(2025, 2, 1),
                ..base
            },
        ];
        let payments = [Payment {
            id: 1,
            transaction_id: 1,
            charge_id: 1,
            amount: 4_000,
        }];
        let balances = finance_balances(&charges, &payments, d(2025, 2, 1));

        assert_eq!(balances.charges[0].outstanding, 6_000);
        assert_eq!(balances.charges[0].overdue, 6_000);
        assert_eq!(balances.charges[1].overdue, 0);
        // Due exactly today is not yet overdue.
        assert_eq!(balances.charges[2].overdue, 0);
        assert_eq!(balances.accounts.len(), 2);
        assert_eq!(balances.accounts[0].outstanding, 16_000);
        assert_eq!(balances.accounts[1].outstanding, 10_000);
        // Charged and paid add up to what is outstanding, and the progress is the share paid.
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
        let charge = |id, due| Charge {
            id,
            owner_id: 1,
            unit_id: 1,
            name: "Owner".into(),
            unit_label: "1A".into(),
            description: "Quota".into(),
            due_date: due,
            amount: 10_000,
        };
        let charges: Vec<_> = (1..=4).map(|i| charge(i, d(2025, i as u32, 28))).collect();
        let pay = |id, charge_id, amount| Payment {
            id,
            transaction_id: 1,
            charge_id,
            amount,
        };
        // One lump payment: two quotas in full and a third by half.
        let payments = [pay(1, 1, 10_000), pay(2, 2, 10_000), pay(3, 3, 5_000)];
        let account = &finance_balances(&charges, &payments, d(2025, 6, 1)).accounts[0];
        assert_eq!((account.quotas, account.quotas_paid), (4, 2));
        assert_eq!(account.paid, 25_000);
        assert_eq!(account.progress(), Some(0.625));
    }

    #[test]
    fn an_opening_credit_offsets_overdue_debt_without_going_below_zero_or_counting_as_a_quota() {
        let charge = |id, amount, due| Charge {
            id,
            owner_id: 1,
            unit_id: 1,
            name: "Owner".into(),
            unit_label: "1A".into(),
            description: "Quota".into(),
            due_date: due,
            amount,
        };
        let today = d(2026, 3, 1);
        let credit = charge(1, -20_000, d(2025, 12, 31));
        let account =
            |charges: &[Charge]| finance_balances(charges, &[], today).accounts[0].clone();

        let debt = account(&[credit.clone(), charge(2, 50_000, d(2026, 1, 31))]);
        assert_eq!((debt.outstanding, debt.overdue), (30_000, 30_000));
        assert_eq!(
            (debt.quotas, debt.quotas_paid, debt.charged),
            (1, 0, 50_000)
        );

        // More credit than debt: the owner is in credit and nothing is overdue.
        let ahead = account(&[credit, charge(2, 5_000, d(2026, 1, 31))]);
        assert_eq!((ahead.outstanding, ahead.overdue), (-15_000, 0));
    }
}
