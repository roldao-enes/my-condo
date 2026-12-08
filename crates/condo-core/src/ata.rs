//! The minutes (ata) of the annual ordinary assembly, pre-filled from the books.
//!
//! The assembly approves the accounts of `year` and the budget of `year + 1`. What the app knows
//! (bank balance, budget against what was spent, what each unit owes, the next budget and its
//! quotas) is filled in; what only the administrator can write (the votes, the discussion) is
//! left as `[PLACEHOLDERS]`, which [`crate::templates::unfilled_placeholders`] can list.

use std::collections::HashMap;

use chrono::NaiveDate;

use crate::balances::Charge;
use crate::budget::{instalments, plan};
use crate::locale::{collate_pt, date, date_long, money};
use crate::report::{escape_html, BankTransaction, UNEXPECTED};

/// How the quotas of the new budget are paid, unless the caller says otherwise.
pub const DEFAULT_INSTALMENTS: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Convocation {
    #[default]
    First,
    Second,
}

/// What the administrator enters for this meeting and what identifies the condominium.
#[derive(Debug, Clone, Default)]
pub struct AtaInput {
    /// The year whose accounts are approved; the budget is that of the following year.
    pub year: i32,
    pub condominium: String,
    pub address: String,
    pub nipc: String,
    pub administrator: String,
    pub administrator_nif: String,
    pub cosigner: String,
    pub cosigner_nif: String,
    pub meeting_date: Option<NaiveDate>,
    pub meeting_time: String,
    pub location: String,
    pub convocation: Convocation,
    /// Share of the capital present or represented, as written: `80%`.
    pub quorum: String,
    /// One line per unit: `A - Diogo Almeida (representado por ...)`.
    pub attendance: String,
}

