//! Ported from tests/functional/finances.spec.ts (HTTP/CSRF/auth cases do not apply to a
//! desktop app; their service-level behavior is covered here).

use chrono::NaiveDate;
use condo_core::names::{LinkTarget, MatchType};
use condo_core::occupancy::UnitRole;
use condo_core::providers::ProviderKind;
use condo_db::finance::{self, ImportSummary, NameInput, NewCharge};
use condo_db::providers::{self, ProviderInput};
use condo_db::residency::{self, PersonRef, Placement};
use condo_db::{open_in_memory, users, ServiceError};
use rusqlite::Connection;

const TODAY: (i32, u32, u32) = (2025, 6, 15);

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

fn world() -> (Connection, i64) {
    let conn = open_in_memory().unwrap();
    let actor = users::insert(&conn, None, "finance@example.test", "hash").unwrap();
    (conn, actor)
}

/// A provider of the given kind; returns its id.
fn provider(conn: &mut Connection, actor: i64, kind: ProviderKind, name: &str) -> i64 {
    providers::create(
        conn,
        actor,
        &ProviderInput {
            kind,
            name: name.into(),
            contact_name: String::new(),
            email: String::new(),
            phone: String::new(),
            iban: String::new(),
            note: String::new(),
        },
    )
    .unwrap()
}

fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

fn import(conn: &mut Connection, actor: i64, content: &str) -> Result<ImportSummary, ServiceError> {
    finance::import_statement(conn, actor, content)
}

fn summary(imported: usize, skipped: usize) -> ImportSummary {
    ImportSummary { imported, skipped }
}

/// A unit with one owner; returns (unit_id, owner_id).
fn unit_with_owner(conn: &mut Connection, actor: i64) -> (i64, i64) {
    let unit = residency::create_unit(conn, actor, "1A", "1").unwrap();
    let today = d(TODAY.0, TODAY.1, TODAY.2);
    residency::assign(
        conn,
        actor,
        &Placement {
            unit_id: unit,
            person: PersonRef::New {
                name: "Owner".into(),
                email: None,
                phone: None,
            },
            role: UnitRole::Owner,
            start_date: d(2025, 1, 1),
        },
        today,
    )
    .unwrap();
    let owner = conn
        .query_row("SELECT id FROM people", [], |r| r.get(0))
        .unwrap();
    (unit, owner)
}

