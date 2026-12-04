//! Ported from tests/functional/finances.spec.ts (HTTP/CSRF/auth cases do not apply to a
//! desktop app; their service-level behavior is covered here).

use chrono::NaiveDate;
use condo_core::occupancy::UnitRole;
use condo_core::report::ExpenseCategory;
use condo_core::tags::{MatchType, TagCategory};
use condo_db::finance::{self, ImportSummary, NewCharge, TagInput};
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
    finance::classify(&mut conn, user, id, ExpenseCategory::Recurring, true).unwrap();

    assert_eq!(
        import(&mut conn, user, &format!("{first}\n{second}")).unwrap(),
        summary(1, 1)
    );
    let category: String = conn
        .query_row(
            "SELECT category FROM finance_transactions WHERE id = ?1",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(category, "recurring");

    let bad = import(
        &mut conn,
        user,
        &format!("{second}\n2025-02-30\t2025-01-01\tInvalid\t1\t1"),
    );
    assert_eq!(bad.unwrap_err().to_string(), "Movimento 2: Data inválida.");
    assert_eq!(count(&conn, "finance_transactions"), 2);
    // Audit rows: import, classify (tag_saved + classified), import. The failed import adds none.
    assert_eq!(count(&conn, "audit_events"), 4);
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
fn matches_partial_payments_without_overpaying_a_charge_or_spending_income_twice() {
    let (mut conn, user) = world();
    let (unit, owner) = unit_with_owner(&mut conn, user);
    let charge = |conn: &mut Connection, description: &str, due: NaiveDate| {
        finance::create_charge(
            conn,
            user,
            &NewCharge {
                owner_id: owner,
                unit_id: unit,
                description: description.into(),
                due_date: due,
                amount: 10_000,
            },
        )
        .unwrap()
    };
    let january = charge(&mut conn, "January dues", d(2025, 1, 31));
    let february = charge(&mut conn, "February dues", d(2025, 2, 28));

    import(
        &mut conn,
        user,
        "2025-01-03\t2025-01-03\tPayment\t120\t5000",
    )
    .unwrap();
    let tx = first_transaction_id(&conn);
    finance::allocate(&mut conn, user, tx, january, 6_000, true).unwrap();
    finance::allocate(&mut conn, user, tx, january, 4_000, true).unwrap();
    // January is now fully paid.
    assert!(matches!(
        finance::allocate(&mut conn, user, tx, january, 1, true),
        Err(ServiceError::Rejected(_))
    ));
    // Only 2000 of the movement is left.
    assert!(matches!(
        finance::allocate(&mut conn, user, tx, february, 2_001, true),
        Err(ServiceError::Rejected(_))
    ));
    finance::allocate(&mut conn, user, tx, february, 2_000, true).unwrap();

    let data = finance::list(&conn).unwrap();
    assert_eq!(data.payments.iter().map(|p| p.amount).sum::<i64>(), 12_000);
    assert_eq!(data.payments.len(), 2); // repeated allocations to one charge accumulate in one row
    assert_eq!(data.accounts.len(), 1);

    finance::unallocate(&mut conn, user, data.payments[0].id).unwrap();
    assert_eq!(count(&conn, "finance_payments"), 1);
    let unmatched: i64 = conn
        .query_row(
            "SELECT count(*) FROM audit_events WHERE action = 'finance.payment_unmatched'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(unmatched, 1);
    assert!(matches!(
        finance::unallocate(&mut conn, user, 9999),
        Err(ServiceError::NotFound(_))
    ));
}

#[test]
fn rejects_non_positive_amounts_expenses_and_unknown_ids_when_allocating() {
    let (mut conn, user) = world();
    let (unit, owner) = unit_with_owner(&mut conn, user);
    let charge = finance::create_charge(
        &mut conn,
        user,
        &NewCharge {
            owner_id: owner,
            unit_id: unit,
            description: "Quota".into(),
            due_date: d(2025, 1, 31),
            amount: 5_000,
        },
    )
    .unwrap();
    import(
        &mut conn,
        user,
        "2025-01-03\t2025-01-03\tBank fee\t-7,50\t4922,11\n2025-01-04\t2025-01-04\tPayer\t50\t5000",
    )
    .unwrap();
    let expense: i64 = conn
        .query_row(
            "SELECT id FROM finance_transactions WHERE amount < 0",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let income: i64 = conn
        .query_row(
            "SELECT id FROM finance_transactions WHERE amount > 0",
            [],
            |r| r.get(0),
        )
        .unwrap();
    for amount in [0, -5] {
        assert!(matches!(
            finance::allocate(&mut conn, user, income, charge, amount, false),
            Err(ServiceError::Rejected(_))
        ));
    }
    assert!(matches!(
        finance::allocate(&mut conn, user, expense, charge, 100, false),
        Err(ServiceError::Rejected(_))
    ));
    assert!(matches!(
        finance::allocate(&mut conn, user, 9999, charge, 100, false),
        Err(ServiceError::NotFound(_))
    ));
    assert!(matches!(
        finance::allocate(&mut conn, user, income, 9999, 100, false),
        Err(ServiceError::NotFound(_))
    ));
    assert_eq!(count(&conn, "finance_payments"), 0);
}

#[test]
fn a_remembered_payer_name_cannot_be_split_across_owners() {
    let (mut conn, user) = world();
    let (unit, owner) = unit_with_owner(&mut conn, user);
    let second_unit = residency::create_unit(&mut conn, user, "1B", "1").unwrap();
    residency::assign(
        &mut conn,
        user,
        &Placement {
            unit_id: second_unit,
            person: PersonRef::New {
                name: "Other".into(),
                email: None,
                phone: None,
            },
            role: UnitRole::Owner,
            start_date: d(2025, 1, 1),
        },
        d(2025, 6, 15),
    )
    .unwrap();
    let other: i64 = conn
        .query_row("SELECT id FROM people WHERE name = 'Other'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let mk = |conn: &mut Connection, r, u| {
        finance::create_charge(
            conn,
            user,
            &NewCharge {
                owner_id: r,
                unit_id: u,
                description: "Quota".into(),
                due_date: d(2025, 1, 31),
                amount: 10_000,
            },
        )
        .unwrap()
    };
    let a = mk(&mut conn, owner, unit);
    let b = mk(&mut conn, other, second_unit);
    import(
        &mut conn,
        user,
        "2025-01-03\t2025-01-03\tShared payer\t150\t5000",
    )
    .unwrap();
    let tx = first_transaction_id(&conn);
    finance::allocate(&mut conn, user, tx, a, 5_000, false).unwrap();
    let remembered = finance::allocate(&mut conn, user, tx, b, 5_000, true);
    assert!(
        matches!(&remembered, Err(ServiceError::Rejected(m)) if m.contains("partilhado")),
        "{remembered:?}"
    );
    finance::allocate(&mut conn, user, tx, b, 5_000, false).unwrap();
    assert_eq!(count(&conn, "finance_tags"), 0);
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
fn learns_expense_names_once_and_applies_saved_tags_only_to_new_imports() {
    let (mut conn, user) = world();
    let original = "2025-01-03\t2025-01-03\tBank fee\t-7,50\t4922,11";
    import(&mut conn, user, original).unwrap();
    let first = first_transaction_id(&conn);
    finance::classify(&mut conn, user, first, ExpenseCategory::Recurring, true).unwrap();
    let mut data = finance::list(&conn).unwrap();
    assert_eq!(data.tags.len(), 1);

    import(
        &mut conn,
        user,
        &format!("{original}\n2025-02-03\t2025-02-03\tBANK FEE\t-8,50\t4913,61"),
    )
    .unwrap();
    data = finance::list(&conn).unwrap();
    assert_eq!(data.transactions[0].category, ExpenseCategory::Recurring);
    assert_eq!(data.transactions[0].tag_id, Some(data.tags[0].tag.id));

    finance::save_tag(
        &mut conn,
        user,
        &TagInput {
            name: "Bank charges".into(),
            pattern: "Bank fee".into(),
            match_type: MatchType::Contains,
            category: TagCategory::Extraordinary,
            owner_id: None,
            unit_id: None,
        },
        Some(data.tags[0].tag.id),
    )
    .unwrap();
    import(
        &mut conn,
        user,
        "2025-03-03\t2025-03-03\tBank fee REF 123\t-9\t4904,61",
    )
    .unwrap();
    data = finance::list(&conn).unwrap();
    assert_eq!(
        data.transactions[0].category,
        ExpenseCategory::Extraordinary
    );
    assert_eq!(data.transactions[1].category, ExpenseCategory::Recurring); // earlier import untouched

    finance::delete_tag(&mut conn, user, data.tags[0].tag.id).unwrap();
    import(
        &mut conn,
        user,
        "2025-04-03\t2025-04-03\tBank fee REF 456\t-9\t4895,61",
    )
    .unwrap();
    data = finance::list(&conn).unwrap();
    assert_eq!(data.transactions[0].category, ExpenseCategory::Unclassified);
    assert_eq!(
        data.transactions[1].category,
        ExpenseCategory::Extraordinary
    ); // preserved after delete
    assert_eq!(data.transactions[1].tag_id, None);
}

#[test]
fn remembers_owner_payment_names_without_automatically_settling_future_quotas() {
    let (mut conn, user) = world();
    let (unit, owner) = unit_with_owner(&mut conn, user);
    let charge = finance::create_charge(
        &mut conn,
        user,
        &NewCharge {
            owner_id: owner,
            unit_id: unit,
            description: "Quota".into(),
            due_date: d(2025, 1, 31),
            amount: 20_000,
        },
    )
    .unwrap();
    import(
        &mut conn,
        user,
        "2025-01-03\t2025-01-03\tTR Owner\t100\t5000",
    )
    .unwrap();
    let first = first_transaction_id(&conn);
    finance::allocate(&mut conn, user, first, charge, 10_000, true).unwrap();

    import(
        &mut conn,
        user,
        "2025-02-03\t2025-02-03\tTR OWNER\t90\t5090",
    )
    .unwrap();
    let mut data = finance::list(&conn).unwrap();
    assert_eq!(data.transactions[0].owner_id, Some(owner));
    assert_eq!(data.transactions[0].unit_id, Some(unit));
    assert_eq!(data.transactions[0].owner_name.as_deref(), Some("Owner"));
    assert_eq!(data.payments.len(), 1); // identified, but no payment was created automatically

    finance::identify(&mut conn, user, data.transactions[0].id, None, None, true).unwrap();
    data = finance::list(&conn).unwrap();
    assert_eq!(data.transactions[0].owner_id, None);
    assert_eq!(data.tags.len(), 1);

    let wrong_account = finance::save_tag(
        &mut conn,
        user,
        &TagInput {
            name: "Wrong account".into(),
            pattern: "Wrong payer".into(),
            match_type: MatchType::Exact,
            category: TagCategory::OwnerPayment,
            owner_id: Some(owner),
            unit_id: Some(999_999),
        },
        None,
    );
    assert!(matches!(wrong_account, Err(ServiceError::Rejected(_))));
    assert_eq!(count(&conn, "finance_tags"), 1);
}

#[test]
fn supports_opt_out_and_the_tag_registry() {
    let (mut conn, user) = world();
    import(
        &mut conn,
        user,
        "2025-01-03\t2025-01-03\tBank fee\t-7,50\t4922,11",
    )
    .unwrap();
    let tx = first_transaction_id(&conn);
    finance::classify(&mut conn, user, tx, ExpenseCategory::Recurring, false).unwrap();
    assert_eq!(count(&conn, "finance_tags"), 0);

    let input = TagInput {
        name: "Bank charges".into(),
        pattern: "Bank fee".into(),
        match_type: MatchType::Contains,
        category: TagCategory::Recurring,
        owner_id: None,
        unit_id: None,
    };
    let tag = finance::save_tag(&mut conn, user, &input, None).unwrap();
    finance::save_tag(
        &mut conn,
        user,
        &TagInput {
            category: TagCategory::Extraordinary,
            ..input.clone()
        },
        Some(tag),
    )
    .unwrap();
    // Saving the same (pattern, type, direction) again updates rather than duplicates.
    let again = finance::save_tag(&mut conn, user, &input, None).unwrap();
    assert_eq!(again, tag);
    assert_eq!(count(&conn, "finance_tags"), 1);

    let invalid = finance::save_tag(
        &mut conn,
        user,
        &TagInput {
            pattern: "Invalid payer".into(),
            category: TagCategory::OwnerPayment,
            ..input.clone()
        },
        None,
    );
    assert!(
        matches!(&invalid, Err(ServiceError::Rejected(m)) if m == "A pessoa indicada não é proprietária desta fração.")
    );
    let short = finance::save_tag(
        &mut conn,
        user,
        &TagInput {
            pattern: "ab".into(),
            ..input.clone()
        },
        None,
    );
    assert!(matches!(short, Err(ServiceError::Rejected(_))));
    assert_eq!(count(&conn, "finance_tags"), 1);

    // Changing an existing tag so it collides with another one is a duplicate, not a crash.
    let other = finance::save_tag(
        &mut conn,
        user,
        &TagInput {
            pattern: "Other name".into(),
            ..input.clone()
        },
        None,
    )
    .unwrap();
    let clash = finance::save_tag(&mut conn, user, &input, Some(other));
    assert!(
        matches!(clash, Err(ServiceError::Duplicate(_))),
        "{clash:?}"
    );

    finance::delete_tag(&mut conn, user, tag).unwrap();
    assert!(matches!(
        finance::delete_tag(&mut conn, user, tag),
        Err(ServiceError::NotFound(_))
    ));
    let deleted: i64 = conn
        .query_row(
            "SELECT count(*) FROM audit_events WHERE action = 'finance.tag_deleted'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(deleted, 1);
}

#[test]
fn classify_only_applies_to_expenses_and_charges_need_a_relationship() {
    let (mut conn, user) = world();
    let (unit, owner) = unit_with_owner(&mut conn, user);
    import(&mut conn, user, "2025-01-03\t2025-01-03\tPayer\t50\t5000").unwrap();
    let income = first_transaction_id(&conn);
    assert!(matches!(
        finance::classify(&mut conn, user, income, ExpenseCategory::Recurring, true),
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
    assert_eq!(count(&conn, "finance_tags"), 1);
}

/// Four quotas of 100 € for the owner, created out of order; returns their ids by due month.
fn four_quotas(conn: &mut Connection, user: i64, unit: i64, owner: i64) -> Vec<i64> {
    [(3, "March"), (1, "January"), (4, "April"), (2, "February")]
        .iter()
        .map(|(month, name)| {
            finance::create_charge(
                conn,
                user,
                &NewCharge {
                    owner_id: owner,
                    unit_id: unit,
                    description: format!("{name} dues"),
                    due_date: d(2025, *month, 28),
                    amount: 10_000,
                },
            )
            .unwrap()
        })
        .collect()
}

fn paid_on(conn: &Connection, charge: i64) -> i64 {
    conn.query_row(
        "SELECT COALESCE(SUM(amount), 0) FROM finance_payments WHERE charge_id = ?1",
        [charge],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn one_lump_payment_settles_the_oldest_quotas_first() {
    let (mut conn, user) = world();
    let (unit, owner) = unit_with_owner(&mut conn, user);
    let [march, january, april, february] = four_quotas(&mut conn, user, unit, owner)[..] else {
        unreachable!()
    };
    import(
        &mut conn,
        user,
        "2025-05-02\t2025-05-02\tTRF Owner\t250\t900",
    )
    .unwrap();
    let tx = first_transaction_id(&conn);

    // Nobody paid it yet as far as the app knows: it asks for the payer first.
    let err = finance::auto_allocate(&mut conn, user, Some(tx)).unwrap_err();
    assert!(matches!(err, ServiceError::Rejected(_)), "{err}");
    assert_eq!(count(&conn, "finance_payments"), 0);

    finance::identify(&mut conn, user, tx, Some(owner), Some(unit), false).unwrap();
    let done = finance::auto_allocate(&mut conn, user, Some(tx)).unwrap();
    assert_eq!((done.movements, done.charges, done.amount), (1, 3, 25_000));
    // January and February in full, March half; April untouched.
    assert_eq!(
        [january, february, march, april].map(|c| paid_on(&conn, c)),
        [10_000, 10_000, 5_000, 0]
    );

    // Running it again finds nothing left to assign.
    assert!(matches!(
        finance::auto_allocate(&mut conn, user, Some(tx)),
        Err(ServiceError::Rejected(_))
    ));
    assert_eq!(
        finance::auto_allocate(&mut conn, user, None).unwrap(),
        finance::AutoAllocated::default()
    );
    let audited: i64 = conn
        .query_row(
            "SELECT count(*) FROM audit_events WHERE action = 'finance.payment_auto_matched'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(audited, 1);
}

#[test]
fn a_second_payment_continues_where_the_first_stopped_and_extra_money_stays_unassigned() {
    let (mut conn, user) = world();
    let (unit, owner) = unit_with_owner(&mut conn, user);
    let quotas = four_quotas(&mut conn, user, unit, owner);
    import(
        &mut conn,
        user,
        "2025-05-02\t2025-05-02\tTRF Owner\t150\t900\n2025-06-02\t2025-06-02\tTRF Owner\t400\t1300",
    )
    .unwrap();
    conn.execute(
        "UPDATE finance_transactions SET owner_id = ?1, unit_id = ?2 WHERE amount > 0",
        [owner, unit],
    )
    .unwrap();

    // Everything identified is handled at once, oldest movement first.
    let done = finance::auto_allocate(&mut conn, user, None).unwrap();
    assert_eq!((done.movements, done.amount), (2, 40_000));
    for quota in &quotas {
        assert_eq!(paid_on(&conn, *quota), 10_000);
    }
    // 550 € arrived for 400 € owed: 150 € is still unassigned.
    let left: i64 = conn
        .query_row(
            "SELECT SUM(amount) - (SELECT SUM(amount) FROM finance_payments) FROM finance_transactions",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 15_000);
}

#[test]
fn a_payment_is_never_put_on_someone_elses_quotas() {
    let (mut conn, user) = world();
    let (unit, owner) = unit_with_owner(&mut conn, user);
    let quotas = four_quotas(&mut conn, user, unit, owner);
    // A second owner, in another unit, with a quota of their own.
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
    let theirs = finance::create_charge(
        &mut conn,
        user,
        &NewCharge {
            owner_id: other,
            unit_id: other_unit,
            description: "Dues".into(),
            due_date: d(2024, 1, 1),
            amount: 10_000,
        },
    )
    .unwrap();

    import(
        &mut conn,
        user,
        "2025-05-02\t2025-05-02\tTRF Owner\t100\t900",
    )
    .unwrap();
    let tx = first_transaction_id(&conn);
    finance::identify(&mut conn, user, tx, Some(owner), Some(unit), false).unwrap();
    finance::auto_allocate(&mut conn, user, None).unwrap();
    assert_eq!(paid_on(&conn, theirs), 0);
    assert_eq!(paid_on(&conn, quotas[1]), 10_000);

    // Unknown movements are refused.
    assert!(matches!(
        finance::auto_allocate(&mut conn, user, Some(999)),
        Err(ServiceError::NotFound(_))
    ));
}

// --- Opening balance (debt carried over from before the app) ---------------------------------

fn paid_of(conn: &Connection, charge: i64) -> i64 {
    conn.query_row(
        "SELECT COALESCE(SUM(amount), 0) FROM finance_payments WHERE charge_id = ?1",
        [charge],
        |r| r.get(0),
    )
    .unwrap()
}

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
    let (charges, payments) = finance::ledger(&conn).unwrap();
    let balances = condo_core::balances::finance_balances(&charges, &payments, d(2026, 3, 1));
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
fn an_opening_balance_cannot_drop_below_what_was_already_paid_and_is_paid_first() {
    let (mut conn, user) = world();
    let (unit, owner) = unit_with_owner(&mut conn, user);
    let opening = finance::set_opening_balance(&mut conn, user, owner, unit, 30_000).unwrap();
    let current = finance::create_charge(
        &mut conn,
        user,
        &NewCharge {
            owner_id: owner,
            unit_id: unit,
            description: "Quota 2026".into(),
            due_date: d(2026, 3, 31),
            amount: 10_000,
        },
    )
    .unwrap();
    import(
        &mut conn,
        user,
        "2026-05-02\t2026-05-02\tTRF Owner\t350\t900",
    )
    .unwrap();
    conn.execute(
        "UPDATE finance_transactions SET owner_id = ?1, unit_id = ?2",
        [owner, unit],
    )
    .unwrap();

    // Automatic allocation is oldest first, so the carried-over debt is settled before the quota.
    finance::auto_allocate(&mut conn, user, None).unwrap();
    assert_eq!(paid_of(&conn, opening), 30_000);
    assert_eq!(paid_of(&conn, current), 5_000);

    // Lowering it under the 300 € already paid is refused; down to exactly that is fine.
    assert!(matches!(
        finance::set_opening_balance(&mut conn, user, owner, unit, 29_999),
        Err(ServiceError::Rejected(_))
    ));
    finance::set_opening_balance(&mut conn, user, owner, unit, 30_000).unwrap();
}

#[test]
fn opening_balances_do_not_add_a_year_of_their_own() {
    let (mut conn, user) = world();
    let (unit, owner) = unit_with_owner(&mut conn, user);
    finance::set_opening_balance(&mut conn, user, owner, unit, 30_000).unwrap();
    assert_eq!(finance::years(&conn).unwrap(), Vec::<i32>::new());
}

#[test]
fn an_opening_credit_offsets_the_debt_of_its_own_account_only_and_cannot_be_paid() {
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

    let (charges, payments) = finance::ledger(&conn).unwrap();
    assert_eq!(charges[0].amount, -20_000);
    let today = d(2026, 3, 1);
    let account = &condo_core::balances::finance_balances(&charges, &payments, today).accounts[0];
    assert_eq!((account.outstanding, account.overdue), (30_000, 30_000));
    assert_eq!((account.quotas, account.charged), (1, 50_000));

    // Money cannot be put on a credit, by hand or automatically.
    import(
        &mut conn,
        user,
        "2026-02-02\t2026-02-02\tTRF Owner\t100\t900",
    )
    .unwrap();
    let movement = first_transaction_id(&conn);
    assert!(matches!(
        finance::allocate(&mut conn, user, movement, credit, 5_000, false),
        Err(ServiceError::Rejected(_))
    ));
    conn.execute(
        "UPDATE finance_transactions SET owner_id = ?1, unit_id = ?2",
        [owner, unit],
    )
    .unwrap();
    finance::auto_allocate(&mut conn, user, None).unwrap();
    assert_eq!(paid_of(&conn, credit), 0);

    // A credit may become a debt and back while nothing has been paid on it.
    finance::set_opening_balance(&mut conn, user, owner, unit, 7_000).unwrap();
    finance::set_opening_balance(&mut conn, user, owner, unit, -3_000).unwrap();
    assert_eq!(count(&conn, "finance_charges"), 2);
}

#[test]
fn a_debt_that_was_paid_cannot_turn_into_a_credit() {
    let (mut conn, user) = world();
    let (unit, owner) = unit_with_owner(&mut conn, user);
    let debt = finance::set_opening_balance(&mut conn, user, owner, unit, 10_000).unwrap();
    import(
        &mut conn,
        user,
        "2026-02-02\t2026-02-02\tTRF Owner\t40\t900",
    )
    .unwrap();
    let movement = first_transaction_id(&conn);
    finance::allocate(&mut conn, user, movement, debt, 4_000, false).unwrap();
    assert!(matches!(
        finance::set_opening_balance(&mut conn, user, owner, unit, -10_000),
        Err(ServiceError::Rejected(_))
    ));
}
