//! One transfer that pays for several units: the exception next to the usual "one payer" dialog.

mod common;

use common::{add_unit, rows, setup_admin, statement_fixture, Harness};
use slint::Model;

#[test]
fn a_transfer_can_be_split_between_the_units_of_one_owner() {
    let h = Harness::fresh();
    let script = h.script();
    setup_admin(&h);
    h.tall();

    // One owner of two units.
    add_unit(&h, "1.º Esq.", "1");
    add_unit(&h, "2.º Dto.", "2");
    let onboard = |unit: i32, existing: bool, name: &str| {
        h.backend().invoke_onboard(
            unit,
            existing,
            i32::from(existing), // person 0 is the prompt
            name.into(),
            "maria@example.test".into(),
            "".into(),
            0,
            "01/01/2025".into(),
        );
    };
    onboard(1, false, "Maria Silva");
    onboard(2, true, "");
    assert_eq!(h.error(), "");

    h.click("Finanças");
    assert_eq!(
        common::strings(h.backend().get_account_options()),
        [
            "Selecionar proprietário",
            "Maria Silva · 1.º Esq.",
            "Maria Silva · 2.º Dto."
        ]
    );
    *script.statement.borrow_mut() = Some(statement_fixture());
    h.click("Importar extrato");
    // Quotas of 100,00 and 114,00 for the two units: together exactly the 214,00 transfer.
    for (account, amount) in [(1, "100,00"), (2, "114,00")] {
        h.backend().invoke_create_charge(
            account,
            "Quota de fevereiro".into(),
            "11/02/2025".into(),
            amount.into(),
        );
        assert_eq!(h.dialog(), "", "{}", h.error());
    }
    let transfer = rows(h.backend().get_fin_tx())
        .iter()
        .find(|t| t.description == "TR-IPS-RESIDENTE A" && t.amount.contains("214"))
        .unwrap()
        .id;

    // The usual dialog is unchanged and offers the split only as a quiet extra.
    h.click("Identificar pagador: TR-IPS-RESIDENTE A");
    assert_eq!(h.dialog(), "identify");
    assert!(h.exists("Dividir entre várias frações"));
    h.snapshot("35c-identify-dialog-with-split-link");

    // Splitting: two empty lines to start from, and what is still to share out.
    h.click("Dividir entre várias frações");
    assert_eq!(h.dialog(), "identify-split");
    assert_eq!(h.backend().get_split_rows().row_count(), 2);
    assert!(h.backend().get_split_summary().contains("Falta atribuir"));
    h.snapshot("35d-split-dialog");

    // A line with no unit, and parts that do not add up, are refused and say why.
    h.backend().invoke_confirm_split();
    assert!(h.error().contains("Selecione a fração"), "{}", h.error());
    for (row, account, amount) in [(0, 1, "100,00"), (1, 2, "100,00")] {
        h.backend().invoke_split_set_account(row, account);
        h.backend().invoke_split_set_amount(row, amount.into());
    }
    assert!(h.backend().get_split_summary().contains("Falta atribuir"));
    assert!(!h.backend().get_split_balanced());
    h.backend().invoke_confirm_split();
    assert!(h.error().contains("somar exatamente"), "{}", h.error());
    assert_eq!(h.dialog(), "identify-split");

    // Adding a line proposes what is left; it can be taken away again.
    h.backend().invoke_split_add();
    let third = h.backend().get_split_rows().row_data(2).unwrap();
    assert_eq!(third.amount.as_str(), "14,00");
    h.backend().invoke_split_remove(2);
    assert_eq!(h.backend().get_split_rows().row_count(), 2);

    h.backend().invoke_split_set_amount(1, "114,00".into());
    assert_eq!(h.error(), "", "editing a line clears the old complaint");
    assert!(h.backend().get_split_balanced());
    assert!(h.backend().get_split_summary().contains("Soma certa"));
    h.snapshot("35e-split-dialog-balanced");
    h.backend().invoke_confirm_split();
    assert_eq!(h.dialog(), "", "{}", h.error());
    assert_eq!(h.notice(), "Pagamento dividido entre as frações.");

    // The movement shows both units, counts as identified, and settled each unit's own quota.
    let row = rows(h.backend().get_fin_tx())
        .into_iter()
        .find(|t| t.id == transfer)
        .unwrap();
    assert_eq!(row.who.as_str(), "Maria Silva · 1.º Esq. + 2.º Dto.");
    assert_eq!(row.action.as_str(), "Alterar pagador");
    h.click("Dívida");
    let outstanding: Vec<String> = rows(h.backend().get_fin_accounts())
        .iter()
        .map(|a| a.outstanding.to_string())
        .collect();
    assert_eq!(outstanding.len(), 2);
    assert!(outstanding
        .iter()
        .all(|o| o == &condo_core::locale::money(0)));
    assert!(h.audit_log().contains("finance.transaction.split"));

    // Changing it opens the split, starting from the shares it has; going back to one payer
    // replaces the split.
    h.click("Movimentos");
    h.backend().invoke_open_identify(transfer);
    assert_eq!(h.dialog(), "identify-split");
    let lines = rows(h.backend().get_split_rows());
    assert_eq!(
        lines
            .iter()
            .map(|l| (l.account, l.amount.to_string()))
            .collect::<Vec<_>>(),
        [(1, "100,00".to_owned()), (2, "114,00".to_owned())]
    );
    h.snapshot("35f-split-dialog-existing");
    h.backend().invoke_open_identify_one(transfer);
    assert_eq!(h.dialog(), "identify");
    h.backend().invoke_identify(transfer, 1, false);
    assert_eq!(h.dialog(), "", "{}", h.error());
    let row = rows(h.backend().get_fin_tx())
        .into_iter()
        .find(|t| t.id == transfer)
        .unwrap();
    assert_eq!(row.who.as_str(), "Maria Silva · 1.º Esq.");
}