fn first_transaction_id(conn: &Connection) -> i64 {
    conn.query_row(
        "SELECT id FROM finance_transactions ORDER BY id LIMIT 1",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn imports_atomically_skips_overlapping_rows_and_preserves_classifications() {
    let (mut conn, user) = world();
    let first = "2025-01-03\t2025-01-03\tBank fee\t-7,50\t4922,11";
    let second = "2025-01-04\t2025-01-04\tPayment\t100\t5022,11";
    assert_eq!(import(&mut conn, user, first).unwrap(), summary(1, 0));
    let id = first_transaction_id(&conn);
    let bank = provider(&mut conn, user, ProviderKind::Bank, "Banco");
    finance::link_provider(&mut conn, user, id, Some(bank), true).unwrap();

    assert_eq!(
        import(&mut conn, user, &format!("{first}\n{second}")).unwrap(),
        summary(1, 1)
    );
    let linked: Option<i64> = conn
        .query_row(
            "SELECT provider_id FROM finance_transactions WHERE id = ?1",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(linked, Some(bank));

    let bad = import(
        &mut conn,
        user,
        &format!("{second}\n2025-02-30\t2025-01-01\tInvalid\t1\t1"),
    );
    assert_eq!(bad.unwrap_err().to_string(), "Movimento 2: Data inválida.");
    assert_eq!(count(&conn, "finance_transactions"), 2);
    // Audit rows: import, provider, link (name_saved + provider_linked), import. The failed import
    // adds none.
    assert_eq!(count(&conn, "audit_events"), 5);
}

#[test]
fn statements_can_be_added_incrementally_across_overlapping_month_ranges() {
    let (mut conn, user) = world();
    // One movement per month (oldest first), running balance 1000,00 + 100,00 per month.
    let months: Vec<String> = (1..=6)
        .map(|m| {
            format!(
                "2025-{m:02}-05\t2025-{m:02}-05\tQuota {m}\t100\t{}",
                1000 + 100 * m
            )
        })
        .collect();
    let chunk = |range: std::ops::Range<usize>| months[range].join("\n");

    // Jan-Apr, then Mar-Jun: March and April are skipped, May and June added.
    assert_eq!(
        import(&mut conn, user, &chunk(0..4)).unwrap(),
        summary(4, 0)
    );
    assert_eq!(
        import(&mut conn, user, &chunk(2..6)).unwrap(),
        summary(2, 2)
    );
    assert_eq!(count(&conn, "finance_transactions"), 6);

    // The bank may also export newest first; re-importing everything adds nothing.
    let reversed: Vec<&str> = months.iter().rev().map(String::as_str).collect();
    assert_eq!(
        import(&mut conn, user, &reversed.join("\n")).unwrap(),
        summary(0, 6)
    );
    assert_eq!(count(&conn, "finance_transactions"), 6);
}

#[test]
fn normalizes_newest_first_statements_so_the_latest_same_day_balance_is_correct() {
    let (mut conn, user) = world();
    let newest = "2025-01-03\t2025-01-03\tStamp duty\t-0,30\t4921,81";
    let oldest = "2025-01-03\t2025-01-03\tBank fee\t-7,50\t4922,11";
    import(&mut conn, user, &format!("{newest}\n{oldest}")).unwrap();
    let data = finance::list(&conn).unwrap();
    assert_eq!(data.transactions[0].balance, 492_181);
    assert_eq!(data.transactions[0].description, "Stamp duty");
    // Same movements in the opposite order are recognized as duplicates.
    assert_eq!(
        import(&mut conn, user, &format!("{oldest}\n{newest}")).unwrap(),
        summary(0, 2)
    );
}

#[test]
fn newest_first_is_also_detected_from_dates() {
    let (mut conn, user) = world();
    let feb = "2025-02-03\t2025-02-03\tFee B\t-8,50\t4913,61";
    let jan = "2025-01-03\t2025-01-03\tFee A\t-7,50\t4922,11";
    import(&mut conn, user, &format!("{feb}\n{jan}")).unwrap();
    let ids: Vec<(String, i64)> = conn
        .prepare("SELECT description, id FROM finance_transactions ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    // Inserted oldest first, so ids ascend with time.
    assert_eq!(
        ids.iter().map(|(d, _)| d.as_str()).collect::<Vec<_>>(),
        ["Fee A", "Fee B"]
    );
}

#[test]
fn identical_rows_in_one_file_are_kept_and_not_duplicated_on_reimport() {
    let (mut conn, user) = world();
    let row = "2025-01-03\t2025-01-03\tCoffee\t-1\t100";
    // Two genuinely identical movements (e.g. two coffees) in one statement.
    assert_eq!(
        import(&mut conn, user, &format!("{row}\n{row}")).unwrap(),
        summary(2, 0)
    );
    assert_eq!(
        import(&mut conn, user, &format!("{row}\n{row}")).unwrap(),
        summary(0, 2)
    );
    assert_eq!(count(&conn, "finance_transactions"), 2);
}

#[test]
fn learns_expense_names_once_and_applies_saved_names_to_new_imports_and_unlinked_ones() {
    let (mut conn, user) = world();
    let original = "2025-01-03\t2025-01-03\tBank fee\t-7,50\t4922,11";
    import(&mut conn, user, original).unwrap();
    let first = first_transaction_id(&conn);
    let bank = provider(&mut conn, user, ProviderKind::Bank, "Banco");
    let cleaning = provider(&mut conn, user, ProviderKind::Cleaning, "Limpeza");
    finance::link_provider(&mut conn, user, first, Some(bank), true).unwrap();
    let mut data = finance::list(&conn).unwrap();
    assert_eq!(data.names.len(), 1);

    import(
        &mut conn,
        user,
        &format!("{original}\n2025-02-03\t2025-02-03\tBANK FEE\t-8,50\t4913,61"),
    )
    .unwrap();
    data = finance::list(&conn).unwrap();
    assert_eq!(data.transactions[0].provider_id, Some(bank));

    // Pointing the name at another provider applies to what is imported from now on.
    finance::save_name(
        &mut conn,
        user,
        &NameInput {
            pattern: "Bank fee".into(),
            match_type: MatchType::Contains,
            target: LinkTarget::Provider(cleaning),
        },
        Some(data.names[0].name.id),
    )
    .unwrap();
    import(
        &mut conn,
        user,
        "2025-03-03\t2025-03-03\tBank fee REF 123\t-9\t4904,61",
    )
    .unwrap();
    data = finance::list(&conn).unwrap();
    assert_eq!(data.transactions[0].provider_id, Some(cleaning));
    assert_eq!(data.transactions[1].provider_id, Some(bank)); // earlier links are not rewritten

    finance::delete_name(&mut conn, user, data.names[0].name.id).unwrap();
    import(
        &mut conn,
        user,
        "2025-04-03\t2025-04-03\tBank fee REF 456\t-9\t4895,61",
    )
    .unwrap();
    data = finance::list(&conn).unwrap();
    // No name any more: an unexpected expense. What was linked stays linked.
    assert_eq!(data.transactions[0].provider_id, None);
    assert_eq!(data.transactions[1].provider_id, Some(cleaning));
}

#[test]
fn supports_opt_out_and_the_name_registry() {
    let (mut conn, user) = world();
    import(
        &mut conn,
        user,
        "2025-01-03\t2025-01-03\tBank fee\t-7,50\t4922,11",
    )
    .unwrap();
    let tx = first_transaction_id(&conn);
    let bank = provider(&mut conn, user, ProviderKind::Bank, "Banco");
    let cleaning = provider(&mut conn, user, ProviderKind::Cleaning, "Limpeza");
    finance::link_provider(&mut conn, user, tx, Some(bank), false).unwrap();
    assert_eq!(count(&conn, "link_names"), 0);

    let input = NameInput {
        pattern: "Bank fee".into(),
        match_type: MatchType::Contains,
        target: LinkTarget::Provider(bank),
    };
    let name = finance::save_name(&mut conn, user, &input, None).unwrap();
    finance::save_name(
        &mut conn,
        user,
        &NameInput {
            target: LinkTarget::Provider(cleaning),
            ..input.clone()
        },
        Some(name),
    )
    .unwrap();
    let moved: Option<i64> = conn
        .query_row(
            "SELECT provider_id FROM link_names WHERE id = ?1",
            [name],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(moved, Some(cleaning));
    // Saving the same (pattern, type) again updates rather than duplicates.
    let again = finance::save_name(&mut conn, user, &input, None).unwrap();
    assert_eq!(again, name);
    assert_eq!(count(&conn, "link_names"), 1);

    let invalid = finance::save_name(
        &mut conn,
        user,
        &NameInput {
            pattern: "Invalid payer".into(),
            target: LinkTarget::Owner {
                owner_id: 999,
                unit_id: 999,
            },
            ..input.clone()
        },
        None,
    );
    assert!(
        matches!(&invalid, Err(ServiceError::Rejected(m)) if m == "A pessoa indicada não é proprietária desta fração.")
    );
    let short = finance::save_name(
        &mut conn,
        user,
        &NameInput {
            pattern: "ab".into(),
            ..input.clone()
        },
        None,
    );
    assert!(matches!(short, Err(ServiceError::Rejected(_))));
    let unknown = finance::save_name(
        &mut conn,
        user,
        &NameInput {
            target: LinkTarget::Provider(9_999),
            ..input.clone()
        },
        None,
    );
    assert!(matches!(unknown, Err(ServiceError::NotFound(_))));
    assert_eq!(count(&conn, "link_names"), 1);

    // Changing an existing name so it collides with another one is a duplicate, not a crash.
    let other = finance::save_name(
        &mut conn,
        user,
        &NameInput {
            pattern: "Other name".into(),
            ..input.clone()
        },
        None,
    )
    .unwrap();
    let clash = finance::save_name(&mut conn, user, &input, Some(other));
    assert!(
        matches!(clash, Err(ServiceError::Duplicate(_))),
        "{clash:?}"
    );

    finance::delete_name(&mut conn, user, name).unwrap();
    assert!(matches!(
        finance::delete_name(&mut conn, user, name),
        Err(ServiceError::NotFound(_))
    ));
    let deleted: i64 = conn
        .query_row(
            "SELECT count(*) FROM audit_events WHERE action = 'finance.name_deleted'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(deleted, 1);
}

#[test]
fn linking_a_provider_only_applies_to_expenses_and_charges_need_a_relationship() {
    let (mut conn, user) = world();
    let bank = provider(&mut conn, user, ProviderKind::Bank, "Banco");
    let (unit, owner) = unit_with_owner(&mut conn, user);
    import(&mut conn, user, "2025-01-03\t2025-01-03\tPayer\t50\t5000").unwrap();
    let income = first_transaction_id(&conn);
    assert!(matches!(
        finance::link_provider(&mut conn, user, income, Some(bank), true),
        Err(ServiceError::NotFound(_))
    ));

    let base = NewCharge {
        owner_id: owner,
        unit_id: unit,
        description: "Quota".into(),
        due_date: d(2025, 1, 31),
        amount: 100,
    };
    assert!(matches!(
        finance::create_charge(
            &mut conn,
            user,
            &NewCharge {
                unit_id: 999,
                ..base.clone()
            }
        ),
        Err(ServiceError::Rejected(_))
    ));
    assert!(matches!(
        finance::create_charge(
            &mut conn,
            user,
            &NewCharge {
                amount: 0,
                ..base.clone()
            }
        ),
        Err(ServiceError::InvalidInput(_))
    ));
    assert!(matches!(
        finance::create_charge(
            &mut conn,
            user,
            &NewCharge {
                description: "  ".into(),
                ..base.clone()
            }
        ),
        Err(ServiceError::InvalidInput(_))
    ));
    finance::create_charge(&mut conn, user, &base).unwrap();
    assert_eq!(count(&conn, "finance_charges"), 1);
}

#[test]
fn rejects_oversized_statements_without_touching_the_database() {
    let (mut conn, user) = world();
    let huge = "x".repeat(finance::MAX_STATEMENT_BYTES + 1);
    assert!(matches!(
        import(&mut conn, user, &huge),
        Err(ServiceError::InvalidInput(_))
    ));
    assert_eq!(count(&conn, "audit_events"), 0);
}

#[test]
fn only_owners_hold_an_account_so_a_resident_can_be_neither_billed_nor_identified_as_payer() {
    let (mut conn, user) = world();
    let (unit, owner) = unit_with_owner(&mut conn, user);
    residency::assign(
        &mut conn,
        user,
        &Placement {
            unit_id: unit,
            person: PersonRef::New {
                name: "Tenant".into(),
                email: None,
                phone: None,
            },
            role: UnitRole::Resident,
            start_date: d(2025, 1, 1),
        },
        d(TODAY.0, TODAY.1, TODAY.2),
    )
    .unwrap();
    let tenant: i64 = conn
        .query_row("SELECT id FROM people WHERE name = 'Tenant'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let quota = |person| NewCharge {
        owner_id: person,
        unit_id: unit,
        description: "Quota".into(),
        due_date: d(2025, 1, 31),
        amount: 10_000,
    };
    let refused = finance::create_charge(&mut conn, user, &quota(tenant));
    assert!(
        matches!(&refused, Err(ServiceError::Rejected(m)) if m == "A pessoa indicada não é proprietária desta fração."),
        "{refused:?}"
    );
    assert_eq!(count(&conn, "finance_charges"), 0);

    // The tenant may well be the one who pays; the payment is identified as the owner's.
    finance::create_charge(&mut conn, user, &quota(owner)).unwrap();
    import(
        &mut conn,
        user,
        "2025-01-03\t2025-01-03\tTRF TENANT\t100\t5000",
    )
    .unwrap();
    let tx = first_transaction_id(&conn);
    let refused = finance::identify(&mut conn, user, tx, Some(tenant), Some(unit), true);
    assert!(
        matches!(refused, Err(ServiceError::Rejected(_))),
        "{refused:?}"
    );
    finance::identify(&mut conn, user, tx, Some(owner), Some(unit), true).unwrap();
    assert_eq!(count(&conn, "link_names"), 1);
}

/// What the income of the account has covered of one charge.
fn paid_on(conn: &Connection, charge: i64) -> i64 {
    let (charges, credits) = finance::ledger(conn).unwrap();
    condo_core::balances::finance_balances(&charges, &credits, d(TODAY.0, TODAY.1, TODAY.2))
        .charges
        .iter()
        .find(|c| c.charge.id == charge)
        .unwrap()
        .paid
}

// --- Opening balance (debt carried over from before the app) ---------------------------------

#[test]
fn an_opening_balance_is_one_ordinary_charge_per_account_that_can_be_corrected() {
    let (mut conn, user) = world();
    let (unit, owner) = unit_with_owner(&mut conn, user);

    let id = finance::set_opening_balance(&mut conn, user, owner, unit, 45_000).unwrap();
    let (due, amount, opening): (String, i64, bool) = conn
        .query_row(
            "SELECT due_date, amount, opening FROM finance_charges WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        (due.as_str(), amount, opening),
        ("2025-12-31", 45_000, true)
    );

    // Setting it again corrects the same charge instead of adding a second one.
    assert_eq!(
        finance::set_opening_balance(&mut conn, user, owner, unit, 50_000).unwrap(),
        id
    );
    assert_eq!(count(&conn, "finance_charges"), 1);
    let actions: Vec<String> = conn
        .prepare("SELECT action FROM audit_events WHERE entity_type = 'charge' ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        actions,
        [
            "finance.opening_balance_set",
            "finance.opening_balance_changed"
        ]
    );

    // It is a real charge: it counts as the account's debt and is overdue.
    let (charges, credits) = finance::ledger(&conn).unwrap();
    let balances = condo_core::balances::finance_balances(&charges, &credits, d(2026, 3, 1));
    assert_eq!(
        (
            balances.accounts[0].outstanding,
            balances.accounts[0].overdue
        ),
        (50_000, 50_000)
    );
}

#[test]
fn an_opening_balance_needs_a_real_owner_and_a_sensible_amount() {
    let (mut conn, user) = world();
    let (unit, owner) = unit_with_owner(&mut conn, user);
    for bad in [0, 2_000_000_001, -2_000_000_001] {
        assert!(matches!(
            finance::set_opening_balance(&mut conn, user, owner, unit, bad),
            Err(ServiceError::InvalidInput(_))
        ));
    }
    assert!(matches!(
        finance::set_opening_balance(&mut conn, user, owner + 99, unit, 100),
        Err(ServiceError::Rejected(_))
    ));
    assert_eq!(count(&conn, "finance_charges"), 0);
}

#[test]
fn opening_balances_do_not_add_a_year_of_their_own() {
    let (mut conn, user) = world();
    let (unit, owner) = unit_with_owner(&mut conn, user);
    finance::set_opening_balance(&mut conn, user, owner, unit, 30_000).unwrap();
    assert_eq!(finance::years(&conn).unwrap(), Vec::<i32>::new());
}

#[test]
fn an_opening_credit_offsets_the_debt_of_its_own_account_only() {
    let (mut conn, user) = world();
    let (unit, owner) = unit_with_owner(&mut conn, user);
    let credit = finance::set_opening_balance(&mut conn, user, owner, unit, -20_000).unwrap();
    finance::create_charge(
        &mut conn,
        user,
        &NewCharge {
            owner_id: owner,
            unit_id: unit,
            description: "Quota 2026".into(),
            due_date: d(2026, 1, 31),
            amount: 50_000,
        },
    )
    .unwrap();

    let (charges, credits) = finance::ledger(&conn).unwrap();
    assert_eq!(charges[0].amount, -20_000);
    let today = d(2026, 3, 1);
    let account = &condo_core::balances::finance_balances(&charges, &credits, today).accounts[0];
    assert_eq!((account.outstanding, account.overdue), (30_000, 30_000));
    assert_eq!((account.quotas, account.charged), (1, 50_000));

    // Income of the account is covered against the quota like the credit is: the credit first,
    // then the money. 100 € more leave 200 € of the 500 € quota.
    import(
        &mut conn,
        user,
        "2026-02-02\t2026-02-02\tTRF Owner\t100\t900",
    )
    .unwrap();
    let movement = first_transaction_id(&conn);
    finance::identify(&mut conn, user, movement, Some(owner), Some(unit), false).unwrap();
    let (charges, credits) = finance::ledger(&conn).unwrap();
    let account = &condo_core::balances::finance_balances(&charges, &credits, today).accounts[0];
    assert_eq!(account.outstanding, 20_000);
    assert_eq!(account.quotas_paid, 0);
    let _ = credit;

    // A credit may become a debt and back.
    finance::set_opening_balance(&mut conn, user, owner, unit, 7_000).unwrap();
    finance::set_opening_balance(&mut conn, user, owner, unit, -3_000).unwrap();
    assert_eq!(count(&conn, "finance_charges"), 2);
}

fn account_balance(conn: &Connection, owner: i64) -> condo_core::balances::AccountBalance {
    let (charges, payments) = finance::ledger(conn).unwrap();
    let balances =
        condo_core::balances::finance_balances(&charges, &payments, d(TODAY.0, TODAY.1, TODAY.2));
    balances
        .accounts
        .into_iter()
        .find(|a| a.owner_id == owner)
        .unwrap()
}

fn quota(
    conn: &mut Connection,
    user: i64,
    unit: i64,
    owner: i64,
    due: NaiveDate,
    cents: i64,
) -> i64 {
    finance::create_charge(
        conn,
        user,
        &NewCharge {
            owner_id: owner,
            unit_id: unit,
            description: "Quota".into(),
            due_date: due,
            amount: cents,
        },
    )
    .unwrap()
}

#[test]
fn identifying_income_counts_towards_debt_and_quotas_paid_without_matching_by_hand() {
    let (mut conn, user) = world();
    let (unit, owner) = unit_with_owner(&mut conn, user);
    let january = quota(&mut conn, user, unit, owner, d(2025, 1, 31), 10_000);
    let february = quota(&mut conn, user, unit, owner, d(2025, 2, 28), 10_000);
    import(
        &mut conn,
        user,
        "2025-01-03\t2025-01-03\tTR Owner\t150\t5000",
    )
    .unwrap();
    let tx = first_transaction_id(&conn);

    // Not identified: it settles nothing.
    let before = account_balance(&conn, owner);
    assert_eq!((before.quotas_paid, before.outstanding), (0, 20_000));

    finance::identify(&mut conn, user, tx, Some(owner), Some(unit), false).unwrap();
    // One quota in full and half of the next: outstanding drops, only the full one counts as paid.
    let after = account_balance(&conn, owner);
    assert_eq!((after.quotas, after.quotas_paid), (2, 1));
    assert_eq!((after.paid, after.outstanding), (15_000, 5_000));
    assert_eq!(paid_on(&conn, january), 10_000);
    assert_eq!(paid_on(&conn, february), 5_000);
}

#[test]
fn a_credit_that_arrives_before_the_quotas_is_used_when_they_are_issued() {
    let (mut conn, user) = world();
    let (unit, owner) = unit_with_owner(&mut conn, user);
    import(
        &mut conn,
        user,
        "2025-01-03\t2025-01-03\tTR Owner\t150\t5000",
    )
    .unwrap();
    let tx = first_transaction_id(&conn);
    finance::identify(&mut conn, user, tx, Some(owner), Some(unit), false).unwrap();

    quota(&mut conn, user, unit, owner, d(2025, 2, 28), 10_000);
    quota(&mut conn, user, unit, owner, d(2025, 3, 31), 10_000);
    let account = account_balance(&conn, owner);
    assert_eq!((account.quotas_paid, account.outstanding), (1, 5_000));
}

#[test]
fn income_tagged_to_an_owner_on_import_is_applied_and_never_to_someone_else() {
    let (mut conn, user) = world();
    let (unit, owner) = unit_with_owner(&mut conn, user);
    let other_unit = residency::create_unit(&mut conn, user, "1B", "1").unwrap();
    residency::assign(
        &mut conn,
        user,
        &Placement {
            unit_id: other_unit,
            person: PersonRef::New {
                name: "Other".into(),
                email: None,
                phone: None,
            },
            role: UnitRole::Owner,
            start_date: d(2025, 1, 1),
        },
        d(TODAY.0, TODAY.1, TODAY.2),
    )
    .unwrap();
    let other: i64 = conn
        .query_row("SELECT id FROM people WHERE name = 'Other'", [], |r| {
            r.get(0)
        })
        .unwrap();
    quota(&mut conn, user, unit, owner, d(2025, 1, 31), 10_000);
    quota(&mut conn, user, other_unit, other, d(2025, 1, 31), 10_000);
    finance::save_name(
        &mut conn,
        user,
        &NameInput {
            pattern: "TR Owner".into(),
            match_type: MatchType::Exact,
            target: LinkTarget::Owner {
                owner_id: owner,
                unit_id: unit,
            },
        },
        None,
    )
    .unwrap();

    import(
        &mut conn,
        user,
        "2025-01-03\t2025-01-03\tTR Owner\t60\t5000",
    )
    .unwrap();
    assert_eq!(account_balance(&conn, owner).paid, 6_000);
    assert_eq!(account_balance(&conn, other).paid, 0);

    // A name saved afterwards also reaches income that was already imported.
    import(
        &mut conn,
        user,
        "2025-01-03\t2025-01-03\tTR Other\t40\t5060",
    )
    .unwrap();
    assert_eq!(account_balance(&conn, other).paid, 0);
    finance::save_name(
        &mut conn,
        user,
        &NameInput {
            pattern: "TR Other".into(),
            match_type: MatchType::Exact,
            target: LinkTarget::Owner {
                owner_id: other,
                unit_id: other_unit,
            },
        },
        None,
    )
    .unwrap();
    assert_eq!(account_balance(&conn, other).paid, 4_000);
}

#[test]
fn an_expense_linked_by_hand_is_not_relinked_by_a_name_saved_later() {
    let (mut conn, user) = world();
    import(
        &mut conn,
        user,
        "2025-01-03\t2025-01-03\tDD ARIA\t-75\t4000",
    )
    .unwrap();
    let tx = first_transaction_id(&conn);
    let water = provider(&mut conn, user, ProviderKind::Water, "Águas");
    let power = provider(&mut conn, user, ProviderKind::Electricity, "Ária");
    finance::link_provider(&mut conn, user, tx, Some(water), false).unwrap();
    providers::save_name(
        &mut conn,
        user,
        power,
        &providers::ProviderNameInput {
            pattern: "aria".into(),
            match_type: MatchType::Contains,
        },
        None,
    )
    .unwrap();
    assert_eq!(
        finance::list(&conn).unwrap().transactions[0].provider_id,
        Some(water)
    );

    // Unlinking is possible too.
    finance::link_provider(&mut conn, user, tx, None, false).unwrap();
    assert_eq!(
        finance::list(&conn).unwrap().transactions[0].provider_id,
        None
    );
    assert!(matches!(
        finance::link_provider(&mut conn, user, tx, Some(9_999), false),
        Err(ServiceError::NotFound(_))
    ));
}

#[test]
fn finds_other_unlinked_expenses_with_the_same_name_and_links_them_in_bulk() {
    let (mut conn, user) = world();
    import(
        &mut conn,
        user,
        "2025-01-03\t2025-01-03\tDD Ária Energia\t-75\t4000\n\
         2025-02-03\t2025-02-03\tdd aria  energia\t-80\t3920\n\
         2025-03-03\t2025-03-03\tDD ARIA ENERGIA\t-90\t3830\n\
         2025-03-04\t2025-03-04\tOutra coisa\t-10\t3820\n\
         2025-03-05\t2025-03-05\tDD ARIA ENERGIA\t20\t3840",
    )
    .unwrap();
    let power = provider(&mut conn, user, ProviderKind::Electricity, "Ária");
    let water = provider(&mut conn, user, ProviderKind::Water, "Águas");
    let first = first_transaction_id(&conn);
    finance::link_provider(&mut conn, user, first, Some(power), false).unwrap();

    // The same name, however it is written; not other names, and not income.
    let similar = finance::similar_unlinked_expenses(&conn, first).unwrap();
    assert_eq!(
        similar.iter().map(|s| s.amount).collect::<Vec<_>>(),
        [-8_000, -9_000]
    );

    // One of them already has a provider by now: bulk linking leaves it alone.
    finance::link_provider(&mut conn, user, similar[0].id, Some(water), false).unwrap();
    let ids: Vec<i64> = similar.iter().map(|s| s.id).collect();
    assert_eq!(
        finance::link_provider_many(&mut conn, user, &ids, power).unwrap(),
        1
    );
    let data = finance::list(&conn).unwrap();
    let of = |id: i64| {
        data.transactions
            .iter()
            .find(|t| t.id == id)
            .unwrap()
            .provider_id
    };
    assert_eq!((of(ids[0]), of(ids[1])), (Some(water), Some(power)));
    assert!(finance::similar_unlinked_expenses(&conn, first)
        .unwrap()
        .is_empty());
    assert!(matches!(
        finance::link_provider_many(&mut conn, user, &ids, 9_999),
        Err(ServiceError::NotFound(_))
    ));
}

#[test]
fn income_covers_the_opening_debt_before_the_quotas_that_follow() {
    let (mut conn, user) = world();
    let (unit, owner) = unit_with_owner(&mut conn, user);
    let opening = finance::set_opening_balance(&mut conn, user, owner, unit, 30_000).unwrap();
    let current = quota(&mut conn, user, unit, owner, d(2026, 3, 31), 10_000);
    import(
        &mut conn,
        user,
        "2026-05-02\t2026-05-02\tTRF Owner\t350\t900",
    )
    .unwrap();
    let tx = first_transaction_id(&conn);
    finance::identify(&mut conn, user, tx, Some(owner), Some(unit), false).unwrap();
    assert_eq!(paid_on(&conn, opening), 30_000);
    assert_eq!(paid_on(&conn, current), 5_000);
    // The debt can still be corrected afterwards: what is paid is derived, not held to it.
    finance::set_opening_balance(&mut conn, user, owner, unit, 20_000).unwrap();
    assert_eq!(paid_on(&conn, current), 10_000);
}

#[test]
fn one_account_income_never_covers_another_accounts_quotas() {
    let (mut conn, user) = world();
    let (unit, owner) = unit_with_owner(&mut conn, user);
    let other_unit = residency::create_unit(&mut conn, user, "1B", "1").unwrap();
    residency::assign(
        &mut conn,
        user,
        &Placement {
            unit_id: other_unit,
            person: PersonRef::New {
                name: "Other".into(),
                email: None,
                phone: None,
            },
            role: UnitRole::Owner,
            start_date: d(2025, 1, 1),
        },
        d(TODAY.0, TODAY.1, TODAY.2),
    )
    .unwrap();
    let other: i64 = conn
        .query_row("SELECT id FROM people WHERE name = 'Other'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let mine = quota(&mut conn, user, unit, owner, d(2025, 1, 31), 10_000);
    let theirs = quota(&mut conn, user, other_unit, other, d(2025, 1, 31), 10_000);
    import(
        &mut conn,
        user,
        "2025-01-03\t2025-01-03\tTR Owner\t250\t5000",
    )
    .unwrap();
    let tx = first_transaction_id(&conn);
    finance::identify(&mut conn, user, tx, Some(owner), Some(unit), false).unwrap();
    // 250 € of income: 100 € cover their quota, 150 € are credit that does not leave the account.
    assert_eq!((paid_on(&conn, mine), paid_on(&conn, theirs)), (10_000, 0));
    assert_eq!(account_balance(&conn, owner).outstanding, -15_000);
    assert_eq!(account_balance(&conn, other).outstanding, 10_000);

    // Moving the payer moves what it covers.
    finance::identify(&mut conn, user, tx, Some(other), Some(other_unit), false).unwrap();
    assert_eq!((paid_on(&conn, mine), paid_on(&conn, theirs)), (0, 10_000));
}
