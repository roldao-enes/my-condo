//! The Finanças screen: filters, the pickers' ids, and every finance action.

use std::cell::RefCell;
use std::rc::Rc;

use condo_app::audit::quote;
use condo_audit::AuditFailure;
use condo_core::ata::{
    ata_document, ata_finance, ata_texts, AtaBudget, AtaBudgetLine, AtaFinance, AtaInput, AtaTexts,
    AtaUnit, Convocation, DEFAULT_INSTALMENTS, TEXT_KEYS,
};
use condo_core::locale::{amount_input, date, money, parse_input_date};
use condo_core::occupancy::UnitRole;
use condo_core::report::{annual_report, financial_report, report_clipboard, report_document};
use condo_core::statement::{decode_statement, parse_money};
use condo_core::templates::unfilled_placeholders;
use condo_db::ata_settings::{self, Identity, Meeting};
use condo_db::budget::{self, Emission, LineInput};
use condo_db::finance::{self, NewCharge, ShareInput};
use condo_db::providers;
use condo_db::users;
use condo_db::ServiceError;
use slint::ComponentHandle;

use super::{friendly, model, strings, Controller};
use crate::viewmodel::finance as fin;
use crate::{
    AccountRow, AppWindow, AtaDraft, Backend, BreakdownRow, BudgetDraft, BudgetRow, ChargeRow,
    ReportSection, SplitRow, StatCard, TagRow, TxRow,
};

/// Largest statement accepted, as in the web app.
/// What storing the minutes' draft produced.
struct StoredAta {
    input: AtaInput,
    books: AtaFinance,
    texts: AtaTexts,
    identity: Identity,
    meeting: Meeting,
    /// The paragraphs as the books write them now.
    generated: Vec<String>,
}

/// An income being split between units: the transfer, and the lines typed so far (the account
/// picked, as a picker index with 0 for none, and the amount as typed).
pub(super) struct SplitDraft {
    tx_id: i64,
    total: i64,
    rows: Vec<(i32, String)>,
}

/// Most units one transfer can be split between in the dialog.
const MAX_SPLIT_ROWS: usize = 8;

/// The numbers of instalments offered when issuing quotas.
const INSTALMENTS: [u32; 6] = [1, 2, 3, 4, 6, 12];
const MAX_STATEMENT_BYTES: u64 = 2 * 1024 * 1024;

/// A fund may be left empty: a blank amount is zero.
fn parse_money_or_zero(amount: &str) -> Result<i64, ServiceError> {
    if amount.trim().is_empty() {
        Ok(0)
    } else {
        parse_money(amount).map_err(ServiceError::from)
    }
}

/// Choices of the opening balance dialog's *Tipo de saldo*.
const OPENING_CREDIT: i32 = 1;
const OPENING_SETTLED: i32 = 2;

fn invalid(message: &str) -> ServiceError {
    ServiceError::InvalidInput(message.to_owned())
}

fn tx_row(r: &fin::TxRow) -> TxRow {
    TxRow {
        id: r.id as i32,
        date: r.date.clone().into(),
        value_date: r.value_date.clone().into(),
        description: r.description.clone().into(),
        tag: r.tag.clone().into(),
        tag_provider: r.tag_provider,
        amount: r.amount.clone().into(),
        negative: r.negative,
        balance: r.balance.clone().into(),
        expense: r.expense,
        who: r.who.clone().into(),
        action: r.action.clone().into(),
    }
}

impl Controller {
    fn finance_filters(&self) -> fin::Filters {
        fin::Filters {
            query: self.query.clone(),
            year: Some(self.year()),
            ..self.fin.clone()
        }
    }

    /// Loads the finance data and pushes the whole screen into the window.
    pub(super) fn refresh_finances(&mut self, ui: &AppWindow) {
        let Ok(data) = finance::list(&self.conn) else {
            self.notice(ui, "error", super::UNEXPECTED);
            return;
        };
        let page = fin::page(&data, self.today(), &self.finance_filters());
        let backend = ui.global::<Backend>();

        self.month_keys = page.month_keys.clone();
        self.accounts = data
            .accounts
            .iter()
            .map(|a| (a.owner_id, a.unit_id))
            .collect();
        let account_labels: Vec<String> = data
            .accounts
            .iter()
            .map(|a| format!("{} · {}", a.name, a.unit_label))
            .collect();
        backend.set_account_options(strings(
            std::iter::once("Selecionar proprietário".to_owned()).chain(account_labels.clone()),
        ));
        backend.set_identity_options(strings(
            std::iter::once("Sem identificação".to_owned()).chain(account_labels),
        ));
        let providers = providers::list(&self.conn).unwrap_or_default();
        self.link_providers = std::iter::once(None)
            .chain(providers.iter().map(|p| Some(p.id)))
            .collect();
        backend.set_provider_options(strings(
            std::iter::once("Imprevista (sem fornecedor)".to_owned()).chain(
                providers
                    .iter()
                    .map(|p| format!("{} · {}", p.name, p.kind.label())),
            ),
        ));

        backend.set_fin_subtitle(format!("{} · {}", page.subtitle, page.last_statement).into());
        backend.set_fin_search_hint(self.fin.view.search_hint().into());
        backend.set_fin_months(strings(
            std::iter::once("Todo o histórico".to_owned()).chain(page.month_labels.clone()),
        ));
        backend.set_fin_categories(strings(
            fin::category_filters(self.fin.view)
                .iter()
                .map(|(label, _)| (*label).to_owned()),
        ));
        backend.set_fin_tiles(model(
            page.tiles
                .iter()
                .map(|t| StatCard {
                    label: t.label.clone().into(),
                    value: t.value.clone().into(),
                    caption: t.caption.clone().into(),
                })
                .collect(),
        ));
        backend.set_fin_breakdown(model(
            page.breakdown
                .iter()
                .map(|b| BreakdownRow {
                    label: b.label.clone().into(),
                    amount: b.amount.clone().into(),
                    share: b.share,
                })
                .collect(),
        ));
        backend.set_fin_tx(model(page.transactions.iter().map(tx_row).collect()));
        backend.set_fin_accounts(model(
            page.accounts
                .iter()
                .map(|a| AccountRow {
                    name: a.name.clone().into(),
                    unit: a.unit.clone().into(),
                    outstanding: a.outstanding.clone().into(),
                    overdue: a.overdue.clone().into(),
                    has_overdue: a.has_overdue,
                })
                .collect(),
        ));
        backend.set_fin_charges(model(
            page.charges
                .iter()
                .map(|c| ChargeRow {
                    name: c.name.clone().into(),
                    unit: c.unit.clone().into(),
                    description: c.description.clone().into(),
                    due: c.due.clone().into(),
                    amount: c.amount.clone().into(),
                    paid: c.paid.clone().into(),
                    outstanding: c.outstanding.clone().into(),
                    status: c.status.into(),
                    tone: c.tone.into(),
                })
                .collect(),
        ));
        backend.set_fin_tags(model(
            page.tags
                .iter()
                .map(|t| TagRow {
                    id: t.id as i32,
                    name: t.name.clone().into(),
                    pattern: t.pattern.clone().into(),
                    matching: t.matching.into(),
                    category: t.category.into(),
                    provider: t.provider.clone().into(),
                })
                .collect(),
        ));
        backend.set_fin_can_charge(page.can_charge);
        backend.set_fin_empty_text(page.empty_text.clone().into());
        self.finance = Some(data);
        self.refresh_budget(ui);
    }

