//! The assembly minutes: a page with a draft that can be rewritten and saved, then exported to
//! a standalone HTML page or opened to print.

mod common;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use common::{add_unit, setup_admin, Harness};
use condo_ui::files::UrlOpener;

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

/// Records the files it is asked to open.
struct Opened(Rc<RefCell<Vec<PathBuf>>>, bool);

impl UrlOpener for Opened {
    fn open(&self, _url: &str) -> Result<(), String> {
        Err("no browser".into())
    }
    fn open_file(&self, path: &Path) -> Result<(), String> {
        self.0.borrow_mut().push(path.to_owned());
        if self.1 {
            Ok(())
        } else {
            Err("no browser".into())
        }
    }
}

#[test]
fn the_ata_page_keeps_a_draft_with_rewritten_paragraphs_and_exports_it() {
    let h = Harness::fresh();
    setup_admin(&h);
    h.tall();
    add_unit(&h, "A", "0");
    add_unit(&h, "B", "0");
    onboard(&h, 1, "Maria Silva");
    onboard(&h, 2, "Rui Carvalho");

    h.click("Finanças");
    h.backend().invoke_fin_set_view(3);
    h.backend()
        .invoke_save_budget_line(-1, 0, "Limpeza".into(), "1.200,00".into());
    h.backend().invoke_save_budget_fund("200,00".into());

    let script = h.script();
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("ata.html");

    // --- The Ata button opens the page, started from the books.
    h.click("Ata");
    assert_eq!(h.backend().get_page(), "ata");
    let draft = h.backend().get_ata_draft();
    assert_eq!(draft.administrator.as_str(), "Ana Martins");
    assert!(
        draft.attendance.contains("A - Maria Silva"),
        "{}",
        draft.attendance
    );
    assert!(draft.attendance.contains("B - Rui Carvalho"));
    assert!(draft.text_accounts.contains("exercício de 2025"));
    assert!(draft
        .text_other
        .contains("[OUTROS ASSUNTOS E DELIBERAÇÕES]"));
    h.snapshot("90-ata-page");

    // --- A date that is not a date is refused, and nothing changes.
    let revision = h.backend().get_ata_revision();
    let mut typed = draft.clone();
    typed.meeting_date = "31/02/2025".into();
    h.backend().invoke_save_ata(typed.clone());
    assert!(h.notice().contains("dd/mm/aaaa"), "{}", h.notice());
    assert_eq!(h.backend().get_ata_revision(), revision);

    // --- Saving a draft: one paragraph rewritten, the form filled in.
    typed.meeting_date = "08/03/2025".into();
    typed.meeting_time = "11:00".into();
    typed.quorum = "80%".into();
    typed.condominium = "Edifício da Rua A".into();
    typed.text_accounts = "Contas aprovadas com <um> voto contra.".into();
    h.backend().invoke_save_ata(typed);
    assert_eq!(h.notice(), "Rascunho guardado.");
    let saved = h.backend().get_ata_draft();
    assert_eq!(
        saved.text_accounts.as_str(),
        "Contas aprovadas com <um> voto contra."
    );
    assert!(
        saved.text_quorum.contains("80%"),
        "an untouched paragraph follows the form"
    );
    assert!(saved.text_opening.contains("8 de março de 2025"));
    assert!(
        h.backend().get_ata_revision() > revision,
        "the page reloads its fields"
    );

    // --- Changing the form moves the paragraphs nobody rewrote, and keeps the rewritten one.
    let mut again = saved.clone();
    again.quorum = "90%".into();
    h.backend().invoke_save_ata(again);
    let after = h.backend().get_ata_draft();
    assert!(after.text_quorum.contains("90%"), "{}", after.text_quorum);
    assert_eq!(
        after.text_accounts.as_str(),
        "Contas aprovadas com <um> voto contra."
    );

    // --- "Repor" gives the generated paragraph back without touching anything else.
    let generated = h.backend().invoke_ata_text(3, after.clone());
    assert!(generated.contains("exercício de 2025"), "{generated}");
    assert_ne!(generated.as_str(), after.text_accounts.as_str());

    // --- Leaving and coming back finds the draft where it was.
    h.click("Voltar");
    assert_eq!(h.backend().get_page(), "finances");
    h.click("Ata");
    let reopened = h.backend().get_ata_draft();
    assert_eq!(
        reopened.text_accounts.as_str(),
        "Contas aprovadas com <um> voto contra."
    );
    assert_eq!(reopened.meeting_date.as_str(), "08/03/2025");
    assert_eq!(reopened.condominium.as_str(), "Edifício da Rua A");

    // --- Resetting a paragraph and saving makes it follow the books again.
    let mut reset = reopened.clone();
    reset.text_accounts = h.backend().invoke_ata_text(3, reopened);
    h.backend().invoke_save_ata(reset);
    assert!(h
        .backend()
        .get_ata_draft()
        .text_accounts
        .contains("exercício de 2025"));
    let mut rewritten = h.backend().get_ata_draft();
    rewritten.text_accounts = "Contas aprovadas com <um> voto contra.".into();
    h.backend().invoke_save_ata(rewritten.clone());

    // --- Exporting: cancelling writes nothing, a bad folder is reported, then it is saved.
    h.backend().invoke_export_ata(rewritten.clone());
    assert!(!target.exists());
    *script.report.borrow_mut() = Some(dir.path().join("missing").join("x.html"));
    h.backend().invoke_export_ata(rewritten.clone());
    assert!(
        h.notice().starts_with("Não foi possível guardar a ata"),
        "{}",
        h.notice()
    );
    *script.report.borrow_mut() = Some(target.clone());
    h.backend().invoke_export_ata(rewritten.clone());
    assert!(
        h.notice().starts_with("Ata de 2025 guardada."),
        "{}",
        h.notice()
    );
    let html = std::fs::read_to_string(&target).unwrap();
    assert!(html.starts_with("<!DOCTYPE html>"));
    assert!(html.contains("<p>Contas aprovadas com &lt;um&gt; voto contra.</p>"));
    assert!(html.contains("No dia 8 de março de 2025, pelas 11:00"));
    assert!(html.contains("Edifício da Rua A"));
    assert!(html.contains("Mapa de quotas 2026"));
    assert!(
        html.contains("[ORÇAMENTO A PREENCHER]"),
        "2026 is not planned yet"
    );

    // --- Printing opens the page in the browser, or says why not.
    let opened = Rc::new(RefCell::new(Vec::new()));
    h.controller
        .borrow_mut()
        .set_url_opener(Box::new(Opened(opened.clone(), false)));
    h.backend().invoke_print_ata(rewritten.clone());
    assert!(
        h.notice().starts_with("Não foi possível abrir a ata"),
        "{}",
        h.notice()
    );
    h.controller
        .borrow_mut()
        .set_url_opener(Box::new(Opened(opened.clone(), true)));
    h.backend().invoke_print_ata(rewritten);
    assert!(
        h.notice().starts_with("Ata aberta no navegador"),
        "{}",
        h.notice()
    );
    let path = opened.borrow().last().cloned().unwrap();
    let printed = std::fs::read_to_string(path).unwrap();
    assert!(printed.contains("@page{size:A4"));
    assert!(printed.contains("voto contra"));

    // --- Another year has its own draft (the condominium's details are shared).
    h.backend().invoke_select_year(1);
    assert_eq!(h.backend().get_page(), "ata");
    let last_year = h.backend().get_ata_draft();
    assert_eq!(last_year.meeting_date.as_str(), "");
    assert_eq!(last_year.condominium.as_str(), "Edifício da Rua A");
    assert!(last_year.text_accounts.contains("exercício de 2024"));
    assert!(!last_year.text_accounts.contains("voto contra"));

    let log = h.audit_log();
    for event in [
        "finance.ata.save",
        "finance.ata.export",
        "finance.ata.print",
    ] {
        assert!(log.contains(event), "audit log lacks {event}");
    }
}

