//! Providers of services, their contact details and their names in the bank statement.

use condo_core::names::{LinkTarget, MatchType};
use condo_core::providers::ProviderKind;
use condo_db::finance;
use condo_db::providers::{self, ProviderInput, ProviderNameInput};
use condo_db::{open_in_memory, users, ServiceError};
use rusqlite::Connection;

const IBAN: &str = "PT50 0002 0123 1234 5678 9015 4";

fn world() -> (Connection, i64) {
    let conn = open_in_memory().unwrap();
    let actor = users::insert(&conn, None, "providers@example.test", "hash").unwrap();
    (conn, actor)
}

fn input(kind: ProviderKind, name: &str) -> ProviderInput {
    ProviderInput {
        kind,
        name: name.into(),
        contact_name: "Joaquim Gonçalves".into(),
        email: "geral@aria.example.test".into(),
        phone: "+351 210 000 001".into(),
        iban: IBAN.into(),
        note: "Débito direto".into(),
    }
}

fn name(pattern: &str) -> ProviderNameInput {
    ProviderNameInput {
        pattern: pattern.into(),
        match_type: MatchType::Contains,
    }
}

fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

#[test]
fn stores_the_details_and_normalizes_the_iban() {
    let (mut conn, user) = world();
    let id = providers::create(&mut conn, user, &input(ProviderKind::Electricity, "Ária")).unwrap();
    let all = providers::list(&conn).unwrap();
    assert_eq!(all.len(), 1);
    let p = &all[0];
    assert_eq!(p.id, id);
    assert_eq!(p.iban.as_deref(), Some("PT50000201231234567890154"));
    assert_eq!(p.iban_display().as_deref(), Some(IBAN));
    assert_eq!(p.contact_name.as_deref(), Some("Joaquim Gonçalves"));
    assert_eq!(p.note.as_deref(), Some("Débito direto"));
    assert_eq!(count(&conn, "audit_events"), 1);
}

#[test]
fn only_the_name_is_required_but_what_is_given_must_be_valid() {
    let (mut conn, user) = world();
    let blank = ProviderInput {
        contact_name: "".into(),
        email: "".into(),
        phone: " ".into(),
        iban: "".into(),
        note: "".into(),
        ..input(ProviderKind::Water, "Águas")
    };
    providers::create(&mut conn, user, &blank).unwrap();
    let p = &providers::list(&conn).unwrap()[0];
    assert_eq!(
        (&p.email, &p.phone, &p.iban, &p.note),
        (&None, &None, &None, &None)
    );

    for bad in [
        ProviderInput {
            name: "  ".into(),
            ..input(ProviderKind::Cleaning, "x")
        },
        ProviderInput {
            iban: "PT50 0002 0123 1234 5678 9015 5".into(),
            ..input(ProviderKind::Cleaning, "x")
        },
        ProviderInput {
            email: "not an email".into(),
            ..input(ProviderKind::Cleaning, "x")
        },
        ProviderInput {
            phone: "abc".into(),
            ..input(ProviderKind::Cleaning, "x")
        },
    ] {
        let result = providers::create(&mut conn, user, &bad);
        assert!(
            matches!(result, Err(ServiceError::InvalidInput(_))),
            "{bad:?}"
        );
    }
    assert_eq!(count(&conn, "providers"), 1);
}

#[test]
fn there_is_one_provider_per_kind_except_other() {
    let (mut conn, user) = world();
    providers::create(&mut conn, user, &input(ProviderKind::Bank, "Banco A")).unwrap();
    let second = providers::create(&mut conn, user, &input(ProviderKind::Bank, "Banco B"));
    assert!(matches!(second, Err(ServiceError::Rejected(_))));

    providers::create(&mut conn, user, &input(ProviderKind::Other, "Jardinagem")).unwrap();
    providers::create(&mut conn, user, &input(ProviderKind::Other, "Elevadores")).unwrap();

    // Moving a provider onto a kind already taken is refused; keeping its own kind is fine.
    let water = providers::create(&mut conn, user, &input(ProviderKind::Water, "Águas")).unwrap();
    let onto_bank = providers::update(&mut conn, user, water, &input(ProviderKind::Bank, "Águas"));
    assert!(matches!(onto_bank, Err(ServiceError::Rejected(_))));
    providers::update(
        &mut conn,
        user,
        water,
        &input(ProviderKind::Water, "Águas do Tejo"),
    )
    .unwrap();
    assert!(providers::list(&conn)
        .unwrap()
        .iter()
        .any(|p| p.name == "Águas do Tejo"));
}

#[test]
fn provider_names_link_imported_movements_to_the_provider() {
    let (mut conn, user) = world();
    let id = providers::create(&mut conn, user, &input(ProviderKind::Electricity, "Ária")).unwrap();
    providers::save_name(&mut conn, user, id, &name("aria energia"), None).unwrap();

    finance::import_statement(
        &mut conn,
        user,
        "2025-01-03\t2025-01-03\tDD ARIA ENERGIA REF 99\t-75,00\t4000,00",
    )
    .unwrap();
    let data = finance::list(&conn).unwrap();
    let movement = &data.transactions[0];
    assert_eq!(movement.provider_id, Some(id));
    assert_eq!(movement.provider_name.as_deref(), Some("Ária"));
    assert_eq!(data.names[0].name.target, LinkTarget::Provider(id));
    assert_eq!(data.names[0].provider_name.as_deref(), Some("Ária"));

    let listed = &providers::list(&conn).unwrap()[0];
    assert_eq!(listed.names.len(), 1);
    assert_eq!(listed.names[0].pattern, "ARIA ENERGIA");
}

