mod common;

use chrono::{Duration, Utc};
use common::{rows, setup_admin, Harness};
use slint::Model;

fn titles(model: slint::ModelRc<condo_ui::NoteRow>) -> Vec<String> {
    rows(model).iter().map(|r| r.title.to_string()).collect()
}

/// Opens the dialog for a new post-it and fills it in.
fn add(h: &Harness, button: &str, save: &str, title: &str, body: &str) {
    h.click(button);
    assert_eq!(h.dialog(), "note");
    h.type_into("Título", title);
    if !body.is_empty() {
        h.type_into("Texto", body);
    }
    h.click(save);
    assert_eq!(h.dialog(), "", "{}", h.error());
}

#[test]
fn keeping_notes_and_a_task_backlog_that_the_overview_lists() {
    let h = Harness::fresh();
    setup_admin(&h);
    h.tall();

    // Nothing yet: the overview says so and the page invites to start.
    assert_eq!(h.backend().get_open_tasks_count(), 0);
    assert_eq!(h.backend().get_overview_tasks().row_count(), 0);
    h.snapshot("60-overview-no-tasks");
    h.click("Notas");
    assert_eq!(h.backend().get_page().as_str(), "notes");
    assert_eq!(h.backend().get_notes_subtitle().as_str(), "Nada por aqui");
    h.snapshot("61-notes-empty");

    // A task, a second one and a coloured note.
    add(
        &h,
        "Nova tarefa",
        "Guardar tarefa",
        "Pedir orçamento do elevador",
        "Três propostas",
    );
    add(&h, "Nova tarefa", "Guardar tarefa", "Reparar o portão", "");
    h.click("Nova nota");
    h.type_into("Título", "Chave da arrecadação");
    h.type_into("Texto", "Está com o porteiro.");
    h.click("Cor: Azul");
    h.click("Guardar nota");
    assert_eq!(h.dialog(), "", "{}", h.error());

    let open = rows(h.backend().get_tasks_open());
    assert_eq!(
        titles(h.backend().get_tasks_open()),
        ["Pedir orçamento do elevador", "Reparar o portão"],
        "oldest first"
    );
    assert_eq!(open[0].body.as_str(), "Três propostas");
    assert_eq!(open[0].ago.as_str(), "hoje");
    let post_its = rows(h.backend().get_post_its());
    assert_eq!(post_its.len(), 1);
    assert_eq!(post_its[0].color.as_str(), "blue");
    assert_eq!(post_its[0].kind.as_str(), "note");
    assert_eq!(
        h.backend().get_notes_subtitle().as_str(),
        "1 nota · 2 tarefas por fazer"
    );

    // Pinning moves a task to the top of the backlog.
    h.click("Fixar tarefa: Reparar o portão");
    let open = rows(h.backend().get_tasks_open());
    assert_eq!(open[0].title.as_str(), "Reparar o portão");
    assert!(open[0].pinned);
    h.snapshot("62-notes");

    // The overview lists the open tasks, in the same order, with how long ago they were set.
    h.click("Visão geral");
    assert_eq!(h.backend().get_open_tasks_count(), 2);
    assert_eq!(
        titles(h.backend().get_overview_tasks()),
        ["Reparar o portão", "Pedir orçamento do elevador"]
    );
    h.snapshot("63-overview-tasks");

    // Days go by: "há 3 dias" (the stored time is the real one, so the clock moves from it).
    h.now.set(Utc::now() + Duration::days(3));
    h.click("Notas");
    for task in rows(h.backend().get_tasks_open()) {
        assert_eq!(task.ago.as_str(), "há 3 dias");
    }
    h.click("Visão geral");
    for task in rows(h.backend().get_overview_tasks()) {
        assert_eq!(task.ago.as_str(), "há 3 dias");
    }
    h.now.set(Utc::now() + Duration::days(20));
    h.click("Notas");
    assert_eq!(
        rows(h.backend().get_post_its())[0].ago.as_str(),
        "há 2 semanas"
    );

    // Ticking a task off takes it out of the backlog and the overview.
    h.find("Concluir tarefa: Pedir orçamento do elevador")
        .invoke_accessible_default_action();
    assert_eq!(titles(h.backend().get_tasks_open()), ["Reparar o portão"]);
    let done = rows(h.backend().get_tasks_done());
    assert_eq!(done.len(), 1);
    assert!(done[0].done);
    assert!(done[0].ago.starts_with("concluída"), "{}", done[0].ago);
    assert_eq!(h.backend().get_open_tasks_count(), 1);
    assert!(!h.exists("Reabrir tarefa: Pedir orçamento do elevador"));
    // Done tasks are tucked away until asked for, and can be reopened.
    h.click("Mostrar concluídas (1)");
    h.find("Reabrir tarefa: Pedir orçamento do elevador")
        .invoke_accessible_default_action();
    assert_eq!(h.backend().get_tasks_done().row_count(), 0);
    assert_eq!(h.backend().get_open_tasks_count(), 2);

    // Editing keeps what was saved; the kind can change, and then it is a post-it.
    h.click("Editar tarefa: Reparar o portão");
    assert_eq!(h.value("Título"), "Reparar o portão");
    h.type_into("Título", "Reparar o portão da garagem");
    h.click("Guardar tarefa");
    assert_eq!(h.dialog(), "", "{}", h.error());
    assert!(titles(h.backend().get_tasks_open()).contains(&"Reparar o portão da garagem".into()));
    h.click("Editar tarefa: Reparar o portão da garagem");
    h.click("Nota");
    h.click("Guardar nota");
    assert_eq!(h.dialog(), "", "{}", h.error());
    assert_eq!(h.backend().get_post_its().row_count(), 2);
    assert_eq!(h.backend().get_open_tasks_count(), 1);

    // A title is required, and nothing is saved without one.
    h.click("Nova nota");
    h.click("Guardar nota");
    assert_eq!(h.dialog(), "note");
    assert_eq!(h.error(), "O título deve ter entre 1 e 160 caracteres.");
    h.click("Cancelar");
    assert_eq!(h.dialog(), "");
    assert_eq!(h.backend().get_post_its().row_count(), 2);

    // Removing asks first.
    h.click("Remover nota: Chave da arrecadação");
    assert_eq!(h.dialog(), "note-remove");
    h.click("Cancelar");
    assert_eq!(h.backend().get_post_its().row_count(), 2);
    h.click("Remover nota: Chave da arrecadação");
    h.click("Remover");
    assert_eq!(h.dialog(), "");
    assert_eq!(
        titles(h.backend().get_post_its()),
        ["Reparar o portão da garagem"]
    );

    // The audit trail names what happened, but never what the notes say.
    let log = h.audit_log();
    assert!(log.contains("note.create"));
    assert!(log.contains("note.delete"));
    assert!(!log.contains("porteiro"));
    assert!(!log.contains("Três propostas"));
}