    // --- The yearly budget --------------------------------------------------------------

    /// Owners to share the budget: one per unit that has an owner in the year shown.
    fn budget_owners(&self) -> i64 {
        self.directory
            .units
            .iter()
            .filter(|u| {
                self.directory
                    .relationships
                    .iter()
                    .any(|r| r.unit_id == u.id && r.role == UnitRole::Owner && r.end_date.is_none())
            })
            .count() as i64
    }

    fn refresh_budget(&mut self, ui: &AppWindow) {
        let year = self.year();
        let (Ok(current), Ok(previous)) = (
            budget::get(&self.conn, year),
            budget::get(&self.conn, year - 1),
        ) else {
            self.notice(ui, "error", super::UNEXPECTED);
            return;
        };
        let page = fin::budget_page(&current, self.budget_owners(), !previous.lines.is_empty());
        let backend = ui.global::<Backend>();
        backend.set_fin_budget_tiles(model(
            page.tiles
                .iter()
                .map(|t| StatCard {
                    label: t.label.clone().into(),
                    value: t.value.clone().into(),
                    caption: t.caption.clone().into(),
                })
                .collect(),
        ));
        backend.set_fin_budget_lines(model(
            page.lines
                .iter()
                .map(|l| BudgetRow {
                    id: l.id as i32,
                    label: l.label.clone().into(),
                    provider: l.provider.clone().into(),
                    amount: l.amount.clone().into(),
                    share: l.share,
                })
                .collect(),
        ));
        backend.set_fin_budget_can_copy(page.can_copy);
        backend.set_fin_budget_can_emit(page.can_emit);
        backend.set_fin_budget_emitted(page.emitted.into());
        backend.set_budget_emit_summary(page.emit_summary.into());
        backend.set_fin_budget_empty(page.empty_text.into());
    }

    /// `id` of -1 adds a line to the budget of the year shown.
    pub fn open_budget_line(&mut self, ui: &AppWindow, id: i32) {
        let year = self.year();
        let Ok(current) = budget::get(&self.conn, year) else {
            return self.notice(ui, "error", super::UNEXPECTED);
        };
        let providers = providers::list(&self.conn).unwrap_or_default();
        self.budget_providers = std::iter::once(None)
            .chain(providers.iter().map(|p| Some(p.id)))
            .collect();
        let backend = ui.global::<Backend>();
        backend.set_budget_provider_options(strings(
            std::iter::once("Sem fornecedor".to_owned()).chain(
                providers
                    .iter()
                    .map(|p| format!("{} · {}", p.name, p.kind.label())),
            ),
        ));
        let draft = if id < 0 {
            BudgetDraft {
                id: -1,
                provider_index: 0,
                label: "".into(),
                amount: "".into(),
            }
        } else {
            let Some(line) = current.lines.iter().find(|l| l.id == i64::from(id)) else {
                return;
            };
            BudgetDraft {
                id,
                provider_index: self
                    .budget_providers
                    .iter()
                    .position(|p| *p == line.provider_id)
                    .unwrap_or(0) as i32,
                label: line.label.clone().into(),
                amount: amount_input(line.amount).into(),
            }
        };
        backend.set_budget_draft(draft);
        self.open_dialog(ui, "budget-line");
    }

    pub fn save_budget_line(
        &mut self,
        ui: &AppWindow,
        id: i32,
        provider: i32,
        label: &str,
        amount: &str,
    ) {
        let year = self.year();
        let existing = (id >= 0).then_some(i64::from(id));
        let provider_id = usize::try_from(provider)
            .ok()
            .and_then(|i| self.budget_providers.get(i).copied())
            .flatten();
        let intent = format!("save the {year} budget line {}", quote(label, 160));
        let cents = match parse_money(amount).map_err(ServiceError::from) {
            Ok(cents) => cents,
            Err(error) => {
                return self.reject(ui, "finance.budget.line", &self.actor(), &intent, &error)
            }
        };
        // A line for a provider is named after it unless the person chose another name.
        let label = match (label.trim(), provider_id) {
            ("", Some(provider)) => providers::list(&self.conn)
                .unwrap_or_default()
                .into_iter()
                .find(|p| p.id == provider)
                .map(|p| p.name)
                .unwrap_or_default(),
            (label, _) => label.to_owned(),
        };
        let input = LineInput {
            provider_id,
            label,
            amount: cents,
        };
        let note = format!(
            "{year} budget line {} of {}",
            quote(&input.label, 160),
            money(cents)
        );
        self.mutate(
            ui,
            "finance.budget.line",
            &intent,
            "Despesa guardada no orçamento.",
            move |conn, actor, _| budget::save_line(conn, actor, year, existing, &input),
            move |id| format!("saved {note} (line #{id})"),
        );
    }

    pub fn delete_budget_line(&mut self, ui: &AppWindow, id: i32) {
        let id = i64::from(id);
        self.mutate(
            ui,
            "finance.budget.delete",
            &format!("remove budget line #{id}"),
            "Despesa removida do orçamento.",
            move |conn, actor, _| budget::delete_line(conn, actor, id),
            move |()| format!("removed budget line #{id}"),
        );
    }

    pub fn open_budget_fund(&mut self, ui: &AppWindow) {
        let fund = budget::get(&self.conn, self.year()).map_or(0, |b| b.fund);
        ui.global::<Backend>()
            .set_budget_fund_text(amount_input(fund).into());
        self.open_dialog(ui, "budget-fund");
    }

    pub fn save_budget_fund(&mut self, ui: &AppWindow, amount: &str) {
        let year = self.year();
        let intent = format!("set the {year} fund");
        let cents = match parse_money_or_zero(amount) {
            Ok(cents) => cents,
            Err(error) => {
                return self.reject(ui, "finance.budget.fund", &self.actor(), &intent, &error)
            }
        };
        self.mutate(
            ui,
            "finance.budget.fund",
            &intent,
            "Fundo guardado no orçamento.",
            move |conn, actor, _| budget::set_fund(conn, actor, year, cents),
            move |()| format!("set the {year} fund to {}", money(cents)),
        );
    }

    pub fn open_budget_emit(&mut self, ui: &AppWindow) {
        ui.global::<Backend>()
            .set_budget_emit_options(strings(INSTALMENTS.iter().map(|n| match n {
                1 => "1 (pagamento único)".to_owned(),
                n => format!("{n} prestações mensais"),
            })));
        self.open_dialog(ui, "budget-emit");
    }

    /// Issues every owner's share of the year's budget as quotas.
    pub fn emit_budget(&mut self, ui: &AppWindow, name: &str, first_due: &str, instalments: i32) {
        let year = self.year();
        let intent = format!("issue the {year} budget quotas {}", quote(name, 190));
        let Some(first_due) = parse_input_date(first_due) else {
            return self.reject(
                ui,
                "finance.budget.emit",
                &self.actor(),
                &intent,
                &invalid("Introduza uma data válida (dd/mm/aaaa)."),
            );
        };
        let input = Emission {
            description: name.to_owned(),
            first_due,
            instalments: usize::try_from(instalments)
                .ok()
                .and_then(|i| INSTALMENTS.get(i).copied())
                .unwrap_or(1),
        };
        self.mutate(
            ui,
            "finance.budget.emit",
            &intent,
            "Quotas emitidas. Pode vê-las no separador Dívida.",
            move |conn, actor, _| budget::emit_quotas(conn, actor, year, &input),
            move |done| {
                format!(
                    "issued {} quotas of the {year} budget to {} owners ({} each in all)",
                    done.charges,
                    done.owners,
                    money(done.per_owner)
                )
            },
        );
    }

