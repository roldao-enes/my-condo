//! Planning the year's budget, what each owner pays, and an owner's quotas on the People page.

mod common;

use chrono::{TimeZone, Utc};
use common::{add_unit, rows, setup_admin, Harness};
use condo_core::locale::money;
use slint::Model;

fn onboard(h: &Harness, unit_index: i32, name: &str) {
    h.backend().invoke_onboard(
        unit_index,
        false,
        0,
        name.into(),
        "".into(),
        "".into(),
        0,
        "01/01/2025".into(),
    );
}

fn tile(h: &Harness, index: usize) -> String {
    h.backend()
        .get_fin_budget_tiles()
        .row_data(index)
        .unwrap()
        .value
        .to_string()
}

#[test]
fn planning_a_year_splits_expenses_and_fund_equally_between_the_owners() {
    let h = Harness::fresh();
    setup_admin(&h);
    h.tall();
    for (label, floor) in [("1.º Esq.", "1"), ("1.º Dto.", "1"), ("2.º Esq.", "2")] {
        add_unit(&h, label, floor);
    }
    // Only two of the three units have an owner: they are the ones who share the budget.
    onboard(&h, 1, "Maria Silva");
    onboard(&h, 2, "Rui Carvalho");

    h.click("Fornecedores");
    h.click("Novo fornecedor");
    h.type_into("Nome", "Limpezas Brilhante");
    h.click("Guardar fornecedor");
    assert_eq!(h.dialog(), "", "{}", h.error());

    h.click("Finanças");
    h.backend().invoke_fin_set_view(3);
    assert_eq!(h.backend().get_fin_budget_lines().row_count(), 0);
    assert_eq!(tile(&h, 0), money(0));
    assert!(h.backend().get_fin_budget_empty().contains("Adicione"));
    assert!(!h.backend().get_fin_budget_can_copy());

    // A line for a provider is named after it when no other name is given.
    h.click("Nova despesa");
    assert_eq!(h.dialog(), "budget-line");
    h.backend()
        .invoke_save_budget_line(-1, 0, "Limpeza".into(), "abc".into());
    assert!(!h.error().is_empty());
    assert_eq!(h.dialog(), "budget-line");
    h.backend()
        .invoke_save_budget_line(-1, 1, "".into(), "1.200,00".into());
    assert_eq!(h.dialog(), "", "{}", h.error());
    let lines = rows(h.backend().get_fin_budget_lines());
    assert_eq!(lines[0].label.as_str(), "Limpezas Brilhante");
    assert_eq!(lines[0].provider.as_str(), "Limpezas Brilhante");

    h.backend().invoke_open_budget_line(-1);
    h.backend()
        .invoke_save_budget_line(-1, 0, "Seguro do edifício".into(), "600,00".into());
    assert_eq!(h.dialog(), "", "{}", h.error());

    h.click("Definir fundo");
    assert_eq!(h.dialog(), "budget-fund");
    h.backend().invoke_save_budget_fund("-1".into());
    assert!(!h.error().is_empty());
    h.backend().invoke_save_budget_fund("300,00".into());
    assert_eq!(h.dialog(), "", "{}", h.error());

    // 1 200 + 600 of expenses and 300 of fund, between the two owners.
    assert_eq!(tile(&h, 0), money(180_000));
    assert_eq!(tile(&h, 1), money(30_000));
    assert_eq!(tile(&h, 2), money(210_000));
    assert_eq!(tile(&h, 3), money(105_000));
    let lines = rows(h.backend().get_fin_budget_lines());
    assert_eq!(lines.len(), 2);
    assert!((lines[0].share - 2.0 / 3.0).abs() < 1e-6);

    h.snapshot("80-budget");
    h.click("Nova despesa");
    h.snapshot("81-budget-line-dialog");
    h.backend().invoke_close_dialog();

    // A line can be edited, and removed.
    h.backend().invoke_open_budget_line(lines[1].id);
    assert_eq!(h.backend().get_budget_draft().amount.as_str(), "600,00");
    h.backend()
        .invoke_save_budget_line(lines[1].id, 0, "Seguro".into(), "300,00".into());
    assert_eq!(tile(&h, 3), money(90_000));
    h.backend().invoke_delete_budget_line(lines[0].id);
    assert_eq!(h.backend().get_fin_budget_lines().row_count(), 1);
    assert_eq!(tile(&h, 3), money(30_000));

    let log = h.audit_log();
    assert!(log.contains("finance.budget.line"), "{log}");
    assert!(log.contains("finance.budget.fund"), "{log}");
}