#[test]
fn notes_survive_closing_the_app_and_do_not_depend_on_the_year() {
    let h = Harness::fresh();
    setup_admin(&h);
    h.click("Notas");
    add(
        &h,
        "Nova nota",
        "Guardar nota",
        "Falar com o administrador",
        "",
    );
    add(&h, "Nova tarefa", "Guardar tarefa", "Renovar o seguro", "");

    // Another year in the year selector does not hide them.
    h.now.set(Utc::now() + Duration::days(400));
    h.click("Notas");
    assert_eq!(h.backend().get_open_tasks_count(), 1);
    assert_eq!(
        rows(h.backend().get_tasks_open())[0].ago.as_str(),
        "há 1 ano"
    );

    let h = h.restart();
    h.sign_in("ana@example.test", common::PASSWORD);
    assert_eq!(h.screen(), "main", "{}", h.error());
    assert_eq!(h.backend().get_open_tasks_count(), 1);
    assert_eq!(
        titles(h.backend().get_overview_tasks()),
        ["Renovar o seguro"]
    );
    h.click("Notas");
    assert_eq!(
        titles(h.backend().get_post_its()),
        ["Falar com o administrador"]
    );
}

#[test]
fn the_links_of_the_overview_sections_take_you_there_when_clicked() {
    use slint::platform::PointerEventButton;

    let h = Harness::fresh();
    setup_admin(&h);
    h.tall();
    h.click("Notas");
    add(&h, "Nova tarefa", "Guardar tarefa", "Renovar o seguro", "");

    // A real click on the link, not only its accessible action: the click area must cover it.
    h.click("Visão geral");
    h.find("Ver todas")
        .mock_single_click(PointerEventButton::Left);
    assert_eq!(h.backend().get_page().as_str(), "notes");

    h.click("Visão geral");
    h.find("Ver pessoas")
        .mock_single_click(PointerEventButton::Left);
    assert_eq!(h.backend().get_page().as_str(), "people");
}