    /// Starts the year's budget from the previous year's.
    pub fn copy_budget(&mut self, ui: &AppWindow) {
        let year = self.year();
        self.mutate(
            ui,
            "finance.budget.copy",
            &format!("copy the {} budget into {year}", year - 1),
            "Orçamento do ano anterior copiado. Ajuste os montantes.",
            move |conn, actor, _| budget::copy_from_previous(conn, actor, year),
            move |lines| format!("copied {lines} budget lines from {} into {year}", year - 1),
        );
    }

    // --- Filters ------------------------------------------------------------------------

    pub fn fin_set_view(&mut self, ui: &AppWindow, index: i32) {
        self.fin.view = fin::View::from_index(index);
        self.fin.category = fin::CategoryFilter::All;
        self.query.clear();
        ui.global::<Backend>().set_fin_view(index);
        self.refresh(ui);
    }

    /// `index` 0 is "Todo o histórico".
    pub fn fin_set_month(&mut self, ui: &AppWindow, index: i32) {
        self.fin.month = usize::try_from(index - 1)
            .ok()
            .and_then(|i| self.month_keys.get(i).cloned());
        self.refresh(ui);
    }

    pub fn fin_set_category(&mut self, ui: &AppWindow, index: i32) {
        let filters = fin::category_filters(self.fin.view);
        self.fin.category = filters
            .get(index.max(0) as usize)
            .map_or(fin::CategoryFilter::All, |(_, filter)| *filter);
        self.refresh(ui);
    }

    // --- Importing ----------------------------------------------------------------------

    pub fn import_statement(&mut self, ui: &AppWindow) {
        let Some(path) = self.dialogs.open_statement() else {
            return;
        };
        let Some(user_id) = self.session.as_ref().map(|s| s.user_id) else {
            return;
        };
        let actor = self.actor();
        let name = path
            .file_name()
            .map_or(String::new(), |n| n.to_string_lossy().into_owned());
        let intent = format!("import a bank statement {}", quote(&name, 200));
        let read = std::fs::metadata(&path)
            .map_err(|_| ())
            .and_then(|meta| {
                if meta.len() > MAX_STATEMENT_BYTES {
                    Err(())
                } else {
                    std::fs::read(&path).map_err(|_| ())
                }
            })
            .map_err(|()| invalid("Selecione um ficheiro CSV válido (máx. 2 MB)."))
            .and_then(|bytes| decode_statement(&bytes).map_err(ServiceError::from))
            .and_then(|content| finance::import_statement(&mut self.conn, user_id, &content));
        match read {
            Ok(summary) => {
                self.trail.succeeded(
                    "finance.statement.import",
                    &actor,
                    &format!(
                        "imported bank statement {}: {} movement(s) added, {} duplicate(s) skipped",
                        quote(&name, 200),
                        summary.imported,
                        summary.skipped
                    ),
                    None,
                );
                self.notice(
                    ui,
                    "success",
                    &format!(
                        "{} movimentos importados; {} duplicados ignorados.",
                        summary.imported, summary.skipped
                    ),
                );
                self.refresh(ui);
            }
            Err(error) => {
                // No dialog is open to show the reason in, so it goes in the notice.
                self.trail.failed(
                    "finance.statement.import",
                    &actor,
                    &intent,
                    error.describe(),
                    None,
                );
                self.notice(ui, "error", &friendly(&error));
            }
        }
    }

    // --- Charges ------------------------------------------------------------------------

    pub fn open_charge(&mut self, ui: &AppWindow) {
        self.open_dialog(ui, "charge");
    }

    fn account_at(&self, index: i32) -> Option<(i64, i64)> {
        usize::try_from(index - 1)
            .ok()
            .and_then(|i| self.accounts.get(i).copied())
    }

    pub fn create_charge(
        &mut self,
        ui: &AppWindow,
        account: i32,
        description: &str,
        due: &str,
        amount: &str,
    ) {
        let intent = format!("register a charge {}", quote(description, 200));
        let parsed = (|| {
            let (owner_id, unit_id) = self
                .account_at(account)
                .ok_or_else(|| invalid("Selecione um proprietário."))?;
            let due_date = parse_input_date(due)
                .ok_or_else(|| invalid("Introduza uma data válida (dd/mm/aaaa)."))?;
            let cents = parse_money(amount)?;
            Ok(NewCharge {
                owner_id,
                unit_id,
                description: description.to_owned(),
                due_date,
                amount: cents,
            })
        })();
        let input = match parsed {
            Ok(input) => input,
            Err(error) => {
                return self.reject(ui, "finance.charge.create", &self.actor(), &intent, &error)
            }
        };
        let note = format!(
            "registered charge {} of {} due {} for owner #{} in unit #{}",
            quote(&input.description, 200),
            money(input.amount),
            input.due_date,
            input.owner_id,
            input.unit_id
        );
        self.mutate(
            ui,
            "finance.charge.create",
            &intent,
            "Quota registada.",
            move |conn, actor, _| finance::create_charge(conn, actor, &input),
            move |id| format!("{note} (charge #{id})"),
        );
    }

    // --- Opening balance (debt carried over from before the app) ------------------------

    pub fn open_opening(&mut self, ui: &AppWindow) {
        self.open_dialog(ui, "opening");
    }

    /// `kind` is 0 for debt (the owner owes), 1 for credit (the owner paid ahead) and 2 for
    /// settled (nothing carried over). `amount` is always a positive number; for "settled" it is
    /// left empty (or zero), and a zero under debt or credit means the same as "settled".
    pub fn set_opening_balance(&mut self, ui: &AppWindow, account: i32, kind: i32, amount: &str) {
        let intent = "set an opening balance".to_owned();
        let parsed = (|| {
            let (owner_id, unit_id) = self
                .account_at(account)
                .ok_or_else(|| invalid("Selecione um proprietário."))?;
            let typed = !amount.trim().is_empty();
            if kind != OPENING_SETTLED && !typed {
                return Err(invalid(
                    "Indique o montante, ou escolha «Regularizado» se não há saldo.",
                ));
            }
            let cents = if typed { parse_money(amount)? } else { 0 };
            if cents < 0 {
                return Err(invalid(
                    "Indique um montante positivo e escolha se é dívida ou crédito.",
                ));
            }
            if kind == OPENING_SETTLED && cents != 0 {
                return Err(invalid(
                    "«Regularizado» não leva montante: deixe-o vazio, ou escolha dívida ou crédito.",
                ));
            }
            let signed = if kind == OPENING_CREDIT {
                -cents
            } else {
                cents
            };
            Ok((owner_id, unit_id, signed))
        })();
        let (owner_id, unit_id, cents) = match parsed {
            Ok(parsed) => parsed,
            Err(error) => {
                return self.reject(ui, "finance.opening.set", &self.actor(), &intent, &error)
            }
        };
        let note = format!(
            "set opening balance of {} for owner #{owner_id} in unit #{unit_id}",
            money(cents.abs())
        );
        self.mutate(
            ui,
            "finance.opening.set",
            &intent,
            if cents == 0 {
                "Saldo transitado regularizado: nada transita."
            } else {
                "Saldo transitado registado."
            },
            move |conn, actor, _| {
                finance::set_opening_balance(conn, actor, owner_id, unit_id, cents)
            },
            move |id| match *id {
                Some(id) => format!("{note} (charge #{id})"),
                None => format!("{note} (nothing carried over)"),
            },
        );
    }