#[test]
fn each_year_has_its_own_budget_and_a_new_one_can_start_from_the_last() {
    let h = Harness::fresh();
    setup_admin(&h);
    h.tall();
    add_unit(&h, "1.º Esq.", "1");
    onboard(&h, 1, "Maria Silva");

    h.click("Finanças");
    h.backend().invoke_fin_set_view(3);
    h.backend()
        .invoke_save_budget_line(-1, 0, "Elevador".into(), "800,00".into());
    h.backend().invoke_save_budget_fund("200,00".into());
    assert_eq!(tile(&h, 3), money(100_000));

    // New Year: the next year is empty, and offers to start from this one.
    h.now
        .set(Utc.with_ymd_and_hms(2026, 1, 10, 10, 0, 0).unwrap());
    h.click("Visão geral");
    h.click("Finanças");
    h.backend().invoke_fin_set_view(3);
    assert_eq!(h.backend().get_fin_budget_lines().row_count(), 0);
    assert!(h.backend().get_fin_budget_can_copy());

    h.click("Copiar do ano anterior");
    assert_eq!(
        h.backend().get_fin_budget_lines().row_count(),
        1,
        "{}",
        h.notice()
    );
    assert_eq!(tile(&h, 3), money(100_000));
    assert!(!h.backend().get_fin_budget_can_copy());

    // Changing 2026 leaves 2025 alone (2025 is row 1 of the year selector).
    h.backend().invoke_save_budget_fund("0".into());
    assert_eq!(tile(&h, 3), money(80_000));
    h.backend().invoke_select_year(1);
    assert_eq!(tile(&h, 3), money(100_000));
}

#[test]
fn an_owner_shows_how_much_of_their_quotas_is_paid() {
    let h = Harness::fresh();
    setup_admin(&h);
    h.tall();
    add_unit(&h, "1.º Esq.", "1");
    add_unit(&h, "1.º Dto.", "1");
    onboard(&h, 1, "Maria Silva");
    onboard(&h, 2, "Rui Carvalho");

    h.click("Pessoas");
    let owners = rows(h.backend().get_relationships());
    assert_eq!(owners.len(), 2);
    assert!(owners.iter().all(|o| !o.has_balance));

    // Quotas for Maria only; nothing is paid yet, and it is not overdue until its due date.
    h.click("Finanças");
    h.click("Registar quota");
    h.backend().invoke_create_charge(
        1,
        "Quota anual".into(),
        "31/12/2030".into(),
        "1.200,00".into(),
    );
    assert_eq!(h.dialog(), "", "{}", h.error());

    h.click("Pessoas");
    let owners = rows(h.backend().get_relationships());
    let maria = owners.iter().find(|o| o.name == "Maria Silva").unwrap();
    assert!(maria.has_balance);
    assert_eq!(maria.charged.as_str(), money(120_000));
    assert_eq!(maria.paid.as_str(), money(0));
    assert_eq!(maria.outstanding.as_str(), money(120_000));
    assert_eq!(maria.progress, 0.0);
    assert!(maria.owing);
    assert!(!maria.overdue);
    h.snapshot("82-owner-quotas");
    let rui = owners.iter().find(|o| o.name == "Rui Carvalho").unwrap();
    assert!(!rui.has_balance);

    // Past its due date the same quota is overdue.
    h.now
        .set(Utc.with_ymd_and_hms(2031, 1, 5, 10, 0, 0).unwrap());
    h.click("Visão geral");
    h.click("Pessoas");
    let owners = rows(h.backend().get_relationships());
    let maria = owners.iter().find(|o| o.name == "Maria Silva").unwrap();
    assert!(maria.overdue);
}

#[test]
fn the_budget_can_be_issued_as_quotas_once() {
    let h = Harness::fresh();
    setup_admin(&h);
    h.tall();
    add_unit(&h, "1.º Esq.", "1");
    add_unit(&h, "1.º Dto.", "1");
    onboard(&h, 1, "Maria Silva");
    onboard(&h, 2, "Rui Carvalho");

    h.click("Finanças");
    h.backend().invoke_fin_set_view(3);
    // Nothing planned: nothing to issue.
    assert!(!h.backend().get_fin_budget_can_emit());

    h.backend()
        .invoke_save_budget_line(-1, 0, "Limpeza".into(), "1.200,00".into());
    assert!(h.backend().get_fin_budget_can_emit());
    h.click("Emitir quotas");
    assert_eq!(h.dialog(), "budget-emit");
    assert!(h
        .backend()
        .get_budget_emit_summary()
        .contains("2 proprietários"));
    h.snapshot("83-budget-emit-dialog");

    // A bad date is explained and nothing is issued.
    h.backend()
        .invoke_emit_budget("Quota 2025".into(), "31/02/2025".into(), 0);
    assert!(!h.error().is_empty());
    assert_eq!(h.backend().get_fin_charges().row_count(), 0);

    // Three instalments (picker row 2): two owners, three quotas each.
    h.backend()
        .invoke_emit_budget("Quota 2025".into(), "31/01/2025".into(), 2);
    assert_eq!(h.dialog(), "", "{}", h.error());
    assert_eq!(h.backend().get_fin_charges().row_count(), 6);
    assert!(!h.backend().get_fin_budget_can_emit());
    assert!(!h.backend().get_fin_budget_emitted().is_empty());
    h.snapshot("84-budget-emitted");

    // Each owner now owes their 600 €, still all unpaid.
    h.click("Pessoas");
    let owners = rows(h.backend().get_relationships());
    assert!(owners
        .iter()
        .all(|o| o.has_balance && o.charged.as_str() == money(60_000) && o.progress == 0.0));

    // The button is gone for good.
    h.click("Finanças");
    h.backend().invoke_fin_set_view(3);
    h.backend().invoke_open_budget_emit();
    h.backend()
        .invoke_emit_budget("Outra".into(), "31/01/2025".into(), 0);
    assert!(h.error().contains("já foram emitidas"), "{}", h.error());
}