#[test]
fn the_nav_item_opens_the_page_and_the_form_keeps_unsaved_edits_while_away() {
    let h = Harness::fresh();
    setup_admin(&h);
    h.tall();
    add_unit(&h, "A", "0");
    onboard(&h, 1, "Maria Silva");

    // The sidebar has its own entry, which opens the page from anywhere.
    assert_eq!(h.backend().get_page(), "overview");
    h.click("Ata");
    assert_eq!(h.backend().get_page(), "ata");
    assert_eq!(h.backend().get_ata_draft().meeting_time.as_str(), "");

    // Typed but never saved: the form is still there after visiting other pages.
    h.type_into("Hora", "10:30");
    h.type_into("Local ou meio", "no hall do prédio");
    h.backend().invoke_navigate("units".into());
    assert_eq!(h.backend().get_page(), "units");
    h.backend().invoke_navigate("ata".into());
    assert_eq!(h.backend().get_page(), "ata");
    assert_eq!(h.value("Hora"), "10:30");
    assert_eq!(h.value("Local ou meio"), "no hall do prédio");
    assert_eq!(
        h.backend().get_ata_draft().meeting_time.as_str(),
        "",
        "nothing was saved behind the person's back"
    );

    // Nothing was saved by hand, yet signing out and back in finds the form as it was: what is
    // typed is kept as it goes.
    let tick =
        || i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(1200));
    tick();
    h.backend().invoke_logout();
    assert_eq!(h.screen(), "login");
    h.sign_in("ana@example.test", common::PASSWORD);
    h.click("Ata");
    // The page refills its fields on the window's next turn.
    tick();
    assert_eq!(h.value("Hora"), "10:30");
    assert_eq!(h.value("Local ou meio"), "no hall do prédio");

    // Leaving the page keeps the latest typing too, without waiting for the next tick.
    h.type_into("Hora", "11:15");
    h.backend().invoke_navigate("units".into());
    tick();
    h.backend().invoke_logout();
    h.sign_in("ana@example.test", common::PASSWORD);
    h.click("Ata");
    tick();
    assert_eq!(h.value("Hora"), "11:15");

    // And it survives the app being closed and opened again.
    h.click("Guardar rascunho");
    assert_eq!(h.notice(), "Rascunho guardado.");
    let h = h.restart();
    h.sign_in("ana@example.test", common::PASSWORD);
    h.click("Ata");
    assert_eq!(h.backend().get_ata_draft().meeting_time.as_str(), "11:15");
    tick();
    assert_eq!(h.value("Hora"), "11:15");
    assert_eq!(h.value("Local ou meio"), "no hall do prédio");
}