    // --- Classifying expenses -----------------------------------------------------------

    fn transaction(&self, id: i64) -> Option<&finance::TransactionView> {
        self.finance
            .as_ref()?
            .transactions
            .iter()
            .find(|t| t.id == id)
    }

    fn row_of(&self, id: i64) -> Option<fin::TxRow> {
        let data = self.finance.as_ref()?;
        let page = fin::page(data, self.today(), &fin::Filters::default());
        page.transactions.into_iter().find(|r| r.id == id)
    }

    pub fn open_classify(&mut self, ui: &AppWindow, id: i32) {
        let (Some(row), Some(tx)) = (self.row_of(i64::from(id)), self.transaction(i64::from(id)))
        else {
            return;
        };
        let index = self
            .link_providers
            .iter()
            .position(|p| *p == tx.provider_id)
            .unwrap_or(0);
        let backend = ui.global::<Backend>();
        backend.set_classify_target(tx_row(&row));
        backend.set_classify_index(index as i32);
        self.open_dialog(ui, "classify");
    }

    /// Links an expense to the provider it was paid to (index 0: to none).
    pub fn classify(&mut self, ui: &AppWindow, id: i32, provider: i32, remember: bool) {
        let id = i64::from(id);
        let provider = self
            .link_providers
            .get(provider.max(0) as usize)
            .copied()
            .flatten();
        let linked = self.mutate(
            ui,
            "finance.transaction.link_provider",
            &format!("link transaction #{id} to a provider"),
            "Fornecedor atualizado.",
            move |conn, actor, _| finance::link_provider(conn, actor, id, provider, remember),
            move |()| match provider {
                Some(provider) => format!(
                    "linked transaction #{id} to provider #{provider}{}",
                    if remember {
                        " and remembered the name for future imports"
                    } else {
                        ""
                    }
                ),
                None => format!("unlinked transaction #{id} from its provider"),
            },
        );
        if linked {
            if let Some(provider) = provider {
                self.offer_similar(ui, id, provider);
            }
        }
    }

    /// Looks for other expenses with the same bank name and no provider, and asks whether to
    /// link them to the same provider.
    fn offer_similar(&mut self, ui: &AppWindow, id: i64, provider: i64) {
        self.pending_similar = None;
        let Ok(similar) = finance::similar_unlinked_expenses(&self.conn, id) else {
            return;
        };
        if similar.is_empty() {
            return;
        }
        let total: i64 = similar.iter().map(|s| -s.amount).sum();
        let name = self
            .finance
            .as_ref()
            .and_then(|d| d.transactions.iter().find(|t| t.id == id))
            .and_then(|t| t.provider_name.clone())
            .unwrap_or_default();
        let backend = ui.global::<Backend>();
        backend.set_similar_provider(name.into());
        backend.set_similar_count(similar.len() as i32);
        backend.set_similar_total(money(total).into());
        self.pending_similar = Some((similar.iter().map(|s| s.id).collect(), provider));
        self.open_dialog(ui, "link-similar");
    }

    pub fn confirm_link_similar(&mut self, ui: &AppWindow) {
        let Some((ids, provider)) = self.pending_similar.take() else {
            return;
        };
        let count = ids.len();
        self.mutate(
            ui,
            "finance.transaction.link_provider_many",
            &format!("link {count} similar transactions to provider #{provider}"),
            "Despesas associadas ao fornecedor.",
            move |conn, actor, _| finance::link_provider_many(conn, actor, &ids, provider),
            move |linked| format!("linked {linked} similar transactions to provider #{provider}"),
        );
    }

    // --- Payers -------------------------------------------------------------------------

    /// Opens the dialog that says which owner and unit an income came from. An income that was
    /// split between units opens the split instead, which is where it is changed.
    pub fn open_identify(&mut self, ui: &AppWindow, id: i32) {
        if self
            .transaction(i64::from(id))
            .is_some_and(|t| t.is_split())
        {
            return self.open_split(ui, id);
        }
        self.open_identify_one(ui, id);
    }

    /// The usual dialog: one owner and unit for the whole income.
    pub fn open_identify_one(&mut self, ui: &AppWindow, id: i32) {
        let (Some(row), Some(tx)) = (self.row_of(i64::from(id)), self.transaction(i64::from(id)))
        else {
            return;
        };
        let index = match (tx.owner_id, tx.unit_id) {
            (Some(r), Some(u)) => self
                .accounts
                .iter()
                .position(|a| *a == (r, u))
                .map_or(0, |i| i + 1),
            _ => 0,
        };
        let backend = ui.global::<Backend>();
        backend.set_identify_target(tx_row(&row));
        backend.set_identify_index(index as i32);
        self.open_dialog(ui, "identify");
    }

    /// Links an income to the owner and unit it came from (index 0: to none). It then counts
    /// towards that account's quotas, oldest first.
    pub fn identify(&mut self, ui: &AppWindow, tx_id: i32, account: i32, remember: bool) {
        let tx_id = i64::from(tx_id);
        let who = self.account_at(account);
        self.mutate(
            ui,
            "finance.transaction.identify",
            &format!("identify the payer of transaction #{tx_id}"),
            "Identificação do proprietário atualizada.",
            move |conn, actor, _| {
                finance::identify(
                    conn,
                    actor,
                    tx_id,
                    who.map(|(r, _)| r),
                    who.map(|(_, u)| u),
                    remember,
                )
            },
            move |()| {
                let payer = who.map_or("nobody".to_owned(), |(r, u)| {
                    format!("owner #{r} in unit #{u}")
                });
                format!(
                    "identified the payer of transaction #{tx_id} as {payer}{}",
                    if remember {
                        " and remembered the payer name"
                    } else {
                        ""
                    }
                )
            },
        );
    }

    // --- Splitting an income between units ----------------------------------------------

    fn split_index(&self, account: (i64, i64)) -> i32 {
        self.accounts
            .iter()
            .position(|a| *a == account)
            .map_or(0, |i| i as i32 + 1)
    }

    /// Opens the dialog that divides one transfer between the units it pays for. It starts from
    /// the current split, or from what the payer's units owe, oldest quotas first.
    pub fn open_split(&mut self, ui: &AppWindow, id: i32) {
        let id = i64::from(id);
        let (Some(row), Some(data), Some(tx)) =
            (self.row_of(id), self.finance.as_ref(), self.transaction(id))
        else {
            return;
        };
        if tx.amount <= 0 {
            return;
        }
        let total = tx.amount;
        let mut rows: Vec<(i32, String)> = fin::suggest_split(data, tx, self.today())
            .into_iter()
            .map(|(account, cents)| {
                (
                    self.split_index(account),
                    if cents > 0 {
                        amount_input(cents)
                    } else {
                        String::new()
                    },
                )
            })
            .take(MAX_SPLIT_ROWS)
            .collect();
        while rows.len() < 2 {
            rows.push((0, String::new()));
        }
        self.split = Some(SplitDraft {
            tx_id: id,
            total,
            rows,
        });
        ui.global::<Backend>().set_split_target(tx_row(&row));
        self.show_split(ui, true);
        self.open_dialog(ui, "identify-split");
    }