/// A unit and the owner who answers for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtaUnit {
    pub label: String,
    pub owner: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtaBudgetLine {
    pub label: String,
    pub provider_name: Option<String>,
    pub amount: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AtaBudget {
    pub lines: Vec<AtaBudgetLine>,
    pub fund: i64,
}

impl AtaBudget {
    fn expenses(&self) -> i64 {
        self.lines.iter().map(|l| l.amount).sum()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpendRow {
    pub label: String,
    pub budgeted: i64,
    pub executed: i64,
}

/// One account's year, in cents. Positive balances are credit, negative ones debt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebtRow {
    pub unit: String,
    pub owner: String,
    pub opening: i64,
    pub expected: i64,
    pub received: i64,
    pub closing: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaRow {
    pub unit: String,
    pub owner: String,
    pub budget: i64,
    pub fund: i64,
    pub total: i64,
    pub instalment: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtaFinance {
    pub year: i32,
    pub bank_balance: Option<i64>,
    pub bank_date: Option<NaiveDate>,
    pub spend: Vec<SpendRow>,
    pub budgeted: i64,
    pub executed: i64,
    pub debts: Vec<DebtRow>,
    /// What owners owe at the end of the year (accounts in credit do not offset it).
    pub owed: i64,
    pub next: AtaBudget,
    pub quotas: Vec<QuotaRow>,
    pub instalments: u32,
}

impl AtaFinance {
    pub fn surplus(&self) -> i64 {
        self.budgeted - self.executed
    }
}

/// Income as (date, owner, unit, amount) parts, whole or split between units.
fn income_parts(transactions: &[BankTransaction]) -> Vec<(NaiveDate, i64, i64, i64)> {
    transactions
        .iter()
        .filter(|t| t.amount > 0)
        .flat_map(|t| {
            let single = t.account.map(|(o, u)| (t.date, o, u, t.amount));
            let parts = t.shares.iter().map(|&(o, u, a)| (t.date, o, u, a));
            single.into_iter().chain(parts)
        })
        .collect()
}

/// Derives every figure the ata needs. `accounts` is the budget of `year` (what was planned),
/// `next` that of `year + 1`; `units` are the units billed for it.
pub fn ata_finance(
    transactions: &[BankTransaction],
    charges: &[Charge],
    accounts: &AtaBudget,
    next: &AtaBudget,
    units: &[AtaUnit],
    year: i32,
    instalments_count: u32,
) -> AtaFinance {
    let start = NaiveDate::from_ymd_opt(year, 1, 1).expect("valid year");
    let end = NaiveDate::from_ymd_opt(year, 12, 31).expect("valid year");

    // The bank balance is that of the latest movement on or before the end of the year.
    let latest = transactions
        .iter()
        .filter(|t| t.date <= end)
        .max_by_key(|t| (t.date, t.id));

    // Spending: each provider's expenses of the year against the lines planned for it.
    let in_year = |t: &&BankTransaction| t.date >= start && t.date <= end && t.amount < 0;
    let mut spent: HashMap<String, i64> = HashMap::new();
    for t in transactions.iter().filter(in_year) {
        let provider = t
            .provider_name
            .as_deref()
            .filter(|name| !name.is_empty())
            .unwrap_or(UNEXPECTED);
        *spent.entry(provider.to_owned()).or_default() -= t.amount;
    }
    let executed: i64 = spent.values().sum();
    let mut spend: Vec<SpendRow> = Vec::new();
    for line in &accounts.lines {
        let provider = line.provider_name.as_deref().filter(|n| !n.is_empty());
        // Lines of one provider share what it was paid: show it on the first, so it adds up once.
        let taken = provider
            .filter(|name| {
                !spend
                    .iter()
                    .any(|row| row.label.contains(&format!("({name})")))
            })
            .and_then(|name| spent.remove(name))
            .unwrap_or(0);
        let label = match provider {
            Some(name) => format!("{} ({name})", line.label),
            None => line.label.clone(),
        };
        spend.push(SpendRow {
            label,
            budgeted: line.amount,
            executed: taken,
        });
    }
    // Whatever was paid to someone with no line in the budget.
    let mut rest: Vec<(String, i64)> = spent.into_iter().collect();
    rest.sort_by(|a, b| {
        (a.0 == UNEXPECTED)
            .cmp(&(b.0 == UNEXPECTED))
            .then_with(|| collate_pt(&a.0, &b.0))
    });
    spend.extend(rest.into_iter().map(|(label, executed)| SpendRow {
        label,
        budgeted: 0,
        executed,
    }));

    // Debts: what each account was charged against what it paid.
    let parts = income_parts(transactions);
    let mut debts: Vec<DebtRow> = Vec::new();
    let mut index: HashMap<(i64, i64), usize> = HashMap::new();
    for charge in charges {
        let key = (charge.owner_id, charge.unit_id);
        let i = *index.entry(key).or_insert_with(|| {
            debts.push(DebtRow {
                unit: charge.unit_label.clone(),
                owner: charge.name.clone(),
                opening: 0,
                expected: 0,
                received: 0,
                closing: 0,
            });
            debts.len() - 1
        });
        if charge.due_date < start {
            debts[i].opening -= charge.amount;
        } else if charge.due_date <= end {
            debts[i].expected += charge.amount;
        }
    }
    for &(day, owner, unit, amount) in &parts {
        let Some(&i) = index.get(&(owner, unit)) else {
            continue;
        };
        if day < start {
            debts[i].opening += amount;
        } else if day <= end {
            debts[i].received += amount;
        }
    }
    for row in &mut debts {
        row.closing = row.opening + row.received - row.expected;
    }
    debts.sort_by(|a, b| collate_pt(&a.unit, &b.unit).then_with(|| collate_pt(&a.owner, &b.owner)));
    let owed = debts.iter().map(|d| (-d.closing).max(0)).sum();

    // The next budget and what each unit pays of it.
    let owners = units.len() as i64;
    let share = plan(next.expenses(), next.fund, owners);
    let fund_part = if owners > 0 {
        (next.fund + owners - 1) / owners
    } else {
        0
    };
    let count = instalments_count.clamp(1, 12);
    let instalment = instalments(share.per_owner, count)
        .first()
        .copied()
        .unwrap_or(0);
    let mut sorted: Vec<&AtaUnit> = units.iter().collect();
    sorted.sort_by(|a, b| collate_pt(&a.label, &b.label));
    let quotas = sorted
        .into_iter()
        .map(|u| QuotaRow {
            unit: u.label.clone(),
            owner: u.owner.clone(),
            budget: share.per_owner - fund_part,
            fund: fund_part,
            total: share.per_owner,
            instalment,
        })
        .collect();

    AtaFinance {
        year,
        bank_balance: latest.map(|t| t.balance),
        bank_date: latest.map(|t| t.date),
        budgeted: accounts.expenses(),
        executed,
        spend,
        debts,
        owed,
        next: next.clone(),
        quotas,
        instalments: count,
    }
}

/// `value`, or `placeholder` when it is blank.
fn or_placeholder(value: &str, placeholder: &str) -> String {
    let value = value.trim();
    if value.is_empty() {
        placeholder.to_owned()
    } else {
        value.to_owned()
    }
}

/// Permilagem of each unit when they all weigh the same, as the quota map writes it.
fn permilage(units: usize) -> String {
    if units == 0 {
        return String::new();
    }
    format!("{:.4}", 1000.0 / units as f64).replace('.', ",")
}

const CELL: &str = "border:1px solid #999;padding:4px 8px;text-align:left;vertical-align:top;";

fn html_table(headers: &[&str], rows: &[Vec<String>], total: Option<Vec<String>>) -> String {
    let mut html = String::from(
        "<table style=\"border-collapse:collapse;width:100%;\" border=\"1\" cellpadding=\"4\" cellspacing=\"0\">\n<thead><tr>",
    );
    for h in headers {
        html.push_str(&format!(
            "<th style=\"{CELL}background-color:#edf1ee;\">{}</th>",
            escape_html(h)
        ));
    }
    html.push_str("</tr></thead>\n<tbody>\n");
    for row in rows {
        html.push_str("<tr>");
        for cell in row {
            html.push_str(&format!("<td style=\"{CELL}\">{}</td>", escape_html(cell)));
        }
        html.push_str("</tr>\n");
    }
    if let Some(total) = total {
        html.push_str("<tr>");
        for cell in total {
            html.push_str(&format!(
                "<td style=\"{CELL}font-weight:bold;\">{}</td>",
                escape_html(&cell)
            ));
        }
        html.push_str("</tr>\n");
    }
    html.push_str("</tbody>\n</table>\n");
    html
}

fn p(text: &str) -> String {
    format!("<p>{}</p>\n", escape_html(text))
}

/// The paragraphs of the ata that the administrator may rewrite: one per part of the meeting.
/// Plain text; a line break starts a new paragraph.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AtaTexts {
    pub opening: String,
    pub presidency: String,
    pub quorum: String,
    pub accounts: String,
    pub administration: String,
    pub budget: String,
    pub other: String,
}

/// Names of the paragraphs, in the order of the document (and of [`AtaTexts::as_array`]).
pub const TEXT_KEYS: [&str; 7] = [
    "opening",
    "presidency",
    "quorum",
    "accounts",
    "administration",
    "budget",
    "other",
];

impl AtaTexts {
    pub fn as_array(&self) -> [&str; 7] {
        [
            &self.opening,
            &self.presidency,
            &self.quorum,
            &self.accounts,
            &self.administration,
            &self.budget,
            &self.other,
        ]
    }

    pub fn from_array(values: [String; 7]) -> Self {
        let [opening, presidency, quorum, accounts, administration, budget, other] = values;
        Self {
            opening,
            presidency,
            quorum,
            accounts,
            administration,
            budget,
            other,
        }
    }
}

/// The wording of every paragraph, filled from the form and the books. What cannot be known is
/// left as a `[PLACEHOLDER]`.
pub fn ata_texts(input: &AtaInput, finance: &AtaFinance) -> AtaTexts {
    let year = input.year;
    let next_year = year + 1;
    let meeting_long = input
        .meeting_date
        .map_or_else(|| "[DATA DA ASSEMBLEIA]".to_owned(), date_long);
    let address = or_placeholder(&input.address, "[MORADA DO CONDOMÍNIO]");
    let nipc = or_placeholder(&input.nipc, "[NIPC]");
    let administrator = or_placeholder(&input.administrator, "[NOME DO ADMINISTRADOR]");
    let administrator_nif = or_placeholder(&input.administrator_nif, "[NIF DO ADMINISTRADOR]");
    let cosigner = or_placeholder(&input.cosigner, "[NOME DO CONDÓMINO COSSIGNATÁRIO]");
    let cosigner_nif = or_placeholder(&input.cosigner_nif, "[NIF DO COSSIGNATÁRIO]");
    let time = or_placeholder(&input.meeting_time, "[HORA]");
    let location = or_placeholder(&input.location, "[LOCAL OU MEIO DA REUNIÃO]");
    let quorum = or_placeholder(&input.quorum, "[PERCENTAGEM]");
    let convocation = match input.convocation {
        Convocation::First => "primeira",
        Convocation::Second => "segunda",
    };
    let year_end_day = NaiveDate::from_ymd_opt(year, 12, 31).expect("valid year");
    let year_end = date(year_end_day);

    let opening = format!(
        "No dia {meeting_long}, pelas {time}, reuniu em {convocation} convocatória, {location}, \
         nos termos do artigo 1432.º do Código Civil, a Assembleia Geral Ordinária de Condóminos \
         do prédio em regime de propriedade horizontal, sito em {address}, com o NIPC {nipc}, \
         para deliberar sobre os seguintes assuntos da Ordem de Trabalhos:"
    );
    let presidency = format!(
        "Assumiu a Presidência da Mesa o Sr. {administrator}, com o NIF {administrator_nif}, \
         na qualidade de administrador."
    );
    let quorum = format!(
        "Verificou, pela lista de presenças, que estavam presentes e representados os condóminos \
         que totalizavam {quorum} do capital investido, razão pela qual a Assembleia estava em \
         condições de apreciar e deliberar, válida e regularmente, sobre todos os pontos da \
         ordem de trabalhos. [PROCURAÇÕES: indicar quem se fez representar por quem; \
         as procurações serão anexadas à presente ata.]"
    );

    let result = if finance.surplus() >= 0 {
        format!("um saldo positivo de {}", money(finance.surplus()))
    } else {
        format!("um saldo negativo de {}", money(-finance.surplus()))
    };
    let kept = if finance.surplus() >= 0 {
        "cumprido"
    } else {
        "excedido"
    };
    let bank = match (finance.bank_balance, finance.bank_date) {
        (Some(balance), Some(day)) if day == year_end_day => format!(
            "a {year_end}, o condomínio apresenta um saldo bancário no montante de {}",
            money(balance)
        ),
        (Some(balance), Some(day)) => format!(
            "o saldo bancário do último extrato, de {}, é de {}",
            date(day),
            money(balance)
        ),
        _ => "[SALDO BANCÁRIO: não há extratos importados]".to_owned(),
    };
    let accounts = format!(
        "No primeiro ponto da ordem de trabalhos, o Sr. {administrator} começou por apresentar \
         as contas relativas ao exercício de {year}, tendo referido que o orçamento foi {kept}, \
         com {result}. Disse ainda que {bank}. As dívidas dos condóminos ascendiam a {}. \
         [REFERIR ACORDOS, ENCONTROS DE CONTAS E DESPESAS EXTRAORDINÁRIAS DO ANO.] \
         Colocadas as contas à votação, foram [APROVADAS POR UNANIMIDADE].",
        money(finance.owed)
    );

    let administration = format!(
        "No segundo ponto da ordem de trabalhos, [DELIBERAÇÃO SOBRE A ADMINISTRAÇÃO ANTERIOR, \
         SE HOUVER]. Foi [UNANIMEMENTE] nomeado {administrator}, com o NIF {administrator_nif}, \
         como Administrador do condomínio para o ano de {next_year}. Manter-se-á em funções até à \
         realização da próxima Assembleia Geral Ordinária, devendo a mesma ser efetuada, no \
         limite, até março do ano seguinte. Relativamente à abertura, movimentação e fecho das \
         contas do condomínio, esta será feita com duas assinaturas, uma do administrador e \
         outra do condómino Sr. {cosigner}, com o NIF {cosigner_nif}."
    );

    let next = &finance.next;
    let share = plan(next.expenses(), next.fund, finance.quotas.len() as i64);
    let budget = if next.lines.is_empty() {
        format!(
            "No ponto três da ordem de trabalhos, foi apresentada a proposta de orçamento para \
             {next_year}. [ORÇAMENTO DE {next_year} AINDA NÃO PREENCHIDO NA APLICAÇÃO.] \
             Colocado o orçamento à votação, foi [APROVADO POR UNANIMIDADE]."
        )
    } else {
        format!(
            "No ponto três da ordem de trabalhos, foi apresentada a proposta de orçamento para \
             {next_year}, com despesas de {} e um fundo de reserva de {}, num total de {} a \
             cobrar, o que corresponde a uma quota anual de {} por fração, paga em {} \
             prestações. [REFERIR SE AS QUOTAS SE MANTÊM OU ALTERAM FACE AO ANO ANTERIOR.] \
             Colocado o orçamento à votação, foi [APROVADO POR UNANIMIDADE].",
            money(share.expenses),
            money(share.fund),
            money(share.total),
            money(share.per_owner),
            finance.instalments
        )
    };

    AtaTexts {
        opening,
        presidency,
        quorum,
        accounts,
        administration,
        budget,
        other: "Entrando no último ponto da ordem de trabalhos:\n[OUTROS ASSUNTOS E DELIBERAÇÕES]"
            .to_owned(),
    }
}

/// Each non-blank line of `text` as a paragraph.
fn paragraphs(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(p)
        .collect()
}

/// Keeps text safe inside a CSS string.
fn css_string(value: &str) -> String {
    value
        .chars()
        .filter(|c| !matches!(c, '"' | '\\' | '\n' | '\r' | '<' | '>'))
        .collect()
}

/// The complete ata as a standalone HTML page that opens in Word and prints on A4 (inline
/// styles, no scripts). `texts` are the paragraphs to print, as generated or as rewritten.
pub fn ata_document(
    input: &AtaInput,
    finance: &AtaFinance,
    texts: &AtaTexts,
    generated_on: NaiveDate,
) -> String {
    let year = input.year;
    let next_year = year + 1;
    let meeting_short = input
        .meeting_date
        .map_or_else(|| "[DATA DA ASSEMBLEIA]".to_owned(), date);
    let condominium = or_placeholder(&input.condominium, "[NOME DO CONDOMÍNIO]");
    let address = or_placeholder(&input.address, "[MORADA DO CONDOMÍNIO]");
    let administrator = or_placeholder(&input.administrator, "[NOME DO ADMINISTRADOR]");
    let year_end = date(NaiveDate::from_ymd_opt(year, 12, 31).expect("valid year"));
    let header = format!("{condominium} - Assembleia ordinária de condóminos de {meeting_short}");
    let next = &finance.next;
    let share = plan(next.expenses(), next.fund, finance.quotas.len() as i64);

    let mut body = String::new();
    body.push_str("<h1>Ata [N.º DA ATA]</h1>\n");
    body.push_str(&format!(
        "<h2>{}</h2>\n",
        escape_html(&format!("{condominium}, {address}"))
    ));
    body.push_str(&format!(
        "<h2>{}</h2>\n",
        escape_html(&format!(
            "Ata da Assembleia Geral Ordinária de {meeting_short}"
        ))
    ));
    body.push_str(&paragraphs(&texts.opening));
    body.push_str(&format!(
        "<ol>\n<li>Apresentação, discussão e aprovação das contas até {year}.</li>\n\
         <li>Nomeação da Administração para o ano de {next_year}.</li>\n\
         <li>Apresentação, discussão e aprovação do Orçamento para o ano {next_year}.</li>\n\
         <li>Outros assuntos do interesse do condomínio.</li>\n</ol>\n"
    ));
    for text in [
        &texts.presidency,
        &texts.quorum,
        &texts.accounts,
        &texts.administration,
        &texts.budget,
        &texts.other,
    ] {
        body.push_str(&paragraphs(text));
    }
    body.push_str(&p(
        "Nada mais havendo a tratar, encerraram-se os trabalhos, lavrando-se a presente ata, \
         que após lida e aprovada, vai ser rubricada e assinada por mim, na qualidade de \
         presidente da mesa desta assembleia, e por todos os condóminos presentes e/ou \
         representados.",
    ));
    body.push_str(
        "<p>Ficarão anexos a esta ata, dela fazendo parte integrante, os seguintes documentos:</p>\n",
    );
    body.push_str(&format!(
        "<p>Documento 1 - Lista de presenças<br>Documento 2 - Análise Orçamental {year}<br>\
         Documento 3 - Valores em débito a {year_end}<br>Documento 4 - Orçamento para {next_year}<br>\
         Documento 5 - Mapa de quotas {next_year}</p>\n"
    ));
    body.push_str(&format!(
        "<p><br>O Presidente da Mesa,<br><br>_______________________________<br>{}</p>\n",
        escape_html(&administrator)
    ));

    // Document 1: attendance.
    body.push_str("<h2 style=\"page-break-before:always\">Registo de presenças</h2>\n");
    let attendance: Vec<Vec<String>> = if input.attendance.trim().is_empty() {
        finance
            .quotas
            .iter()
            .map(|q| {
                vec![
                    q.unit.clone(),
                    q.owner.clone(),
                    permilage(finance.quotas.len()),
                    String::new(),
                ]
            })
            .collect()
    } else {
        input
            .attendance
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                let (unit, owner) = l.split_once(" - ").unwrap_or((l, ""));
                vec![
                    unit.trim().to_owned(),
                    owner.trim().to_owned(),
                    permilage(finance.quotas.len()),
                    String::new(),
                ]
            })
            .collect()
    };
    body.push_str(&html_table(
        &["Fração", "Condómino", "Permilagem", "Assinatura"],
        &attendance,
        None,
    ));

    // Document 2: the budget against what was spent.
    body.push_str(&format!(
        "<h2 style=\"page-break-before:always\">Análise orçamental {year}</h2>\n"
    ));
    let mut rows: Vec<Vec<String>> = finance
        .spend
        .iter()
        .map(|r| {
            vec![
                r.label.clone(),
                money(r.budgeted),
                money(r.executed),
                money(r.budgeted - r.executed),
            ]
        })
        .collect();
    if rows.is_empty() {
        rows.push(vec!["Sem despesas".into(), money(0), money(0), money(0)]);
    }
    body.push_str(&html_table(
        &["Despesas", "Orçamentado", "Executado", "Desvio"],
        &rows,
        Some(vec![
            "Total".into(),
            money(finance.budgeted),
            money(finance.executed),
            money(finance.surplus()),
        ]),
    ));
    body.push_str(&p("Desvio = orçamentado - executado."));

    // Document 3: debts.
    body.push_str(&format!(
        "<h2 style=\"page-break-before:always\">Valores em débito a {year_end}</h2>\n"
    ));
    let rows: Vec<Vec<String>> = finance
        .debts
        .iter()
        .map(|d| {
            vec![
                d.unit.clone(),
                d.owner.clone(),
                money(d.opening),
                money(d.expected),
                money(d.received),
                money(d.closing),
            ]
        })
        .collect();
    let sum = |f: fn(&DebtRow) -> i64| money(finance.debts.iter().map(f).sum());
    body.push_str(&html_table(
        &[
            "Fração",
            "Entidade",
            "Saldo inicial",
            "Previsto",
            "Recebido",
            "Saldo final",
        ],
        &rows,
        Some(vec![
            String::new(),
            "Total".into(),
            sum(|d| d.opening),
            sum(|d| d.expected),
            sum(|d| d.received),
            sum(|d| d.closing),
        ]),
    ));
    body.push_str(&p(
        "Saldos negativos são valores em dívida; positivos, pagamentos adiantados.",
    ));

    // Document 4: the budget.
    body.push_str(&format!(
        "<h2 style=\"page-break-before:always\">Orçamento {next_year}</h2>\n"
    ));
    if next.lines.is_empty() {
        body.push_str(&p("[ORÇAMENTO A PREENCHER]"));
    } else {
        let rows: Vec<Vec<String>> = next
            .lines
            .iter()
            .map(|l| vec![l.label.clone(), money(l.amount)])
            .collect();
        body.push_str(&html_table(
            &["Rubricas orçamentadas", "Valor"],
            &rows,
            Some(vec!["Total das despesas".into(), money(share.expenses)]),
        ));
        body.push_str("<h3>Quotas a cobrar</h3>\n");
        body.push_str(&html_table(
            &["Orçamento", "Fundo de reserva", "Total"],
            &[vec![
                money(share.total - next.fund),
                money(next.fund),
                money(share.total),
            ]],
            None,
        ));
    }

    // Document 5: the quota map.
    body.push_str(&format!(
        "<h2 style=\"page-break-before:always\">Mapa de quotas {next_year}</h2>\n"
    ));
    let permil = permilage(finance.quotas.len());
    let rows: Vec<Vec<String>> = finance
        .quotas
        .iter()
        .map(|q| {
            vec![
                q.unit.clone(),
                q.owner.clone(),
                permil.clone(),
                money(q.budget),
                money(q.fund),
                money(q.total),
                money(q.instalment),
            ]
        })
        .collect();
    let total = |f: fn(&QuotaRow) -> i64| money(finance.quotas.iter().map(f).sum());
    let instalment_header = format!("Prestação (1/{})", finance.instalments);
    body.push_str(&html_table(
        &[
            "Fração",
            "Condómino",
            "Permilagem",
            "Orçamento",
            "Fundo de reserva",
            "Total anual",
            &instalment_header,
        ],
        &rows,
        Some(vec![
            String::new(),
            "Total".into(),
            "1000".into(),
            total(|q| q.budget),
            total(|q| q.fund),
            total(|q| q.total),
            total(|q| q.instalment),
        ]),
    ));

    format!(
        "<!DOCTYPE html>\n<html lang=\"pt-PT\">\n<head>\n<meta charset=\"utf-8\">\n\
         <title>{title}</title>\n\
         <style>body{{font-family:Calibri,Arial,sans-serif;color:#1f2933;max-width:820px;margin:2rem auto;padding:0 1rem;line-height:1.5}}\
         h1,h2{{text-align:center;font-style:italic}}h1{{font-size:1.5rem}}h2{{font-size:1.15rem}}\
         p{{text-align:justify}}td,th{{font-size:.9rem}}\
         .meta{{color:#52606d;font-size:.85rem}}\
         @page{{size:A4;margin:2.2cm;@top-right{{content:\"{running}\";font-size:9pt;color:#52606d}}}}\
         @media print{{body{{max-width:none;margin:0;padding:0}}.draft-note{{display:none}}\
         thead{{display:table-header-group}}tr{{page-break-inside:avoid}}}}</style>\n</head>\n<body>\n\
         <p class=\"meta\" style=\"text-align:right\">{header}</p>\n{body}\
         <p class=\"meta draft-note\">Gerada em {generated} a partir dos dados da aplicação. \
         Reveja o texto e preencha os campos entre [parênteses retos] antes de assinar.</p>\n\
         </body>\n</html>\n",
        title = escape_html(&format!("Ata - {condominium} - {meeting_short}")),
        header = escape_html(&header),
        running = escape_html(&css_string(&header)),
        generated = date(generated_on),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::templates::unfilled_placeholders;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn tx(id: i64, day: NaiveDate, amount: i64, balance: i64) -> BankTransaction {
        BankTransaction {
            id,
            date: day,
            value_date: day,
            description: format!("mov {id}"),
            amount,
            balance,
            provider_name: None,
            account: None,
            shares: Vec::new(),
        }
    }

    fn charge(id: i64, owner: i64, unit: i64, due: NaiveDate, amount: i64) -> Charge {
        Charge {
            id,
            owner_id: owner,
            unit_id: unit,
            name: format!("Dono {owner}"),
            unit_label: format!("U{unit}"),
            description: "Quota".into(),
            due_date: due,
            amount,
        }
    }

    fn line(label: &str, provider: Option<&str>, amount: i64) -> AtaBudgetLine {
        AtaBudgetLine {
            label: label.into(),
            provider_name: provider.map(Into::into),
            amount,
        }
    }

    fn units(n: usize) -> Vec<AtaUnit> {
        (1..=n)
            .map(|i| AtaUnit {
                label: format!("U{i}"),
                owner: format!("Dono {i}"),
            })
            .collect()
    }

    #[test]
    fn spending_is_matched_by_provider_and_the_rest_is_unexpected() {
        let mut clean = tx(1, d(2024, 3, 1), -90_876, 0);
        clean.provider_name = Some("Limpezas".into());
        let mut extra = tx(2, d(2024, 4, 1), -10_000, 0);
        extra.provider_name = Some("Serralheiro".into());
        let loose = tx(3, d(2024, 5, 1), -5_000, 0);
        let outside = tx(4, d(2023, 12, 31), -99_999, 0); // another year
        let budget = AtaBudget {
            lines: vec![
                line("Serviço de limpeza", Some("Limpezas"), 108_000),
                line("Beneficiações gerais", None, 32_000),
            ],
            fund: 0,
        };
        let f = ata_finance(
            &[clean, extra, loose, outside],
            &[],
            &budget,
            &AtaBudget::default(),
            &units(2),
            2024,
            4,
        );
        assert_eq!(f.budgeted, 140_000);
        assert_eq!(f.executed, 105_876);
        assert_eq!(f.surplus(), 34_124);
        let labels: Vec<_> = f.spend.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Serviço de limpeza (Limpezas)",
                "Beneficiações gerais",
                "Serralheiro",
                UNEXPECTED
            ]
        );
        assert_eq!(f.spend[0].executed, 90_876);
        assert_eq!(f.spend[1].executed, 0);
        assert_eq!(f.spend[3].executed, 5_000);
    }

    #[test]
    fn two_lines_of_one_provider_count_its_spending_once() {
        let mut paid = tx(1, d(2024, 3, 1), -1_000, 0);
        paid.provider_name = Some("Limpezas".into());
        let budget = AtaBudget {
            lines: vec![
                line("Limpeza", Some("Limpezas"), 1_000),
                line("Limpeza extra", Some("Limpezas"), 500),
            ],
            fund: 0,
        };
        let f = ata_finance(&[paid], &[], &budget, &AtaBudget::default(), &[], 2024, 4);
        assert_eq!(f.spend.iter().map(|r| r.executed).sum::<i64>(), 1_000);
        assert_eq!(f.executed, 1_000);
    }

    #[test]
    fn debts_follow_opening_expected_received_closing() {
        // Unit 1 owed 100 at the start, was charged 235,36 and paid 210; unit 2 paid ahead.
        let charges = vec![
            charge(1, 1, 1, d(2023, 6, 1), 10_000),
            charge(2, 1, 1, d(2024, 3, 1), 23_536),
            charge(3, 2, 2, d(2024, 3, 1), 23_536),
        ];
        let mut pay_late = tx(1, d(2024, 5, 1), 21_000, 0);
        pay_late.account = Some((1, 1));
        let mut ahead = tx(2, d(2023, 12, 1), 30_000, 0);
        ahead.account = Some((2, 2));
        let mut after = tx(3, d(2025, 1, 5), 99_999, 0); // after year end: ignored
        after.account = Some((1, 1));
        let f = ata_finance(
            &[pay_late, ahead, after],
            &charges,
            &AtaBudget::default(),
            &AtaBudget::default(),
            &units(2),
            2024,
            4,
        );
        let one = &f.debts[0];
        assert_eq!(
            (one.opening, one.expected, one.received, one.closing),
            (-10_000, 23_536, 21_000, -12_536)
        );
        let two = &f.debts[1];
        assert_eq!(
            (two.opening, two.expected, two.received, two.closing),
            (30_000, 23_536, 0, 6_464)
        );
        // Credit of one account never offsets the debt of another.
        assert_eq!(f.owed, 12_536);
    }

    #[test]
    fn bank_balance_is_the_last_movement_of_the_year() {
        let f = ata_finance(
            &[
                tx(1, d(2024, 12, 20), 100, 492_961),
                tx(2, d(2025, 1, 2), 100, 999),
            ],
            &[],
            &AtaBudget::default(),
            &AtaBudget::default(),
            &[],
            2024,
            4,
        );
        assert_eq!(f.bank_balance, Some(492_961));
        assert_eq!(f.bank_date, Some(d(2024, 12, 20)));
    }

    #[test]
    fn quota_map_splits_the_next_budget_equally() {
        // The 2025 budget of the sample ata: 2 139,60 + 214,00 over ten units.
        let next = AtaBudget {
            lines: vec![line("Tudo", None, 213_960)],
            fund: 21_400,
        };
        let f = ata_finance(&[], &[], &AtaBudget::default(), &next, &units(10), 2024, 4);
        assert_eq!(f.quotas.len(), 10);
        let q = &f.quotas[0];
        assert_eq!((q.budget, q.fund, q.total), (21_396, 2_140, 23_536));
        assert_eq!(q.instalment, 5_884);
        assert_eq!(f.quotas.iter().map(|q| q.total).sum::<i64>(), 235_360);
    }

    fn doc(input: &AtaInput, finance: &AtaFinance) -> String {
        ata_document(input, finance, &ata_texts(input, finance), d(2025, 3, 1))
    }

    fn sample() -> (AtaInput, AtaFinance) {
        let input = AtaInput {
            year: 2024,
            condominium: "Edifício da Rua A, n.º 1".into(),
            address: "Rua A, n.º 1".into(),
            nipc: "123456789".into(),
            administrator: "Nuno <Enes>".into(),
            administrator_nif: "217368913".into(),
            cosigner: "Vítor".into(),
            cosigner_nif: "100413730".into(),
            meeting_date: Some(d(2025, 3, 8)),
            meeting_time: "11:00".into(),
            location: "por videoconferência".into(),
            quorum: "80%".into(),
            ..AtaInput::default()
        };
        let next = AtaBudget {
            lines: vec![line("Limpeza", None, 108_000)],
            fund: 21_400,
        };
        let finance = ata_finance(
            &[],
            &[],
            &AtaBudget {
                lines: vec![line("Limpeza", None, 108_000)],
                fund: 0,
            },
            &next,
            &units(3),
            2024,
            4,
        );
        (input, finance)
    }

    #[test]
    fn the_document_uses_one_date_everywhere_and_escapes_text() {
        let (input, finance) = sample();
        let html = doc(&input, &finance);
        assert!(html.contains("No dia 8 de março de 2025, pelas 11:00"));
        assert!(html.contains("Ata da Assembleia Geral Ordinária de 08/03/2025"));
        assert!(html.contains("Assembleia ordinária de condóminos de 08/03/2025"));
        assert!(html.contains("Nuno &lt;Enes&gt;"));
        assert!(!html.contains("Nuno <Enes>"));
        for heading in [
            "Registo de presenças",
            "Análise orçamental 2024",
            "Valores em débito a 31/12/2024",
            "Orçamento 2025",
            "Mapa de quotas 2025",
        ] {
            assert!(html.contains(heading), "missing {heading}");
        }
    }

    #[test]
    fn what_is_missing_is_left_as_placeholders() {
        let (mut input, finance) = sample();
        input.meeting_date = None;
        input.cosigner.clear();
        let html = doc(&input, &finance);
        let missing = unfilled_placeholders(&html);
        assert!(missing.contains(&"[DATA DA ASSEMBLEIA]".to_owned()));
        assert!(missing.contains(&"[NOME DO CONDÓMINO COSSIGNATÁRIO]".to_owned()));
        assert!(missing.contains(&"[APROVADAS POR UNANIMIDADE]".to_owned()));
    }

    #[test]
    fn a_missing_budget_is_flagged_not_invented() {
        let (input, mut finance) = sample();
        finance.next = AtaBudget::default();
        let html = doc(&input, &finance);
        assert!(html.contains("[ORÇAMENTO A PREENCHER]"));
    }

    #[test]
    fn rewritten_paragraphs_are_printed_escaped_and_still_checked_for_placeholders() {
        let (input, finance) = sample();
        let mut texts = ata_texts(&input, &finance);
        texts.other = "Foi decidido <pintar> a entrada.\n\nSegundo [ASSUNTO PENDENTE].".into();
        let html = ata_document(&input, &finance, &texts, d(2025, 3, 1));
        assert!(html.contains("<p>Foi decidido &lt;pintar&gt; a entrada.</p>"));
        assert!(!html.contains("[OUTROS ASSUNTOS E DELIBERAÇÕES]"));
        assert!(unfilled_placeholders(&html).contains(&"[ASSUNTO PENDENTE]".to_owned()));
    }

    #[test]
    fn generated_texts_are_what_the_document_prints_by_default() {
        let (input, finance) = sample();
        let texts = ata_texts(&input, &finance);
        assert_eq!(TEXT_KEYS.len(), texts.as_array().len());
        let html = doc(&input, &finance);
        for text in texts.as_array() {
            for line in text.lines().filter(|l| !l.trim().is_empty()) {
                assert!(html.contains(&escape_html(line.trim())), "missing {line}");
            }
        }
        let again = AtaTexts::from_array(texts.as_array().map(str::to_owned));
        assert_eq!(again, texts);
    }

    #[test]
    fn the_page_prints_on_a4_without_the_draft_note() {
        let (input, finance) = sample();
        let html = doc(&input, &finance);
        assert!(html.contains("@page{size:A4"));
        assert!(html.contains("@top-right{content:\"Edifício da Rua A, n.º 1 - Assembleia"));
        assert!(html.contains(".draft-note{display:none}"));
        assert!(html.contains("class=\"meta draft-note\""));
    }
}
