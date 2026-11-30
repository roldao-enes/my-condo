//! The yearly budget: lines per provider, the fund, and starting from the previous year.

use chrono::NaiveDate;
use condo_core::occupancy::UnitRole;
use condo_core::providers::ProviderKind;
use condo_db::budget::{self, Emission, LineInput};
use condo_db::providers::{self, ProviderInput};
use condo_db::residency::{self, PersonRef, Placement};
use condo_db::{open_in_memory, users, ServiceError};
use rusqlite::Connection;

fn world() -> (Connection, i64) {
    let conn = open_in_memory().unwrap();
    let actor = users::insert(&conn, None, "budget@example.test", "hash").unwrap();
    (conn, actor)
}

fn line(label: &str, amount: i64) -> LineInput {
    LineInput {
        provider_id: None,
        label: label.into(),
        amount,
    }
}

fn audited(conn: &Connection, action: &str) -> i64 {
    conn.query_row(
        "SELECT count(*) FROM audit_events WHERE action = ?1",
        [action],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn a_year_with_nothing_planned_is_empty() {
    let (conn, _) = world();
    let b = budget::get(&conn, 2026).unwrap();
    assert_eq!((b.fund, b.lines.len(), b.expenses()), (0, 0, 0));
}

#[test]
fn lines_and_the_fund_are_kept_per_year() {
    let (mut conn, user) = world();
    budget::save_line(&mut conn, user, 2026, None, &line("Limpeza", 120_000)).unwrap();
    budget::save_line(&mut conn, user, 2026, None, &line("Elevador", 80_000)).unwrap();
    budget::save_line(&mut conn, user, 2025, None, &line("Antigo", 5_000)).unwrap();
    budget::set_fund(&mut conn, user, 2026, 50_000).unwrap();
    budget::set_fund(&mut conn, user, 2026, 60_000).unwrap();

    let b = budget::get(&conn, 2026).unwrap();
    assert_eq!(b.fund, 60_000);
    assert_eq!(b.expenses(), 200_000);
    assert_eq!(b.lines[0].label, "Limpeza");
    assert_eq!(budget::get(&conn, 2025).unwrap().expenses(), 5_000);
    assert_eq!(audited(&conn, "budget.line_added"), 3);
    assert_eq!(audited(&conn, "budget.fund_set"), 2);
}

#[test]
fn a_line_can_be_changed_and_removed_and_each_is_audited() {
    let (mut conn, user) = world();
    let id = budget::save_line(&mut conn, user, 2026, None, &line("Limpeza", 100)).unwrap();
    let again = budget::save_line(
        &mut conn,
        user,
        2026,
        Some(id),
        &line("Limpeza escadas", 250),
    )
    .unwrap();
    assert_eq!(again, id);
    let b = budget::get(&conn, 2026).unwrap();
    assert_eq!(
        (b.lines[0].label.as_str(), b.lines[0].amount),
        ("Limpeza escadas", 250)
    );

    // A line cannot be moved to another year by editing it from the wrong one.
    let err = budget::save_line(&mut conn, user, 2025, Some(id), &line("x", 1)).unwrap_err();
    assert!(matches!(err, ServiceError::NotFound(_)));

    budget::delete_line(&mut conn, user, id).unwrap();
    assert!(budget::get(&conn, 2026).unwrap().lines.is_empty());
    assert!(matches!(
        budget::delete_line(&mut conn, user, id),
        Err(ServiceError::NotFound(_))
    ));
    assert_eq!(audited(&conn, "budget.line_updated"), 1);
    assert_eq!(audited(&conn, "budget.line_deleted"), 1);
}

#[test]
fn invalid_input_is_refused_and_writes_nothing() {
    let (mut conn, user) = world();
    for bad in [line("", 100), line("   ", 100), line("x", 0), line("x", -5)] {
        let err = budget::save_line(&mut conn, user, 2026, None, &bad).unwrap_err();
        assert!(matches!(err, ServiceError::InvalidInput(_)), "{err}");
    }
    let unknown = LineInput {
        provider_id: Some(99),
        ..line("x", 1)
    };
    assert!(matches!(
        budget::save_line(&mut conn, user, 2026, None, &unknown),
        Err(ServiceError::NotFound(_))
    ));
    assert!(matches!(
        budget::set_fund(&mut conn, user, 2026, -1),
        Err(ServiceError::InvalidInput(_))
    ));
    assert!(matches!(
        budget::save_line(&mut conn, user, 12, None, &line("x", 1)),
        Err(ServiceError::InvalidInput(_))
    ));
    assert_eq!(audited(&conn, "budget.line_added"), 0);
}

#[test]
fn a_line_follows_its_provider_and_survives_its_removal() {
    let (mut conn, user) = world();
    let provider = providers::create(
        &mut conn,
        user,
        &ProviderInput {
            kind: ProviderKind::Cleaning,
            name: "Limpezas Brilhante".into(),
            contact_name: String::new(),
            email: String::new(),
            phone: String::new(),
            iban: String::new(),
            note: String::new(),
        },
    )
    .unwrap();
    let linked = LineInput {
        provider_id: Some(provider),
        ..line("Limpeza", 100_000)
    };
    budget::save_line(&mut conn, user, 2026, None, &linked).unwrap();
    let b = budget::get(&conn, 2026).unwrap();
    assert_eq!(
        b.lines[0].provider_name.as_deref(),
        Some("Limpezas Brilhante")
    );

    providers::delete(&mut conn, user, provider).unwrap();
    let b = budget::get(&conn, 2026).unwrap();
    assert_eq!(b.lines[0].provider_id, None);
    assert_eq!(b.lines[0].amount, 100_000);
}

#[test]
fn a_year_can_start_from_the_previous_one_but_never_over_its_own_plan() {
    let (mut conn, user) = world();
    assert!(matches!(
        budget::copy_from_previous(&mut conn, user, 2026),
        Err(ServiceError::Rejected(_))
    ));
    budget::save_line(&mut conn, user, 2025, None, &line("Limpeza", 100)).unwrap();
    budget::save_line(&mut conn, user, 2025, None, &line("Seguro", 200)).unwrap();
    budget::set_fund(&mut conn, user, 2025, 70).unwrap();

    assert_eq!(
        budget::copy_from_previous(&mut conn, user, 2026).unwrap(),
        2
    );
    let b = budget::get(&conn, 2026).unwrap();
    assert_eq!((b.fund, b.expenses(), b.lines.len()), (70, 300, 2));

    assert!(matches!(
        budget::copy_from_previous(&mut conn, user, 2026),
        Err(ServiceError::Rejected(_))
    ));
    // The source is untouched.
    assert_eq!(budget::get(&conn, 2025).unwrap().expenses(), 300);
}

fn owner(conn: &mut Connection, user: i64, unit: &str, name: &str) -> i64 {
    let unit_id = residency::create_unit(conn, user, unit, "1").unwrap();
    residency::assign(
        conn,
        user,
        &Placement {
            unit_id,
            person: PersonRef::New {
                name: name.into(),
                email: None,
                phone: None,
            },
            role: UnitRole::Owner,
            start_date: NaiveDate::from_ymd_opt(2025, 1, 1).unwrap(),
        },
        NaiveDate::from_ymd_opt(2025, 6, 1).unwrap(),
    )
    .unwrap();
    unit_id
}

fn emission(instalments: u32) -> Emission {
    Emission {
        description: "Quota 2026".into(),
        first_due: NaiveDate::from_ymd_opt(2026, 1, 31).unwrap(),
        instalments,
    }
}

fn charges(conn: &Connection) -> Vec<(i64, String, String, i64)> {
    conn.prepare("SELECT unit_id, description, due_date, amount FROM finance_charges ORDER BY unit_id, due_date")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn emitting_charges_every_owner_their_equal_share_once() {
    let (mut conn, user) = world();
    let first = owner(&mut conn, user, "1.º Esq.", "Maria Silva");
    owner(&mut conn, user, "1.º Dto.", "Rui Carvalho");
    // A unit nobody owns is not billed.
    residency::create_unit(&mut conn, user, "2.º Esq.", "2").unwrap();
    budget::save_line(&mut conn, user, 2026, None, &line("Limpeza", 100_000)).unwrap();
    budget::set_fund(&mut conn, user, 2026, 50_001).unwrap();

    let done = budget::emit_quotas(&mut conn, user, 2026, &emission(1)).unwrap();
    assert_eq!((done.owners, done.charges, done.per_owner), (2, 2, 75_001));
    let all = charges(&conn);
    assert_eq!(all.len(), 2);
    assert_eq!(
        all[0],
        (first, "Quota 2026".into(), "2026-01-31".into(), 75_001)
    );
    assert!(budget::get(&conn, 2026).unwrap().emitted_at.is_some());
    assert_eq!(audited(&conn, "budget.emitted"), 1);

    // Never twice, and the budget keeps its fund.
    assert!(matches!(
        budget::emit_quotas(&mut conn, user, 2026, &emission(1)),
        Err(ServiceError::Conflict(_))
    ));
    assert_eq!(charges(&conn).len(), 2);
    assert_eq!(budget::get(&conn, 2026).unwrap().fund, 50_001);
}

#[test]
fn instalments_fall_due_monthly_and_add_up_to_the_share() {
    let (mut conn, user) = world();
    owner(&mut conn, user, "1.º Esq.", "Maria Silva");
    budget::save_line(&mut conn, user, 2026, None, &line("Limpeza", 1_000)).unwrap();
    budget::emit_quotas(&mut conn, user, 2026, &emission(3)).unwrap();
    let all = charges(&conn);
    assert_eq!(all.iter().map(|c| c.3).collect::<Vec<_>>(), [334, 333, 333]);
    assert_eq!(all[1].1, "Quota 2026 (2/3)");
    // 31 January + 1 month is the end of February, not an invalid date.
    assert_eq!(all[1].2, "2026-02-28");
    assert_eq!(all[2].2, "2026-03-31");
}

#[test]
fn nothing_is_charged_without_owners_or_without_a_budget() {
    let (mut conn, user) = world();
    budget::save_line(&mut conn, user, 2026, None, &line("Limpeza", 1_000)).unwrap();
    assert!(matches!(
        budget::emit_quotas(&mut conn, user, 2026, &emission(1)),
        Err(ServiceError::Rejected(_))
    ));
    owner(&mut conn, user, "1.º Esq.", "Maria Silva");
    assert!(matches!(
        budget::emit_quotas(&mut conn, user, 2027, &emission(1)),
        Err(ServiceError::Rejected(_))
    ));
    for bad in [0, 13] {
        assert!(matches!(
            budget::emit_quotas(&mut conn, user, 2026, &emission(bad)),
            Err(ServiceError::InvalidInput(_))
        ));
    }
    let blank = Emission {
        description: "  ".into(),
        ..emission(1)
    };
    assert!(matches!(
        budget::emit_quotas(&mut conn, user, 2026, &blank),
        Err(ServiceError::InvalidInput(_))
    ));
    assert!(charges(&conn).is_empty());
    assert!(budget::get(&conn, 2026).unwrap().emitted_at.is_none());
}