    /// Shows the lines (when `rows` is set; typing never redraws them) and what is still to
    /// share out.
    fn show_split(&self, ui: &AppWindow, rows: bool) {
        let Some(draft) = &self.split else { return };
        let backend = ui.global::<Backend>();
        // Any edit makes an earlier complaint stale.
        backend.set_form_error("".into());
        if rows {
            backend.set_split_rows(model(
                draft
                    .rows
                    .iter()
                    .map(|(account, amount)| SplitRow {
                        account: *account,
                        amount: amount.clone().into(),
                    })
                    .collect(),
            ));
        }
        let mut shared = 0;
        let mut valid = true;
        for (_, amount) in &draft.rows {
            if amount.trim().is_empty() {
                continue;
            }
            match parse_money(amount) {
                Ok(cents) if cents >= 0 => shared += cents,
                _ => valid = false,
            }
        }
        let left = draft.total - shared;
        let (text, balanced) = if !valid {
            ("Há um montante inválido.".to_owned(), false)
        } else if left == 0 {
            (format!("Soma certa: {}", money(draft.total)), true)
        } else if left > 0 {
            (format!("Falta atribuir {}", money(left)), false)
        } else {
            (format!("Excede em {}", money(-left)), false)
        };
        backend.set_split_summary(text.into());
        backend.set_split_balanced(balanced);
    }

    pub fn split_add(&mut self, ui: &AppWindow) {
        let Some(draft) = &mut self.split else { return };
        if draft.rows.len() >= MAX_SPLIT_ROWS {
            return;
        }
        // A new line proposes what is still to share out.
        let shared: i64 = draft
            .rows
            .iter()
            .filter_map(|(_, amount)| parse_money(amount).ok())
            .sum();
        let left = draft.total - shared;
        draft.rows.push((
            0,
            if left > 0 {
                amount_input(left)
            } else {
                String::new()
            },
        ));
        self.show_split(ui, true);
    }

    pub fn split_remove(&mut self, ui: &AppWindow, row: i32) {
        let Some(draft) = &mut self.split else { return };
        if draft.rows.len() > 2 && (row as usize) < draft.rows.len() {
            draft.rows.remove(row as usize);
        }
        self.show_split(ui, true);
    }

    pub fn split_set_account(&mut self, ui: &AppWindow, row: i32, account: i32) {
        if let Some(line) = self
            .split
            .as_mut()
            .and_then(|d| d.rows.get_mut(row as usize))
        {
            line.0 = account;
        }
        self.show_split(ui, false);
    }

    pub fn split_set_amount(&mut self, ui: &AppWindow, row: i32, amount: &str) {
        if let Some(line) = self
            .split
            .as_mut()
            .and_then(|d| d.rows.get_mut(row as usize))
        {
            line.1 = amount.to_owned();
        }
        self.show_split(ui, false);
    }

    pub fn confirm_split(&mut self, ui: &AppWindow) {
        let Some(draft) = &self.split else { return };
        let tx_id = draft.tx_id;
        let intent = format!("split the payer of transaction #{tx_id}");
        let parsed: Result<Vec<ShareInput>, ServiceError> = draft
            .rows
            .iter()
            .map(|(account, amount)| {
                let (owner_id, unit_id) = self
                    .account_at(*account)
                    .ok_or_else(|| invalid("Selecione a fração em todas as linhas."))?;
                if amount.trim().is_empty() {
                    return Err(invalid("Indique o montante em todas as linhas."));
                }
                Ok(ShareInput {
                    owner_id,
                    unit_id,
                    amount: parse_money(amount)?,
                })
            })
            .collect();
        let shares = match parsed {
            Ok(shares) => shares,
            Err(error) => {
                return self.reject(
                    ui,
                    "finance.transaction.split",
                    &self.actor(),
                    &intent,
                    &error,
                )
            }
        };
        let count = shares.len();
        let done = self.mutate(
            ui,
            "finance.transaction.split",
            &intent,
            "Pagamento dividido entre as frações.",
            move |conn, actor, _| finance::identify_split(conn, actor, tx_id, &shares),
            move |()| format!("split transaction #{tx_id} between {count} accounts"),
        );
        if done {
            self.split = None;
        }
    }

    // --- Statement names ----------------------------------------------------------------

    pub fn open_tag_remove(&mut self, ui: &AppWindow, id: i32) {
        // Read from the database, as names are removed from the provider screen too.
        let Some(name) = condo_db::finance::name_label(&self.conn, i64::from(id)) else {
            return;
        };
        let backend = ui.global::<Backend>();
        backend.set_tag_remove_id(id);
        backend.set_tag_remove_name(name.into());
        self.open_dialog(ui, "tag-remove");
    }

    pub fn confirm_tag_remove(&mut self, ui: &AppWindow, id: i32) {
        let id = i64::from(id);
        self.mutate(
            ui,
            "finance.name.delete",
            &format!("remove statement name #{id}"),
            "Nome removido. Os movimentos anteriores foram preservados.",
            move |conn, actor, _| finance::delete_name(conn, actor, id),
            move |()| format!("removed statement name #{id}; linked movements were preserved"),
        );
    }

    // --- Report -------------------------------------------------------------------------

    fn build_report(&self) -> Option<condo_core::report::FinanceReport> {
        let data = self.finance.as_ref()?;
        let transactions: Vec<_> = data
            .transactions
            .iter()
            .map(|t| t.to_bank_transaction())
            .collect();
        Some(financial_report(&transactions, &data.charges, self.today()))
    }

    pub fn open_report(&mut self, ui: &AppWindow) {
        let Some(report) = self.build_report() else {
            return;
        };
        let as_of = date(report.as_of);
        let backend = ui.global::<Backend>();
        backend.set_report_heading(format!("Situação financeira do condomínio - {as_of}").into());
        backend.set_report_scope(
            format!(
                "Movimentos importados até {as_of}. Quotas registadas, incluindo vencimentos futuros. {}",
                match report.statement_date {
                    Some(day) => format!("Saldo bancário conforme extrato de {}.", date(day)),
                    None => "Sem extratos bancários importados.".to_owned(),
                }
            )
            .into(),
        );
        backend.set_report_sections(model(
            report
                .tables
                .iter()
                .map(|table| ReportSection {
                    title: table.title.clone().into(),
                    body: if table.rows.is_empty() {
                        "Sem registos.".into()
                    } else {
                        table
                            .rows
                            .iter()
                            .map(|row| row.join("  ·  "))
                            .collect::<Vec<_>>()
                            .join("\n")
                            .into()
                    },
                })
                .collect(),
        ));
        self.open_dialog(ui, "report");
    }

