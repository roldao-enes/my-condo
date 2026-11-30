//! The yearly budget: what the condominium must raise to pay its providers and top up its fund,
//! and what each owner's equal share of that is.

/// The arithmetic of one year's budget, all in cents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    /// What the providers are expected to cost.
    pub expenses: i64,
    /// The amount set aside for the monetary fund.
    pub fund: i64,
    /// `expenses + fund`: what has to be raised.
    pub total: i64,
    /// Owners (one per unit) who share it equally.
    pub owners: i64,
    /// Each owner's yearly share, rounded **up** to the cent so the budget is always covered.
    pub per_owner: i64,
    /// `per_owner` over twelve instalments, rounded up to the cent.
    pub per_month: i64,
}

fn ceil_div(amount: i64, by: i64) -> i64 {
    if by <= 0 {
        0
    } else {
        (amount + by - 1) / by
    }
}

/// Splits the budget equally between `owners`. With nobody to bill the shares are 0.
pub fn plan(expenses: i64, fund: i64, owners: i64) -> Plan {
    let total = expenses + fund;
    let per_owner = ceil_div(total, owners);
    Plan {
        expenses,
        fund,
        total,
        owners,
        per_owner,
        per_month: ceil_div(per_owner, 12),
    }
}

/// Splits `amount` into `count` instalments that add up exactly to it; the first ones carry the
/// odd cents.
pub fn instalments(amount: i64, count: u32) -> Vec<i64> {
    let count = i64::from(count.max(1));
    let (base, extra) = (amount / count, amount % count);
    (0..count).map(|i| base + i64::from(i < extra)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instalments_add_up_exactly() {
        assert_eq!(instalments(100_000, 4), [25_000; 4]);
        assert_eq!(instalments(10, 3), [4, 3, 3]);
        assert_eq!(instalments(7, 1), [7]);
        assert_eq!(instalments(7, 0), [7]);
        assert_eq!(instalments(100_001, 12).iter().sum::<i64>(), 100_001);
    }

    #[test]
    fn everyone_pays_the_same_share_of_expenses_and_fund() {
        let p = plan(900_000, 300_000, 12);
        assert_eq!(p.total, 1_200_000);
        assert_eq!(p.per_owner, 100_000);
        assert_eq!(p.per_month, 8_334);
    }

    #[test]
    fn shares_round_up_so_the_budget_is_never_short() {
        let p = plan(100_000, 0, 3);
        assert_eq!(p.per_owner, 33_334);
        assert!(p.per_owner * 3 >= p.total);
    }

    #[test]
    fn without_owners_nobody_is_billed() {
        let p = plan(100_000, 50_000, 0);
        assert_eq!((p.total, p.per_owner, p.per_month), (150_000, 0, 0));
    }
}