#[test]
fn renaming_a_provider_keeps_its_names_and_editing_a_name_keeps_it_linked() {
    let (mut conn, user) = world();
    let id = providers::create(&mut conn, user, &input(ProviderKind::Electricity, "Ária")).unwrap();
    let name_id = providers::save_name(&mut conn, user, id, &name("aria energia"), None).unwrap();

    providers::update(
        &mut conn,
        user,
        id,
        &input(ProviderKind::Electricity, "Ária Energia SA"),
    )
    .unwrap();
    providers::save_name(
        &mut conn,
        user,
        id,
        &name("aria energia lda"),
        Some(name_id),
    )
    .unwrap();

    let data = finance::list(&conn).unwrap();
    assert_eq!(data.names.len(), 1);
    assert_eq!(data.names[0].name.pattern, "ARIA ENERGIA LDA");
    assert_eq!(data.names[0].name.target, LinkTarget::Provider(id));
    assert_eq!(
        data.names[0].provider_name.as_deref(),
        Some("Ária Energia SA")
    );
}

#[test]
fn a_name_in_the_statement_belongs_to_one_provider() {
    let (mut conn, user) = world();
    let power =
        providers::create(&mut conn, user, &input(ProviderKind::Electricity, "Ária")).unwrap();
    let water = providers::create(&mut conn, user, &input(ProviderKind::Water, "Águas")).unwrap();
    providers::save_name(&mut conn, user, power, &name("energia"), None).unwrap();

    let stolen = providers::save_name(&mut conn, user, water, &name("Energia"), None);
    assert!(matches!(stolen, Err(ServiceError::Rejected(_))));

    // A name of one provider cannot be edited through another.
    let name_id = finance::list(&conn).unwrap().names[0].name.id;
    assert!(matches!(
        providers::save_name(&mut conn, user, water, &name("outra"), Some(name_id)),
        Err(ServiceError::NotFound(_))
    ));
    assert!(matches!(
        providers::save_name(&mut conn, user, 999, &name("outra"), None),
        Err(ServiceError::NotFound(_))
    ));
}

#[test]
fn deleting_a_provider_removes_its_names_and_unlinks_its_movements() {
    let (mut conn, user) = world();
    let id =
        providers::create(&mut conn, user, &input(ProviderKind::Cleaning, "Brilhante")).unwrap();
    providers::save_name(&mut conn, user, id, &name("brilhante"), None).unwrap();
    finance::import_statement(
        &mut conn,
        user,
        "2025-01-03\t2025-01-03\tTRF BRILHANTE\t-120,00\t4000,00",
    )
    .unwrap();

    providers::delete(&mut conn, user, id).unwrap();
    assert!(providers::list(&conn).unwrap().is_empty());
    let data = finance::list(&conn).unwrap();
    assert!(data.names.is_empty());
    // The movement no longer points at a provider: it is an unexpected expense.
    assert_eq!(data.transactions[0].provider_id, None);
    assert!(matches!(
        providers::delete(&mut conn, user, id),
        Err(ServiceError::NotFound(_))
    ));
    // The kind is free again.
    providers::create(&mut conn, user, &input(ProviderKind::Cleaning, "Outra")).unwrap();
}

#[test]
fn saving_a_name_links_movements_already_imported_but_not_ones_a_person_decided() {
    let (mut conn, user) = world();
    finance::import_statement(
        &mut conn,
        user,
        "2025-01-03\t2025-01-03\tDD ARIA ENERGIA REF 1\t-75,00\t4000,00\n\
         2025-02-03\t2025-02-03\tDD ARIA ENERGIA REF 2\t-80,00\t3920,00\n\
         2025-02-04\t2025-02-04\tOUTRA COISA\t-10,00\t3910,00",
    )
    .unwrap();
    // The person already decided about the February one.
    let february: i64 = conn
        .query_row(
            "SELECT id FROM finance_transactions WHERE description LIKE '%REF 2'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let other = providers::create(&mut conn, user, &input(ProviderKind::Water, "Águas")).unwrap();
    finance::link_provider(&mut conn, user, february, Some(other), false).unwrap();

    let id = providers::create(&mut conn, user, &input(ProviderKind::Electricity, "Ária")).unwrap();
    providers::save_name(&mut conn, user, id, &name("aria energia"), None).unwrap();

    let data = finance::list(&conn).unwrap();
    let by = |text: &str| {
        data.transactions
            .iter()
            .find(|t| t.description.contains(text))
            .unwrap()
    };
    assert_eq!(by("REF 1").provider_id, Some(id));
    assert_eq!(by("REF 2").provider_id, Some(other));
    assert_eq!(by("OUTRA").provider_id, None);
}

#[test]
fn a_name_saved_later_links_earlier_unlinked_movements_too() {
    let (mut conn, user) = world();
    let bank = providers::create(&mut conn, user, &input(ProviderKind::Bank, "Banco")).unwrap();
    finance::import_statement(
        &mut conn,
        user,
        "2025-01-03\t2025-01-03\tBANK FEE\t-7,50\t4922,11",
    )
    .unwrap();
    assert_eq!(
        finance::list(&conn).unwrap().transactions[0].provider_id,
        None
    );
    finance::save_name(
        &mut conn,
        user,
        &finance::NameInput {
            pattern: "bank fee".into(),
            match_type: MatchType::Exact,
            target: LinkTarget::Provider(bank),
        },
        None,
    )
    .unwrap();
    let data = finance::list(&conn).unwrap();
    assert_eq!(data.transactions[0].provider_id, Some(bank));
}