    /// Saves the report for the current year as a standalone HTML page.
    pub fn export_report(&mut self, ui: &AppWindow) {
        let Some(data) = self.finance.as_ref() else {
            return;
        };
        let (today, year) = (self.today(), self.year());
        let transactions: Vec<_> = data
            .transactions
            .iter()
            .map(|t| t.to_bank_transaction())
            .collect();
        let report = annual_report(&transactions, &data.charges, year, today);
        let html = report_document(&report, today);

        let Some(destination) = self
            .dialogs
            .save_report(&format!("relatorio-financeiro-{year}.html"))
        else {
            return;
        };
        let actor = self.actor();
        let where_to = quote(&destination.display().to_string(), 300);
        match std::fs::write(&destination, html) {
            Ok(()) => {
                self.trail.succeeded(
                    "finance.report.export",
                    &actor,
                    &format!("saved the {year} financial report to {where_to}"),
                    None,
                );
                self.notice(ui, "success", &format!("Relatório de {year} guardado."));
            }
            Err(error) => {
                self.trail.failed(
                    "finance.report.export",
                    &actor,
                    &format!("save the {year} financial report to {where_to}"),
                    AuditFailure {
                        kind: "write_failed".to_owned(),
                        reason: error.to_string(),
                        status: None,
                    },
                    None,
                );
                self.notice(
                    ui,
                    "error",
                    "Não foi possível guardar o relatório. Verifique a pasta escolhida e tente novamente.",
                );
            }
        }
    }