#[test]
fn a_lump_payment_settles_the_oldest_instalments_and_updates_the_owner_row() {
    let h = Harness::fresh();
    let script = h.script();
    setup_admin(&h);
    h.tall();
    add_unit(&h, "1.º Esq.", "1");
    add_unit(&h, "1.º Dto.", "1");
    onboard(&h, 1, "Maria Silva");
    onboard(&h, 2, "Rui Carvalho");

    // 1 200 € of budget between two owners: 600 € each, in four instalments of 150 €.
    h.click("Finanças");
    h.backend().invoke_fin_set_view(3);
    h.backend()
        .invoke_save_budget_line(-1, 0, "Limpeza".into(), "1.200,00".into());
    h.backend().invoke_open_budget_emit();
    h.backend()
        .invoke_emit_budget("Quota 2025".into(), "31/01/2025".into(), 3);
    assert_eq!(h.dialog(), "", "{}", h.error());

    // Maria sends 450 € at once, with a reference the app has never seen.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("statement.tsv");
    std::fs::write(
        &file,
        "2025-03-03\t2025-03-03\tTRF M SILVA ANUAL\t450\t1000\n",
    )
    .unwrap();
    *script.statement.borrow_mut() = Some(file);
    h.click("Importar extrato");
    assert_eq!(
        h.backend().get_notice_kind().as_str(),
        "success",
        "{}",
        h.notice()
    );
    h.backend().invoke_fin_set_view(0);
    let tx = rows(h.backend().get_fin_tx())[0].id;

    // It cannot be placed until the payer is known.
    h.backend().invoke_open_payment(tx);
    h.backend().invoke_auto_allocate(tx);
    assert!(h.error().contains("Identifique"), "{}", h.error());

    // Identified (picker row 1 is Maria), one click settles the three oldest instalments.
    h.backend().invoke_identify(tx, 1, true);
    h.backend().invoke_auto_allocate(tx);
    assert_eq!(h.error(), "");
    assert_eq!(
        h.dialog(),
        "payment",
        "the dialog stays open to show what was matched"
    );
    assert_eq!(rows(h.backend().get_pay_matches()).len(), 3);
    assert!(h.notice().contains("3 quotas"), "{}", h.notice());
    h.snapshot("85-auto-allocated");
    h.backend().invoke_close_dialog();

    h.click("Pessoas");
    let owners = rows(h.backend().get_relationships());
    let maria = owners.iter().find(|o| o.name == "Maria Silva").unwrap();
    assert_eq!(maria.quotas.as_str(), "3 de 4 quotas pagas");
    assert_eq!(maria.progress, 0.75);
    assert!(maria.owing);
    let rui = owners.iter().find(|o| o.name == "Rui Carvalho").unwrap();
    assert_eq!(rui.quotas.as_str(), "0 de 4 quotas pagas");
    h.snapshot("86-owner-quotas-paid");

    // Bulk: nothing identified is left to place.
    h.click("Finanças");
    h.backend().invoke_fin_set_view(2);
    h.backend().invoke_auto_allocate(-1);
    assert!(
        h.notice().starts_with("Nada para associar"),
        "{}",
        h.notice()
    );
}

#[test]
fn a_dialog_taller_than_the_window_scrolls_instead_of_overflowing() {
    let h = Harness::fresh();
    let script = h.script();
    setup_admin(&h);
    // Deliberately not `tall()`: the window stays 800 px high.
    add_unit(&h, "1.º Esq.", "1");
    onboard(&h, 1, "Maria Silva");

    // Twelve monthly instalments, all settled by one transfer: twelve matches in one dialog.
    h.click("Finanças");
    h.backend().invoke_fin_set_view(3);
    h.backend()
        .invoke_save_budget_line(-1, 0, "Limpeza".into(), "1.200,00".into());
    h.backend().invoke_open_budget_emit();
    h.backend()
        .invoke_emit_budget("Quota 2025".into(), "31/01/2025".into(), 5);
    assert_eq!(h.dialog(), "", "{}", h.error());
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("statement.tsv");
    std::fs::write(
        &file,
        "2025-03-03\t2025-03-03\tTRF M SILVA ANUAL\t1200\t1000\n",
    )
    .unwrap();
    *script.statement.borrow_mut() = Some(file);
    h.click("Importar extrato");
    h.backend().invoke_fin_set_view(0);
    let tx = rows(h.backend().get_fin_tx())[0].id;
    h.backend().invoke_open_payment(tx);
    h.backend().invoke_identify(tx, 1, true);
    h.backend().invoke_auto_allocate(tx);
    assert_eq!(rows(h.backend().get_pay_matches()).len(), 12);
    h.snapshot("87-dialog-scrolls");
}
