mod common;

use common::{add_unit, rows, setup_admin, statement_fixture, Harness};
use condo_core::locale::money;
use slint::Model;

fn onboard(h: &Harness, unit_index: i32, name: &str) {
    h.backend().invoke_onboard(
        unit_index,
        false,
        0,
        name.into(),
        "maria@example.test".into(),
        "".into(),
        0,
        "01/01/2025".into(),
    );
}

/// The id of the movement with this description and amount text.
fn tx_id(h: &Harness, description: &str, amount: &str) -> i32 {
    rows(h.backend().get_fin_tx())
        .iter()
        .find(|t| t.description == description && t.amount.as_str().contains(amount))
        .unwrap_or_else(|| panic!("no movement {description} {amount}"))
        .id
}

fn tile(h: &Harness, index: usize) -> String {
    h.backend()
        .get_fin_tiles()
        .row_data(index)
        .unwrap()
        .value
        .to_string()
}

#[test]
fn importing_classifying_charging_and_matching_payments() {
    let h = Harness::fresh();
    let script = h.script();
    setup_admin(&h);
    h.tall();

    // An owner to bill.
    add_unit(&h, "1.º Esq.", "1");
    onboard(&h, 1, "Maria Silva");

    h.click("Finanças");
    assert_eq!(h.backend().get_page().as_str(), "finances");
    assert!(h.backend().get_fin_can_charge());
    assert_eq!(h.backend().get_fin_tx().row_count(), 0);
    assert_eq!(
        h.backend().get_fin_empty_text().as_str(),
        "Ainda não existem movimentos bancários."
    );
    h.snapshot("30-finances-empty");

    // --- Import: a bad file is explained in a notice and audited, nothing is imported.
    let dir = tempfile::tempdir().unwrap();
    let junk = dir.path().join("lixo.csv");
    std::fs::write(&junk, "isto não é um extrato\n").unwrap();
    *script.statement.borrow_mut() = Some(junk);
    h.click("Importar extrato");
    assert_eq!(h.backend().get_notice_kind().as_str(), "error");
    assert_eq!(h.backend().get_fin_tx().row_count(), 0);
    assert!(h.audit_log().contains("finance.statement.import"));

    // Cancelling the file dialog does nothing at all.
    let before = h.notice();
    h.click("Importar extrato");
    assert_eq!(h.notice(), before);

    // The real statement: 23 movements, net -10,71 EUR.
    *script.statement.borrow_mut() = Some(statement_fixture());
    h.click("Importar extrato");
    assert_eq!(
        h.notice(),
        "23 movimentos importados; 0 duplicados ignorados."
    );
    assert_eq!(h.backend().get_fin_tx().row_count(), 23);
    let income = 21400 + 11768;
    let expenses = 34239;
    assert_eq!(tile(&h, 1), money(income));
    assert_eq!(tile(&h, 2), money(expenses));
    assert_eq!(income - expenses, -1071);
    assert_eq!(tile(&h, 0), money(491_890));
    h.snapshot("31-finances-movements");

    // Importing the same file again changes nothing.
    *script.statement.borrow_mut() = Some(statement_fixture());
    h.click("Importar extrato");
    assert_eq!(
        h.notice(),
        "0 movimentos importados; 23 duplicados ignorados."
    );
    assert_eq!(h.backend().get_fin_tx().row_count(), 23);

    // --- Tabs and filters.
    h.click("Despesas");
    assert_eq!(h.backend().get_fin_tx().row_count(), 21);
    h.snapshot("32-finances-expenses");
    h.type_into("Pesquisar movimento...", "fornecedor a");
    assert_eq!(h.backend().get_fin_tx().row_count(), 6);
    h.type_into("Pesquisar movimento...", "");
    h.click("Movimentos");
    assert_eq!(h.backend().get_fin_tx().row_count(), 23);
    // Only February 2025 (the statement's busiest month after January).
    let months = rows(h.backend().get_fin_months());
    assert_eq!(months.first().unwrap().as_str(), "Todo o histórico");
    assert_eq!(months.len(), 4, "{months:?}");
    h.backend().invoke_fin_set_month(2); // 02/2025
    assert!(h.backend().get_fin_tx().row_count() < 23);
    assert_eq!(tile(&h, 1), money(income));
    h.backend().invoke_fin_set_month(0);
    assert_eq!(h.backend().get_fin_tx().row_count(), 23);
    h.backend().invoke_fin_set_category(3); // "Entradas por associar"
    assert_eq!(h.backend().get_fin_tx().row_count(), 2);
    h.backend().invoke_fin_set_category(0);

    // --- Link an expense to its provider and remember its name.
    h.click("Fornecedores");
    h.click("Novo fornecedor");
    h.type_into("Nome", "Fornecedor Luz");
    h.click("Guardar fornecedor");
    assert_eq!(h.dialog(), "", "{}", h.error());
    h.click("Finanças");
    let power = tx_id(&h, "SP-ELETRICIDADE", "-");
    h.click("Classificar: SP-ELETRICIDADE");
    assert_eq!(h.dialog(), "classify");
    h.snapshot("33-classify-dialog");
    h.backend().invoke_classify(power, 1, true);
    assert_eq!(h.dialog(), "");
    assert_eq!(h.notice(), "Fornecedor atualizado.");
    let row = rows(h.backend().get_fin_tx())
        .into_iter()
        .find(|t| t.id == power)
        .unwrap();
    assert_eq!(row.who.as_str(), "Fornecedor Luz");
    // The breakdown is by provider; what has none comes last.
    let spent = h.backend().get_fin_breakdown().row_data(0).unwrap();
    assert_eq!(
        (spent.label.as_str(), spent.amount.as_str()),
        ("Fornecedor Luz", money(1595).as_str())
    );

    // Linking another one without remembering offers the same-named expense for linking too.
    let transfer = rows(h.backend().get_fin_tx())
        .iter()
        .find(|t| t.description == "TRF.P/ FORNECEDOR A")
        .unwrap()
        .id;
    h.backend().invoke_classify(transfer, 1, false);
    assert_eq!(h.dialog(), "link-similar");
    assert_eq!(h.backend().get_similar_count(), 1);
    assert_eq!(
        h.backend().get_similar_provider().as_str(),
        "Fornecedor Luz"
    );
    h.snapshot("33b-link-similar-dialog");
    h.backend().invoke_confirm_link_similar();
    assert_eq!(h.dialog(), "", "{}", h.error());
    assert_eq!(h.notice(), "Despesas associadas ao fornecedor.");
    let linked = rows(h.backend().get_fin_tx())
        .iter()
        .filter(|t| t.description == "TRF.P/ FORNECEDOR A" && t.who.as_str() == "Fornecedor Luz")
        .count();
    assert_eq!(linked, 2);

    // --- Register a charge: bad input is explained inside the dialog.
    h.backend().invoke_open_charge();
    assert_eq!(h.dialog(), "charge");
    h.backend().invoke_create_charge(
        0,
        "Quota de fevereiro".into(),
        "11/02/2025".into(),
        "331,68".into(),
    );
    assert_eq!(h.error(), "Selecione um proprietário.");
    h.backend().invoke_create_charge(
        1,
        "Quota de fevereiro".into(),
        "11/02/2025".into(),
        "abc".into(),
    );
    assert!(!h.error().is_empty());
    h.snapshot("34-charge-dialog-error");
    h.backend().invoke_create_charge(
        1,
        "Quota de fevereiro".into(),
        "11/02/2025".into(),
        "331,68".into(),
    );
    assert_eq!(h.dialog(), "", "{}", h.error());
    assert_eq!(h.notice(), "Quota registada.");

    // --- Identify the payer: the payment then counts towards that owner's quotas.
    let payment = tx_id(&h, "TR-IPS-RESIDENTE A", "214");
    h.click("Identificar pagador: TR-IPS-RESIDENTE A");
    assert_eq!(h.dialog(), "identify");
    h.snapshot("35-identify-dialog");
    h.backend().invoke_identify(payment, 1, true);
    assert_eq!(h.dialog(), "", "{}", h.error());
    assert_eq!(h.notice(), "Identificação do proprietário atualizada.");
    let row = rows(h.backend().get_fin_tx())
        .into_iter()
        .find(|t| t.id == payment)
        .unwrap();
    assert_eq!(row.action.as_str(), "Alterar pagador");
    assert_eq!(row.who.as_str(), "Maria Silva · 1.º Esq.");

    // --- Debt: 331,68 charged. The payer was remembered, so their later transfer of 117,68
    // (same name in the statement) was applied by itself: 214,00 + 117,68 settle the quota.
    h.click("Dívida");
    let account = h.backend().get_fin_accounts().row_data(0).unwrap();
    assert_eq!(account.name.as_str(), "Maria Silva");
    assert_eq!(account.outstanding.as_str(), money(0));
    assert!(!account.has_overdue);
    let charge = h.backend().get_fin_charges().row_data(0).unwrap();
    assert_eq!(
        (charge.status.as_str(), charge.tone.as_str()),
        ("Liquidada", "green")
    );
    h.snapshot("37-finances-debt");

    // --- Opening balance: debt carried over from before the app joins the same account.
    h.click("Saldo transitado");
    assert_eq!(h.dialog(), "opening");
    h.backend()
        .invoke_set_opening_balance(0, 0, "100,00".into());
    assert_eq!(h.error(), "Selecione um proprietário.");
    h.backend().invoke_set_opening_balance(1, 0, "abc".into());
    assert!(!h.error().is_empty());
    h.snapshot("37b-opening-dialog-error");
    h.backend()
        .invoke_set_opening_balance(1, 0, "-100,00".into());
    assert!(
        !h.error().is_empty(),
        "the amount is positive; the type says which way"
    );
    h.backend()
        .invoke_set_opening_balance(1, 0, "100,00".into());
    assert_eq!(h.dialog(), "", "{}", h.error());
    assert_eq!(h.notice(), "Saldo transitado registado.");
    let account = h.backend().get_fin_accounts().row_data(0).unwrap();
    assert_eq!(account.outstanding.as_str(), money(10000));
    // Choosing "Crédito" for the same account turns it into a credit, which offsets debt.
    h.click("Saldo transitado");
    h.backend().invoke_set_opening_balance(1, 1, "50,00".into());
    assert_eq!(h.dialog(), "", "{}", h.error());
    let account = h.backend().get_fin_accounts().row_data(0).unwrap();
    assert_eq!(account.outstanding.as_str(), money(-5000));
    // "Regularizado" (or a typed zero) carries nothing over: the credit is removed again.
    h.click("Saldo transitado");
    h.backend().invoke_set_opening_balance(1, 0, "".into());
    assert!(!h.error().is_empty(), "debt and credit need an amount");
    h.backend().invoke_set_opening_balance(1, 2, "5,00".into());
    assert!(!h.error().is_empty(), "settled takes no amount");
    h.backend().invoke_set_opening_balance(1, 2, "".into());
    assert_eq!(h.dialog(), "", "{}", h.error());
    assert_eq!(h.notice(), "Saldo transitado regularizado: nada transita.");
    let account = h.backend().get_fin_accounts().row_data(0).unwrap();
    assert_eq!(account.outstanding.as_str(), money(0));
    // Settled again, or a typed zero, on an account with nothing carried over is harmless.
    h.click("Saldo transitado");
    h.backend().invoke_set_opening_balance(1, 0, "0,00".into());
    assert_eq!(h.dialog(), "", "{}", h.error());

    // --- Names: the remembered provider name and payer name are there; one can be removed.
    h.click("Nomes");
    assert_eq!(h.backend().get_fin_tags().row_count(), 2);
    let names = rows(h.backend().get_fin_tags());
    assert!(names
        .iter()
        .any(|n| n.name == "Fornecedor Luz" && n.category == "Fornecedor"));
    assert!(names
        .iter()
        .any(|n| n.name == "Maria Silva · 1.º Esq." && n.category == "Proprietário"));
    h.snapshot("39-finances-names");
    h.click("Remover nome: TR IPS RESIDENTE A");
    assert_eq!(h.dialog(), "tag-remove");
    h.backend()
        .invoke_confirm_tag_remove(h.backend().get_tag_remove_id());
    assert_eq!(
        h.notice(),
        "Nome removido. Os movimentos anteriores foram preservados."
    );
    assert_eq!(h.backend().get_fin_tags().row_count(), 1);

    // --- The report: shown, then copied (tables and plain text).
    h.backend().invoke_open_report();
    assert_eq!(h.dialog(), "report");
    assert!(h.backend().get_report_sections().row_count() > 0);
    h.snapshot("40-report-dialog");
    script.clipboard_fails.set(true);
    h.click("Copiar para Word");
    assert!(h.error().starts_with("Não foi possível copiar"));
    script.clipboard_fails.set(false);
    h.click("Copiar para Word");
    assert_eq!(h.notice(), "Resumo copiado com tabelas formatadas.");
    let copied = script.copied.borrow();
    assert_eq!(copied.len(), 1);
    assert!(copied[0].0.contains("<table"), "html tables");
    assert!(copied[0].1.contains("Situação financeira do condomínio"));

    // --- The annual report: saved as a standalone HTML page for the current year.
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("relatorio.html");
    h.backend().invoke_export_report();
    assert!(!target.exists(), "cancelling the dialog writes nothing");
    *script.report.borrow_mut() = Some(target.clone());
    h.backend().invoke_export_report();
    assert!(h.notice().starts_with("Relatório de "), "{}", h.notice());
    let html = std::fs::read_to_string(&target).unwrap();
    assert!(html.starts_with("<!DOCTYPE html>"));
    assert!(html.contains("Relatório financeiro do condomínio - "));
    assert!(html.contains("<table"));
    *script.report.borrow_mut() = Some(dir.path().join("missing").join("x.html"));
    h.backend().invoke_export_report();
    assert!(h
        .notice()
        .starts_with("Não foi possível guardar o relatório"));

    // --- Everything was audited.
    let log = h.audit_log();
    for event in [
        "finance.statement.import",
        "finance.transaction.link_provider",
        "finance.charge.create",
        "finance.transaction.identify",
        "finance.name.delete",
        "finance.report.copy",
        "finance.report.export",
    ] {
        assert!(log.contains(event), "audit log lacks {event}");
    }
}