    /// One line per unit with an owner: `A - Diogo Almeida`, to start the attendance list from.
    fn ata_attendance(&self) -> String {
        self.ata_units()
            .into_iter()
            .map(|u| format!("{} - {}", u.label, u.owner))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The units that share the budget, each with the owner who answers for it.
    fn ata_units(&self) -> Vec<AtaUnit> {
        self.directory
            .units
            .iter()
            .filter_map(|unit| {
                let owner = self.directory.relationships.iter().find(|r| {
                    r.unit_id == unit.id && r.role == UnitRole::Owner && r.end_date.is_none()
                })?;
                Some(AtaUnit {
                    label: unit.label.clone(),
                    owner: owner.name.clone(),
                })
            })
            .collect()
    }

    /// Every figure of the year shown that the ata needs, from the books last read.
    fn ata_books(&self) -> Option<AtaFinance> {
        let year = self.year();
        let data = self.finance.as_ref()?;
        let (accounts, next) = (
            budget::get(&self.conn, year).ok()?,
            budget::get(&self.conn, year + 1).ok()?,
        );
        let to_budget = |b: &budget::Budget| AtaBudget {
            lines: b
                .lines
                .iter()
                .map(|l| AtaBudgetLine {
                    label: l.label.clone(),
                    provider_name: l.provider_name.clone(),
                    amount: l.amount,
                })
                .collect(),
            fund: b.fund,
        };
        let transactions: Vec<_> = data
            .transactions
            .iter()
            .map(|t| t.to_bank_transaction())
            .collect();
        Some(ata_finance(
            &transactions,
            &data.charges,
            &to_budget(&accounts),
            &to_budget(&next),
            &self.ata_units(),
            year,
            DEFAULT_INSTALMENTS,
        ))
    }

    fn ata_input(&self, identity: &Identity, meeting: &Meeting) -> AtaInput {
        AtaInput {
            year: self.year(),
            condominium: identity.condominium.clone(),
            address: identity.address.clone(),
            nipc: identity.nipc.clone(),
            administrator: identity.administrator.clone(),
            administrator_nif: identity.administrator_nif.clone(),
            cosigner: identity.cosigner.clone(),
            cosigner_nif: identity.cosigner_nif.clone(),
            meeting_date: parse_input_date(&meeting.date),
            meeting_time: meeting.time.clone(),
            location: meeting.location.clone(),
            convocation: if meeting.convocation == 1 {
                Convocation::Second
            } else {
                Convocation::First
            },
            quorum: meeting.quorum.clone(),
            attendance: meeting.attendance.clone(),
        }
    }

    fn ata_forms(draft: &AtaDraft) -> (Identity, Meeting) {
        (
            Identity {
                condominium: draft.condominium.trim().to_owned(),
                address: draft.address.trim().to_owned(),
                nipc: draft.nipc.trim().to_owned(),
                administrator: draft.administrator.trim().to_owned(),
                administrator_nif: draft.administrator_nif.trim().to_owned(),
                cosigner: draft.cosigner.trim().to_owned(),
                cosigner_nif: draft.cosigner_nif.trim().to_owned(),
            },
            Meeting {
                date: draft.meeting_date.trim().to_owned(),
                time: draft.meeting_time.trim().to_owned(),
                location: draft.location.trim().to_owned(),
                convocation: u8::from(draft.convocation == 1),
                quorum: draft.quorum.trim().to_owned(),
                attendance: draft.attendance.trim().to_owned(),
            },
        )
    }

    fn ata_draft(identity: Identity, meeting: Meeting, texts: &AtaTexts) -> AtaDraft {
        let [opening, presidency, quorum, accounts, administration, budget, other] =
            texts.as_array().map(|t| t.to_owned().into());
        AtaDraft {
            condominium: identity.condominium.into(),
            address: identity.address.into(),
            nipc: identity.nipc.into(),
            administrator: identity.administrator.into(),
            administrator_nif: identity.administrator_nif.into(),
            cosigner: identity.cosigner.into(),
            cosigner_nif: identity.cosigner_nif.into(),
            meeting_date: meeting.date.into(),
            meeting_time: meeting.time.into(),
            location: meeting.location.into(),
            convocation: i32::from(meeting.convocation),
            quorum: meeting.quorum.into(),
            attendance: meeting.attendance.into(),
            text_opening: opening,
            text_presidency: presidency,
            text_quorum: quorum,
            text_accounts: accounts,
            text_administration: administration,
            text_budget: budget,
            text_other: other,
        }
    }

    /// Shows `draft` on the page and makes it reload its fields.
    fn show_ata_draft(&self, ui: &AppWindow, draft: AtaDraft) {
        let backend = ui.global::<Backend>();
        backend.set_ata_draft(draft);
        backend.set_ata_revision(backend.get_ata_revision() + 1);
    }

    /// Reads the saved draft of the year shown: the form, and each paragraph as the person
    /// rewrote it or, if they did not, as the books say it should read.
    pub(super) fn load_ata(&mut self, ui: &AppWindow) {
        let year = self.year();
        let (Ok(mut identity), Ok(mut meeting), Ok(rewritten), Some(books)) = (
            ata_settings::load_identity(&self.conn),
            ata_settings::load_meeting(&self.conn, year),
            ata_settings::load_texts(&self.conn, year, &TEXT_KEYS),
            self.ata_books(),
        ) else {
            return self.notice(ui, "error", super::UNEXPECTED);
        };
        if meeting.attendance.is_empty() {
            meeting.attendance = self.ata_attendance();
        }
        // Whoever is signed in is the likeliest administrator, until they say otherwise.
        if identity.administrator.is_empty() {
            identity.administrator = self
                .session
                .as_ref()
                .and_then(|s| users::find_by_email(&self.conn, &s.email).ok().flatten())
                .and_then(|user| user.full_name)
                .unwrap_or_default();
        }
        let generated = ata_texts(&self.ata_input(&identity, &meeting), &books);
        let shown = TEXT_KEYS
            .iter()
            .zip(generated.as_array())
            .map(|(key, made)| {
                rewritten
                    .get(*key)
                    .cloned()
                    .unwrap_or_else(|| made.to_owned())
            })
            .collect::<Vec<_>>();
        self.ata_baseline = generated.as_array().map(str::to_owned).to_vec();
        self.ata_year = Some(year);
        self.ata_stashed = None;
        let texts = AtaTexts::from_array(shown.try_into().expect("seven paragraphs"));
        self.show_ata_draft(ui, Self::ata_draft(identity, meeting, &texts));
    }

    /// Shows the Ata page; it reads the saved draft only if its form holds none for this year.
    pub fn open_ata(&mut self, ui: &AppWindow) {
        self.show_page(ui, "ata");
    }

    /// One paragraph as the books and the form, as typed now, would have it written.
    pub fn ata_text(&self, index: i32, draft: &AtaDraft) -> String {
        let (identity, meeting) = Self::ata_forms(draft);
        let Some(books) = self.ata_books() else {
            return String::new();
        };
        let texts = ata_texts(&self.ata_input(&identity, &meeting), &books);
        usize::try_from(index)
            .ok()
            .and_then(|i| texts.as_array().get(i).map(|t| (*t).to_owned()))
            .unwrap_or_default()
    }

    /// Writes the form and the rewritten paragraphs of the year shown, and says what the ata is
    /// made of. A paragraph is kept as written only if it differs both from what the books said
    /// when the page was loaded (so it was not just left alone) and from what they say now (so it
    /// was not just reset); any other paragraph follows the data.
    fn store_ata(&self, draft: &AtaDraft) -> Result<StoredAta, ServiceError> {
        let year = self.year();
        let books = self
            .ata_books()
            .ok_or_else(|| ServiceError::Rejected(super::UNEXPECTED.into()))?;
        let (identity, meeting) = Self::ata_forms(draft);
        let input = self.ata_input(&identity, &meeting);
        let generated = ata_texts(&input, &books);
        let typed_texts = [
            &draft.text_opening,
            &draft.text_presidency,
            &draft.text_quorum,
            &draft.text_accounts,
            &draft.text_administration,
            &draft.text_budget,
            &draft.text_other,
        ];
        let kept: Vec<Option<String>> = typed_texts
            .iter()
            .zip(generated.as_array())
            .enumerate()
            .map(|(i, (typed, made))| {
                let typed = typed.trim();
                let before = self.ata_baseline.get(i).map(|t| t.trim());
                (!typed.is_empty() && Some(typed) != before && typed != made.trim())
                    .then(|| typed.to_owned())
            })
            .collect();

        ata_settings::save_identity(&self.conn, &identity)?;
        ata_settings::save_meeting(&self.conn, year, &meeting)?;
        let rows: Vec<(&str, Option<&str>)> = TEXT_KEYS
            .iter()
            .zip(&kept)
            .map(|(key, text)| (*key, text.as_deref()))
            .collect();
        ata_settings::save_texts(&self.conn, year, &rows)?;

        let texts = AtaTexts::from_array(
            kept.into_iter()
                .zip(generated.as_array())
                .map(|(rewritten, made)| rewritten.unwrap_or_else(|| made.to_owned()))
                .collect::<Vec<_>>()
                .try_into()
                .expect("seven paragraphs"),
        );
        Ok(StoredAta {
            input,
            books,
            texts,
            identity,
            meeting,
            generated: generated.as_array().map(str::to_owned).to_vec(),
        })
    }

    /// Quietly keeps what is typed on the page, so closing the app or signing out loses nothing.
    /// `revision` is the one the page last filled its fields from: a page that has not caught up
    /// with the draft just loaded must not overwrite it with what it held before.
    pub fn stash_ata(&mut self, ui: &AppWindow, draft: &AtaDraft, revision: i32) {
        if self.session.is_none()
            || self.ata_year != Some(self.year())
            || revision != ui.global::<Backend>().get_ata_revision()
        {
            return;
        }
        let fingerprint = format!("{:?}", Self::ata_forms(draft))
            + &[
                &draft.text_opening,
                &draft.text_presidency,
                &draft.text_quorum,
                &draft.text_accounts,
                &draft.text_administration,
                &draft.text_budget,
                &draft.text_other,
            ]
            .map(|t| t.as_str())
            .join("\u{1}");
        if self.ata_stashed.as_deref() == Some(fingerprint.as_str()) {
            return;
        }
        if self.store_ata(draft).is_ok() {
            self.ata_stashed = Some(fingerprint);
        }
    }

    /// Saves the form and the rewritten paragraphs of the year shown, then reloads the page so
    /// the paragraphs that were not rewritten follow the form. Returns what the ata is made of.
    fn persist_ata(
        &mut self,
        ui: &AppWindow,
        draft: &AtaDraft,
    ) -> Option<(AtaInput, AtaFinance, AtaTexts)> {
        let year = self.year();
        let actor = self.actor();
        let intent = format!("save the {year} assembly minutes draft");
        let typed = draft.meeting_date.trim();
        if !typed.is_empty() && parse_input_date(typed).is_none() {
            let error =
                ServiceError::InvalidInput("Indique a data da assembleia como dd/mm/aaaa.".into());
            self.reject(ui, "finance.ata.save", &actor, &intent, &error);
            self.notice(ui, "error", "Indique a data da assembleia como dd/mm/aaaa.");
            return None;
        }
        let stored = match self.store_ata(draft) {
            Ok(stored) => stored,
            Err(error) => {
                self.reject(ui, "finance.ata.save", &actor, &intent, &error);
                self.notice(ui, "error", &friendly(&error));
                return None;
            }
        };
        self.ata_baseline = stored.generated;
        self.ata_stashed = None;
        self.show_ata_draft(
            ui,
            Self::ata_draft(stored.identity, stored.meeting, &stored.texts),
        );
        Some((stored.input, stored.books, stored.texts))
    }

    pub fn save_ata(&mut self, ui: &AppWindow, draft: &AtaDraft) {
        let year = self.year();
        if self.persist_ata(ui, draft).is_some() {
            self.trail.succeeded(
                "finance.ata.save",
                &self.actor(),
                &format!("saved the {year} assembly minutes draft"),
                None,
            );
            self.notice(ui, "success", "Rascunho guardado.");
        }
    }

    fn missing_fields(html: &str) -> String {
        match unfilled_placeholders(html).len() {
            0 => String::new(),
            1 => " Falta preencher 1 campo.".to_owned(),
            n => format!(" Faltam preencher {n} campos."),
        }
    }

    /// Saves the draft, then the ata of the year shown as a standalone HTML page, with what
    /// the books cannot know left as `[PLACEHOLDERS]`.
    pub fn export_ata(&mut self, ui: &AppWindow, draft: &AtaDraft) {
        let year = self.year();
        let Some((input, books, texts)) = self.persist_ata(ui, draft) else {
            return;
        };
        let html = ata_document(&input, &books, &texts, self.today());
        let Some(destination) = self
            .dialogs
            .save_report(&format!("ata-assembleia-{year}.html"))
        else {
            return self.notice(ui, "success", "Rascunho guardado.");
        };
        let actor = self.actor();
        let where_to = quote(&destination.display().to_string(), 300);
        let todo = Self::missing_fields(&html);
        match std::fs::write(&destination, html) {
            Ok(()) => {
                self.trail.succeeded(
                    "finance.ata.export",
                    &actor,
                    &format!("saved the {year} assembly minutes to {where_to}"),
                    None,
                );
                self.notice(ui, "success", &format!("Ata de {year} guardada.{todo}"));
            }
            Err(error) => {
                self.trail.failed(
                    "finance.ata.export",
                    &actor,
                    &format!("save the {year} assembly minutes to {where_to}"),
                    AuditFailure {
                        kind: "write_failed".to_owned(),
                        reason: error.to_string(),
                        status: None,
                    },
                    None,
                );
                self.notice(
                    ui,
                    "error",
                    "Não foi possível guardar a ata. Verifique a pasta escolhida e tente novamente.",
                );
            }
        }
    }

    /// Saves the draft and opens the ata in the browser, whose print dialog makes the PDF.
    pub fn print_ata(&mut self, ui: &AppWindow, draft: &AtaDraft) {
        let year = self.year();
        let Some((input, books, texts)) = self.persist_ata(ui, draft) else {
            return;
        };
        let html = ata_document(&input, &books, &texts, self.today());
        let path = std::env::temp_dir().join(format!("ata-assembleia-{year}.html"));
        let actor = self.actor();
        let opened = std::fs::write(&path, html)
            .map_err(|error| error.to_string())
            .and_then(|()| self.opener.open_file(&path));
        match opened {
            Ok(()) => {
                self.trail.succeeded(
                    "finance.ata.print",
                    &actor,
                    &format!("opened the {year} assembly minutes to print"),
                    None,
                );
                self.notice(
                    ui,
                    "success",
                    "Ata aberta no navegador: imprima e escolha «Guardar como PDF».",
                );
            }
            Err(reason) => {
                self.trail.failed(
                    "finance.ata.print",
                    &actor,
                    &format!("open the {year} assembly minutes to print"),
                    AuditFailure {
                        kind: "open_failed".to_owned(),
                        reason,
                        status: None,
                    },
                    None,
                );
                self.notice(ui, "error", "Não foi possível abrir a ata no navegador.");
            }
        }
    }

    pub fn copy_report(&mut self, ui: &AppWindow) {
        let Some(report) = self.build_report() else {
            return;
        };
        let clip = report_clipboard(&report);
        match self.clipboard.copy_html(&clip.html, &clip.text) {
            Ok(()) => {
                self.trail
                    .succeeded("finance.report.copy", &self.actor(), "copied the financial summary", None);
                ui.global::<Backend>().set_dialog("".into());
                self.notice(ui, "success", "Resumo copiado com tabelas formatadas.");
            }
            Err(_) => ui.global::<Backend>().set_form_error(
                "Não foi possível copiar. Verifique a permissão de acesso à área de transferência e tente novamente."
                    .into(),
            ),
        }
    }
}

/// Registers the finance callbacks of the window.
pub fn attach(ui: &AppWindow, controller: &Rc<RefCell<Controller>>) {
    let backend = ui.global::<Backend>();
    macro_rules! on {
        ($setter:ident, |$c:ident, $ui:ident $(, $arg:ident)*| $body:expr) => {{
            let (controller, weak) = (controller.clone(), ui.as_weak());
            backend.$setter(move |$($arg),*| {
                let $ui = weak.upgrade().expect("window outlives its callbacks");
                #[allow(unused_mut)]
                let mut $c = controller.borrow_mut();
                $body
            });
        }};
    }
    on!(on_fin_set_view, |c, ui, i| c.fin_set_view(&ui, i));
    on!(on_fin_set_month, |c, ui, i| c.fin_set_month(&ui, i));
    on!(on_fin_set_category, |c, ui, i| c.fin_set_category(&ui, i));
    on!(on_import_statement, |c, ui| c.import_statement(&ui));
    on!(on_open_charge, |c, ui| c.open_charge(&ui));
    on!(on_create_charge, |c,
                           ui,
                           account,
                           description,
                           due,
                           amount| c
        .create_charge(
            &ui,
            account,
            description.as_str(),
            due.as_str(),
            amount.as_str()
        ));
    on!(on_open_opening, |c, ui| c.open_opening(&ui));
    on!(on_set_opening_balance, |c, ui, account, kind, amount| c
        .set_opening_balance(&ui, account, kind, amount.as_str()));
    on!(on_open_classify, |c, ui, id| c.open_classify(&ui, id));
    on!(on_classify, |c, ui, id, category, remember| c
        .classify(&ui, id, category, remember));
    on!(on_open_identify, |c, ui, id| c.open_identify(&ui, id));
    on!(on_open_identify_one, |c, ui, id| c
        .open_identify_one(&ui, id));
    on!(on_open_split, |c, ui, id| c.open_split(&ui, id));
    on!(on_split_add, |c, ui| c.split_add(&ui));
    on!(on_split_remove, |c, ui, row| c.split_remove(&ui, row));
    on!(on_split_set_account, |c, ui, row, account| c
        .split_set_account(&ui, row, account));
    on!(on_split_set_amount, |c, ui, row, amount| c
        .split_set_amount(&ui, row, amount.as_str()));
    on!(on_confirm_split, |c, ui| c.confirm_split(&ui));
    on!(on_identify, |c, ui, id, account, remember| c
        .identify(&ui, id, account, remember));
    on!(on_confirm_link_similar, |c, ui| c.confirm_link_similar(&ui));
    on!(on_open_tag_remove, |c, ui, id| c.open_tag_remove(&ui, id));
    on!(on_confirm_tag_remove, |c, ui, id| c
        .confirm_tag_remove(&ui, id));
    on!(on_open_budget_line, |c, ui, id| c.open_budget_line(&ui, id));
    on!(on_save_budget_line, |c, ui, id, provider, label, amount| c
        .save_budget_line(
            &ui,
            id,
            provider,
            label.as_str(),
            amount.as_str()
        ));
    on!(on_delete_budget_line, |c, ui, id| c
        .delete_budget_line(&ui, id));
    on!(on_open_budget_fund, |c, ui| c.open_budget_fund(&ui));
    on!(on_save_budget_fund, |c, ui, amount| c
        .save_budget_fund(&ui, amount.as_str()));
    on!(on_copy_budget, |c, ui| c.copy_budget(&ui));
    on!(on_open_budget_emit, |c, ui| c.open_budget_emit(&ui));
    on!(on_emit_budget, |c, ui, name, due, instalments| c
        .emit_budget(&ui, name.as_str(), due.as_str(), instalments));
    on!(on_open_report, |c, ui| c.open_report(&ui));
    on!(on_copy_report, |c, ui| c.copy_report(&ui));
    on!(on_export_report, |c, ui| c.export_report(&ui));
    on!(on_open_ata, |c, ui| c.open_ata(&ui));
    on!(on_stash_ata, |c, ui, draft, revision| c
        .stash_ata(&ui, &draft, revision));
    on!(on_save_ata, |c, ui, draft| c.save_ata(&ui, &draft));
    on!(on_export_ata, |c, ui, draft| c.export_ata(&ui, &draft));
    on!(on_print_ata, |c, ui, draft| c.print_ata(&ui, &draft));
    {
        let controller = controller.clone();
        backend.on_ata_text(move |index, draft| controller.borrow().ata_text(index, &draft).into());
    }
}
