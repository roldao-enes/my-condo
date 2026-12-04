# Business rules: Meu Condomínio

This document lists every rule the app enforces when it manages a condominium. It is written for
two readers: people who want to know how the app behaves, and AI agents that need to change it
without breaking a rule.

**How to read it**

- Rules have stable IDs such as `RES-3`. Quote the ID in code comments, tests, commits and reviews.
- "Must" and "never" are enforced by the code or the database. "Should" is a convention.
- Each section ends with **Where it lives**, which points at the code that enforces the rules.
- If this file and the code disagree, the code wins. Then fix this file.
- User-facing text is in Portuguese (pt-PT). Names in `code font` are the real identifiers.

---

## 0. The big picture

One administrator runs one condominium, on one computer, with no server. All data is in one SQLite
file. The app covers these jobs:

1. **Residency**: which units exist, who owns them and who lives in them.
2. **Finances**: import the bank statement, link expenses to providers, bill owners, see how much of their quotas each has paid.
3. **Budget**: plan the year's costs and split them equally between owners as quotas.
4. **Announcements**: email the owners, with a retrying queue.
5. **Notes**: the administrator's post-its and task backlog (section 6b).

Everything is audited, nothing is deleted without a trace, and every change is all-or-nothing.

### Glossary

| Term | Portuguese in the UI | Meaning |
|---|---|---|
| Unit | Fração | One apartment or space. Has a unique label and a floor. |
| Person | Pessoa | Anyone known to the app. Can be an owner, a resident, both, or neither. |
| Owner | Proprietário | The condominium member for a unit. Charges, payments and announcements concern them. |
| Resident | Residente | Who lives in the unit, often a tenant. **Informational only.** |
| Relationship (occupancy) | Relação | A dated link between a person, a unit and a role (owner or resident). |
| Movement (transaction) | Movimento | One line of the bank statement. Positive = income, negative = expense. |
| Charge / quota | Quota | An amount an owner owes for a unit, with a due date. |
| Credit | Crédito | An income linked to an owner's account. It covers that account's quotas, oldest first. |
| Statement name | Nome no extrato | A name in the bank statement saved on a provider (expenses) or on an owner's account (income), so imports link movements automatically. |
| Provider | Fornecedor | A company that serves the condominium (electricity, water, ...). |
| Budget | Orçamento | The planned costs and fund for one year. |
| Fund | Fundo | The monetary reserve the budget tops up each year. |
| Announcement | Comunicado | An email message to owners. |
| Account | Conta | The pair *(owner, unit)*. Debt is tracked per account. |

### Rules that apply everywhere

| ID | Rule |
|---|---|
| **GEN-1** | **Money is whole euro cents** (`i64`). Never floating point. Display format is pt-PT: `1.234,56 €`. |
| **GEN-2** | **Dates are calendar dates** (`YYYY-MM-DD`) with no time zone. "Today" is the date in **Europe/Lisbon**. Times of events (created, sent) are stored in UTC. |
| **GEN-3** | **One action = one transaction.** Every change commits together with its audit row, or neither happens. |
| **GEN-4** | **Everything is audited.** Each change writes a row to `audit_events` (who, what, which record, details) and a line to the append-only JSON Lines audit log file. Failing to write the log file never blocks the action. |
| **GEN-5** | **History is kept.** People, units and relationships are never deleted. Ending a relationship only sets an end date. The database blocks deleting anything that other records point to. |
| **GEN-6** | **Text is trimmed and length-checked** in characters, not bytes. Limits are listed per entity below. |
| **GEN-7** | **Sorting uses Portuguese collation** (accents and case are handled the way a Portuguese reader expects). |
| **GEN-8** | **Only logged-in administrators use the app.** There is no public registration and no other role. All administrators can do everything. |

**Where it lives:** `condo-core/src/locale.rs`, `condo-db/src/lib.rs` (`write_tx`), `condo-db/src/audit_events.rs`, `condo-app/src/audit.rs`, `condo-db/migrations/`.

---

## 1. Access

| ID | Rule |
|---|---|
| **ACC-1** | On first run, while **no administrator exists**, the app shows a setup screen that creates the first one. Once one exists, setup is refused ("A aplicação já está configurada."). The check and the insert are one transaction, so two setups can never both succeed. |
| **ACC-2** | An administrator needs a name (1 to 160 characters), a valid email and a password of **12 to 256 characters**. |
| **ACC-3** | Emails are stored trimmed and lowercase. Login ignores case and surrounding spaces. Two administrators cannot share an email. |
| **ACC-4** | Passwords are stored only as **Argon2id** hashes. |
| **ACC-5** | A failed login says only "Email ou palavra-passe incorretos." It never reveals whether the email exists. An unknown email takes as long as a wrong password. |
| **ACC-6** | **Login throttle:** at most **10 attempts per minute per email** and **30 per minute in total**. Over the limit, the app says how many seconds to wait. A successful login clears that email's count. |
| **ACC-7** | Logins (good, bad, throttled) and logouts are audited. |

**Not built yet:** change password and add another administrator (the README lists both as missing). A developer helper, `reset_admin_password`, exists in `condo-db/examples/`.

**Where it lives:** `condo-db/src/auth.rs`, `condo-app/src/session.rs`, `condo-core/src/throttle.rs`.

---

## 2. Residency: units, people and relationships

### 2.1 Units

| ID | Rule |
|---|---|
| **RES-1** | A unit has a **label** (1 to 80 characters) and a **floor** (1 to 40 characters). Both are required. |
| **RES-2** | Unit labels are **unique**. |

### 2.2 People

| ID | Rule |
|---|---|
| **RES-3** | A person has a name (required, up to 160 characters), and an optional email (up to 254, valid shape) and phone (up to 40). |
| **RES-4** | A person is not "an owner" or "a resident" for life. The role belongs to the **relationship**. The same person can own one unit and live in another, or be both owner and resident of the same unit (recorded as two relationships). |
| **RES-5** | Correcting a person's name or contacts changes it **everywhere** that person appears. |
| **RES-6** | A new person can be created while placing them in a unit, or an existing person can be picked. |

### 2.3 Relationships

A relationship = *person + unit + role (`owner` or `resident`) + start date + optional end date*. No end date means "ongoing".

| ID | Rule |
|---|---|
| **RES-7** | A unit has **at most one active owner** and **at most one active resident** at a time. A relationship is *active* when it has no end date. |
| **RES-8** | An end date can never be before the start date. Dates must be real calendar dates. |
| **RES-9** | A start date **cannot be in the future**. |
| **RES-10** | **Setting an owner is refused while the unit already has one** ("A fração já tem proprietário. Registe primeiro a saída do atual."). The only way to change owner is *Replace owner* (RES-13). |
| **RES-11** | **Setting a resident replaces the current one.** The previous resident's stay ends on the new resident's start date. The new start date cannot be earlier than the current resident's start date, and the same person cannot replace themselves. |
| **RES-12** | **Ending a residency** needs an end date that is on or after the start and **not in the future**. A relationship that already ended cannot be ended again. |
| **RES-13** | **Replacing the owner** (a sale) is one step: the current owner leaves on the change date and the new owner starts the same day. The change date must be on or after the current owner's start date and **not in the future**. The new owner must be a different person. |
| **RES-14** | **An owner can never just "leave".** Ending an ownership on its own is refused ("Um proprietário só sai quando é indicado o seguinte."). A unit that has had an owner always has one. |
| **RES-15** | **Old charges stay with the owner they were issued to.** A new owner never inherits an earlier owner's debt. (See FIN-14.) |
| **RES-16** | The database enforces RES-7 with triggers, not a unique index, so a database upgraded from an older version that held several active owners (co-owners) or residents keeps them. Only new rows are checked. |

### 2.4 Demo data

| ID | Rule |
|---|---|
| **RES-17** | The demo loader adds 6 fictional units, 5 owners and 2 residents. It **refuses to run unless the database has no units and no people**, and then changes nothing. It creates no account and no password. |

**Where it lives:** `condo-db/src/residency.rs`, `condo-core/src/occupancy.rs`, `condo-db/src/demo.rs`, `condo-db/migrations/0003_owner_and_resident.sql`.

---

## 3. Finances

### 3.1 Importing the bank statement

| ID | Rule |
|---|---|
| **FIN-1** | **Accepted files:** text files (tab, `;` or `,` separated), up to **2 MB** and **1 to 10,000 rows**. Binary Excel files (`.xls`/`.xlsx`) are refused with a message to export as CSV/TSV. Files are read as UTF-8, or ISO-8859-1 if that fails. |
| **FIN-2** | **Exactly 5 columns** per row: *date, value date, description, amount, balance*. The separator is the first of tab, `;`, `,` that gives 5 columns on every row. |
| **FIN-3** | A header row is optional, but if the first row does not start with a date, its first cell must be a known header label (`Data`, `Date`, `Booking date`, `Data mov.`). Bank exports with a summary block before a `DATA MOV.` header are cleaned automatically. |
| **FIN-4** | **Dates** are `YYYY-MM-DD` or `dd/mm/yyyy` and must exist on the calendar. |
| **FIN-5** | **Amounts** accept Portuguese format (`1.234,56`, `-7,50`, `€ 12`, `3.5`), at most 2 decimals, and an absolute value of at most **20,000,000.00 €**. **An amount of zero is refused.** Negative = expense, positive = income. |
| **FIN-6** | A description is 1 to 500 characters. |
| **FIN-7** | **The whole file is checked before anything is saved.** One bad row rejects the file, and the message names the row ("Movimento 7: ..."). |
| **FIN-8** | **Duplicates are skipped safely.** Each row gets a fingerprint (SHA-256 of date, value date, description, amount, balance, plus its occurrence number inside the file). A row already in the database is skipped. So overlapping statements and re-imports are harmless, while two genuinely identical rows in one file are both kept. |
| **FIN-9** | Statements may be oldest-first or newest-first. The app detects the order and normalises it. |
| **FIN-10** | The import reports how many rows were **imported** and how many were **skipped**, and is audited. |
| **FIN-11** | Each imported movement is checked against the saved statement names (section 3.2) and linked on the spot if exactly one name clearly fits: an expense is linked to the name's provider, and income is identified with the name's owner and unit and applied to their quotas (PAY-5). |

### 3.2 Linking movements: providers, owners and statement names

There are only two kinds of link. An **expense** (negative movement) is linked to the **provider** it was paid to (section 4); an **income** is linked to the **owner and unit** it came from (section 3.4). Nothing else classifies a movement. **An expense with no provider is an unexpected expense** (*imprevista*): there is no recurring/extraordinary distinction and no tags.

A **statement name** is a name in the bank statement that stands for one provider or for one owner's account, so that future (and pending) movements are linked automatically.

| ID | Rule |
|---|---|
| **NAM-1** | A statement name has a **pattern**, a match type (`exact` or `contains`) and **exactly one target**: a provider, or an owner **and** unit. |
| **NAM-2** | **A provider's name matches expenses only; an owner's name matches income only.** A name never matches a movement of the wrong sign. |
| **NAM-3** | An owner's name must name an owner and a unit, and that person must be (or have been) the owner of that unit. A provider's name must name an existing provider. |
| **NAM-4** | **Normalisation:** before saving or comparing, text is uppercased, accents are removed, and every run of non-letters/digits becomes one space. `"TRF.P/ Mária  Silva"` becomes `"TRF P MARIA SILVA"`. So matching ignores case, accents and punctuation. |
| **NAM-5** | A pattern must have **at least 3 characters** after normalisation. |
| **NAM-6** | **Exact** matches when the whole normalised description equals the pattern. **Contains** matches when the pattern appears as whole words inside the description (`MARINA` does not match `MARINAS`). Changing reference numbers inside the description is fine for *contains*. |
| **NAM-7** | **Picking the winner** when several names match: exact beats contains; then the longer pattern wins. The movement is **left unlinked** instead of guessing when (a) the top two names tie on type and length, or (b) the winning *contains* name does not cover all other matching names (they point at different things). |
| **NAM-8** | A pattern with a match type belongs to **one provider** and to **one account**. Saving a name that already exists **moves** it to the new target instead of failing; the provider screen refuses to take a name from another provider. |
| **NAM-9** | **Saving a name re-runs linking on pending movements only**: expenses with no provider, and income not yet tied to an owner. **What a person linked, identified or split by hand is never overwritten.** The audit row records how many were linked. |
| **NAM-10** | **Deleting a name** keeps every link it made. Names are managed on the provider screen and in the *Nomes* list of Finanças, where they can be removed; owner names are created by "remember the payer". |
| **NAM-11** | In storage, names live in `link_names`. The legacy tag table, and the tag and category columns of movements, were removed in schema 10: provider and owner-payment tags were converted into names, and expense tags that named no provider were dropped (their movements stay as they were, unlinked). |

**Linking by hand:**

| ID | Rule |
|---|---|
| **FIN-12** | Only **expenses** can be linked to a provider. The choices are one of the providers, or none (an unexpected expense). The provider must exist. |
| **FIN-13** | With **"remember"** on, linking to a provider also saves the movement's exact bank description as an *exact* name of that provider, so future imports link it automatically. |

### 3.3 Charges (quotas)

| ID | Rule |
|---|---|
| **FIN-14** | A charge belongs to an **account**: an owner **and** a unit. **The person must be, or have been, the owner of that unit.** Residents are never billed. |
| **FIN-15** | A charge needs a description (1 to 200 characters), a due date and an amount **greater than zero**. |
| **FIN-16** | Charges are **never edited or deleted** in the app (the only exception is correcting an opening balance, FIN-20). A charge stays with the owner it was issued to, even after the unit is sold. |
| **FIN-17** | Charges can be created one by one, or in bulk by issuing the yearly budget (section 5). |
| **FIN-18** | **Opening balance (saldo transitado).** What an owner owed, or was owed, when the app took over the condominium (year 0 is **2026**, so the balance is that of 2025 and earlier) is recorded per account as **one charge** flagged `opening`, described "Saldo transitado de anos anteriores" and due **2025-12-31**. Same account rules as FIN-14. In the UI the administrator picks **Dívida** (owes), **Crédito** (an owner who paid ahead) or **Regularizado** (nothing carried over, FIN-20). Dívida and Crédito need a positive amount, Regularizado takes none (a zero typed under Dívida or Crédito counts as Regularizado); at most **20,000,000.00 €**. Stored as a positive amount, flagged `opening` and, for a credit, `credit`. |
| **FIN-19** | **A debt is an ordinary quota**: income covers it, it is overdue from the start, and it is covered first because it is the oldest. **A credit is not a quota** (it is left out of BAL-3 counts and totals charged); it simply adds to what covers that account's quotas, so it **offsets that account's debt only**: account outstanding and overdue are net of it, overdue never below zero, and an account in credit shows a negative outstanding. |
| **FIN-20** | **There is at most one opening balance per account.** Setting it again **corrects it** (the one exception to FIN-16) and may turn a debt into a credit or back. **Regularizado (a zero balance) is allowed and means nothing is carried over**: it removes the account's opening charge (the second exception to FIN-16), or does nothing if there is none, so the account starts clean. The actions are audited (`finance.opening_balance_set`, `finance.opening_balance_changed`, `finance.opening_balance_cleared`). It is entered by hand from *Finanças > Saldo transitado*. It does **not create a year** in the year list (REP-7), and stays in every year's list until settled. |

### 3.4 Identifying income

An income is linked to the **owner and unit** it came from. In the usual case one transfer has one payer and is linked to **one account**; the rarer case of one transfer that pays for several units is a **split** (PAY-6 to PAY-10). Nothing is allocated to a particular quota: what an account has paid is the sum of the income linked to it, and it covers the account's quotas **oldest due date first** (section 3.5).

| ID | Rule |
|---|---|
| **PAY-1** | **Identify** an income movement by setting its owner and unit, or clear it. Only income can be identified, and the person must be a current or past owner of that unit. With "remember" on, the bank description is saved as an exact name of that owner and unit (NAM-1). |
| **PAY-2** | **By default an income belongs to one account.** Identifying it again moves what it covers to the new account, and replaces a split if it had one (PAY-8). |
| **PAY-3** | **Only identified income counts**, linked to one account or split between several. Income with no owner is not treated as a payment, however large; the *Movimentos* list can be filtered to show it. |
| **PAY-4** | **Income can arrive before the quotas.** It simply covers them when they exist: a credit is used by quotas issued later, and an account that has paid more than was charged shows a negative outstanding (a credit). Another account's quotas are never covered with it. |
| **PAY-5** | **"Remember the payer"** saves the bank name as an owner's name so future imports identify the payer (NAM-9); the income is then linked on its own, and so counts towards the quotas. This is never done for a split (PAY-9). |
| **PAY-6** | **Split (the exception).** One income can be divided between **several accounts**, each with the amount it paid, when one transfer pays for more than one unit. It is done by hand, from *Identificar pagador* > *Dividir entre várias frações*; the usual dialog does not change and the split is only offered as a quiet extra. Only income can be split. |
| **PAY-7** | **The parts must be exact.** A split has **at least two** parts for **different accounts** (owner and unit), each **greater than zero**, and they add up to **exactly** the transfer: nothing is left unidentified and no cents drift, so a partial split is refused. Each part follows the same account rule as PAY-1 (the person is, or was, the owner of that unit); the parts may belong to different owners. |
| **PAY-8** | **One way at a time.** A movement is linked to one account **or** split, never both. Splitting replaces a single link, and identifying it again (one account, or none) removes the split. Splitting again **replaces** the parts. Each change is audited (`finance.income_split`, and `finance.owner_identified` records that a split was replaced). |
| **PAY-9** | **A split is never remembered or automatic.** It does not save the bank name (PAY-5), and saved names never relink a split movement (NAM-9). A later transfer from the same payer is split by hand again. |
| **PAY-10** | **Each part pays only its own account.** A part covers that account's quotas oldest first and nothing else (PAY-4). A part larger than its unit owes is that unit's credit; it is not moved to another unit. The balances, the reports and the *Saldos por proprietário* table see each part as income of its own account. |
| **PAY-11** | **Helping the person split.** The dialog starts from the current parts, or, for a payer who owns several units, proposes their oldest outstanding quotas first (each unit capped at what it owes, ignoring this movement); a new line proposes what is still to share out. The dialog says what is left (*Falta atribuir*), what is over (*Excede*) or *Soma certa*, and a saved split lists the units in the movement (for example `Maria Silva · 1.º Esq. + 2.º Dto.`). |

### 3.5 Balances and debt

| ID | Rule |
|---|---|
| **BAL-1** | An account's **credit** is the sum of the income linked to it (the parts of split income included, PAY-10), plus any opening credit. It covers the account's quotas **oldest due date first** (ties by creation order). For each charge: `paid` = what covered it, `outstanding` = `amount − paid`. Nothing is stored per quota: it is recomputed from the income and the charges. |
| **BAL-2** | A charge is **overdue** when its due date is **strictly before today**. A charge due today is not overdue yet. Its overdue amount equals its outstanding amount, otherwise 0. Because the oldest quotas are covered first, income pays off overdue debt before anything else. |
| **BAL-3** | Debt is summed **per account** (owner + unit). The account shows: number of quotas, quotas paid **in full**, total charged (any year), paid, outstanding (negative when credit exceeds what was charged) and overdue. A **partly paid quota does not count as paid**. |
| **BAL-4** | **Progress** = paid ÷ charged, between 0 and 100%. It is *not applicable* if nothing was ever charged. |

### 3.6 Reports

| ID | Rule |
|---|---|
| **REP-1** | The **financial summary** (also copyable to the clipboard for Word) uses movements up to *as-of* date and **all** registered charges, including future ones. It has four tables: *Resumo financeiro*, *Despesas por fornecedor*, *Despesas por nome*, *Saldos por proprietário*. |
| **REP-2** | The **summary figures** are: last statement balance; income; expenses; net result; income from owners (identified income, split income included); income with no owner (`income − income from owners`); quotas registered; quotas outstanding; overdue debt; outstanding but not yet due. |
| **REP-3** | The **bank balance** is the balance on the latest movement (latest date; ties broken by the latest import). It can come from before the report period. |
| **REP-4** | **Expenses by provider** total each provider's expenses in Portuguese order, with unexpected expenses (no provider) last under "Imprevista". **Expenses by name** group by the bank description and show their provider; they sort in Portuguese order. |
| **REP-5** | The **annual report** covers one calendar year: movements dated in that year (and not after today), and **charges due in that year**. Income counts whatever year the bank movement is from, covering the oldest quotas first, so a quota paid in advance last December is not shown as owed. The report is saved as a standalone HTML page. |
| **REP-6** | Text from the bank and names is **HTML-escaped** in every report. |
| **REP-7** | The finance dashboard shows a chosen **year** (default: the current Lisbon year). The year list covers every year with any movement, charge or announcement. |

> The finance features are a management aid. They are **not** a certified accounting or statutory-notice system.

**Where it lives:** `condo-core/src/statement.rs`, `names.rs`, `balances.rs`, `report.rs`; `condo-db/src/finance.rs` (`identify`, `identify_split`); `condo-db/migrations/0001_initial.sql`, `0012_income_shares.sql`; `condo-ui/src/controller/finance.rs` and `viewmodel/finance.rs` (`suggest_split`), `condo-ui/ui/finances.slint` (`SplitDialog`).

---

## 4. Providers

A provider is a company that serves the condominium. Its bank-statement names are kept as statement names, and the expenses they match are **linked to the provider** (section 3.2), so spending is reported per provider.

| ID | Rule |
|---|---|
| **PRV-1** | Kinds: `electricity` (Eletricidade), `water` (Água), `cleaning` (Limpeza), `bank` (Banco), `insurance` (Seguro), `other` (Outro). |
| **PRV-2** | **One provider per kind**, except `other`, which can repeat. Creating or editing into a taken kind is refused. |
| **PRV-3** | Required: kind and name (1 to 160 characters). Optional: contact name (up to 160), email (up to 254), phone (up to 40), IBAN, note (up to 2000). Blank optional fields are stored as empty. |
| **PRV-4** | **Email** must have something before and after one `@`, a dot in the domain, and no spaces. **Phone** may have a leading `+`, digits and `. - ( )` or spaces, with **6 to 15 digits**. |
| **PRV-5** | **IBAN** is stored without spaces, in capitals, and must pass the length check for known countries (PT 25, ES 24, FR 27, DE 22, GB 22, IT 27, NL 18, BE 16, LU 20, IE 22, CH 21), 15 to 34 characters overall, and the **mod-97 checksum**. It is shown in groups of four. |
| **PRV-6** | A provider's **bank names** are statement names (section 3.2) that link the expenses they match to the provider. A name belongs to one provider. |
| **PRV-7** | **Deleting a provider removes its statement names** and **keeps the budget lines that used it**. Its movements are **unlinked**: they become unexpected expenses ("Imprevista") in reports. |
| **PRV-8** | The audit trail records the provider's kind and name only. **IBAN and contact details are left out on purpose.** |

**Where it lives:** `condo-core/src/providers.rs`, `condo-db/src/providers.rs`, `condo-db/migrations/0004_providers.sql`.

---

## 5. The yearly budget

A budget is the plan for one year: what the providers should cost, plus an amount for the fund. The total is split **equally** between the owners and issued as quotas.

| ID | Rule |
|---|---|
| **BUD-1** | There is **one budget per year** (years 1900 to 9999). A year with nothing planned reads as an empty budget. |
| **BUD-2** | A budget has **lines** (an expected yearly cost, with a label of 1 to 160 characters and an amount **greater than zero**, optionally linked to a provider) and a **fund** amount (zero or more). |
| **BUD-3** | **Expenses** = sum of lines. **Total to raise** = expenses + fund. |
| **BUD-4** | **Equal split:** each owner pays `total ÷ owners`, **rounded up to the cent**, so the budget is never short. The monthly figure is the yearly share ÷ 12, also rounded up. With no owners, shares are 0. |
| **BUD-5** | **Who counts as an owner:** one per unit that has an active owner. Units with no owner are not billed. If an upgraded database holds several active owners for one unit, the earliest one is billed. |
| **BUD-6** | **Copy from previous year** copies the lines and the fund of the year before. It works **only if the target year has no lines yet** (nothing planned is overwritten) and the previous year has lines. |
| **BUD-7** | A line linked to a provider stays if that provider is deleted. Its label still says what it was. |
| **BUD-8** | **Issuing the quotas** (emission) needs a description (1 to 190 characters), a first due date and **1 to 12 instalments**. |
| **BUD-9** | The yearly share is split into instalments that **add up exactly** to it. The first instalments carry the odd cents. Instalments fall due **monthly**, starting on the first due date. With several instalments each is named `"<description> (n/total)"`. |
| **BUD-10** | **A budget can be issued only once.** The year is stamped with the issue time, and a second attempt is refused ("As quotas deste orçamento já foram emitidas."), so nobody is billed twice. |
| **BUD-11** | Issuing is **all-or-nothing**. Either every owner gets all their charges, or none is created. It is refused if there are no owners to bill, or if the budget is empty (share of 0). |
| **BUD-12** | The charges created are ordinary charges (section 3.3) and then follow every charge rule. Editing the budget after issuing does **not** change them. |

**Where it lives:** `condo-core/src/budget.rs`, `condo-db/src/budget.rs`, `condo-db/migrations/0005_budget.sql`.

---

## 6. Announcements (Comunicados)

### 6.1 Drafts and templates

| ID | Rule |
|---|---|
| **ANN-1** | An announcement has a subject (1 to 200 characters) and a body (1 to 10,000 characters). It starts as a **draft**. There is no edit step: a draft is either queued as it is or left unsent. |
| **ANN-2** | Two **templates** are built in: *Convocatória de assembleia geral* and *Cobrança da quota trimestral*. They contain `[PLACEHOLDERS]` in capitals. The app **warns about any placeholder still unfilled** before sending. Square brackets with lowercase letters are ordinary prose and are ignored. |

### 6.2 Queueing (choosing recipients)

| ID | Rule |
|---|---|
| **ANN-3** | **Announcements go to owners.** Queueing takes the **active owner** of every unit (or of one chosen unit). Residents are **not** recipients. |
| **ANN-4** | **Only people with a valid email are included** (valid shape, up to 254 characters). The rest are silently skipped. |
| **ANN-5** | **One email per address.** Addresses are compared lowercase and trimmed. If one address serves several owners or units, one email is sent and the unit labels are merged ("1A, 2B"). The name kept is that of the first person in unit order, then name order. |
| **ANN-6** | If there are **no recipients with an email**, queueing is refused. |
| **ANN-7** | **Snapshot:** recipients are fixed at the moment of queueing. People who move in or out afterwards do **not** change an announcement already queued. |
| **ANN-8** | **Queueing locks the announcement** (`draft` → `queued`). An announcement can be queued **only once**. |
| **ANN-9** | **Email to one person** (from the People page) queues a draft for a single person. Here the role does **not** matter, and residents can be emailed. It needs a valid email, and the unit labels are the person's current relationships. |

### 6.3 Delivery

| ID | Rule |
|---|---|
| **MAIL-1** | Email goes through the administrator's own **SMTP server**. Settings: host (no spaces, up to 253 characters), port (1 to 65535), secure on/off, optional user and password, and a sender in `Name <address>` form. |
| **MAIL-2** | A password is only kept together with a user. Without a user, any saved password is removed. |
| **MAIL-3** | **Without a configured host and sender, nothing is sent.** The run is refused and audited. |
| **MAIL-4** | A **test email** can be sent. It goes to the sender's own address. |
| **MAIL-5** | Each recipient is one **job** with the status `pending`, `sending`, `sent` or `failed`. Each try is recorded as an **attempt**, with its outcome and error. |
| **MAIL-6** | **Retry schedule.** There are up to **5 attempts**. After the 1st to 4th failure the app waits **5 min, 30 min, 3 h, 12 h**. After the 5th failure the job is `failed` for good. |
| **MAIL-7** | **Crash safety.** A job being sent is leased for **10 minutes**. If the app dies mid-send, the job becomes available again after the lease. So delivery is *at least once*: a rare duplicate is possible, a lost email is not. |
| **MAIL-8** | Jobs run oldest-due first, one at a time. A send error only affects its own job. A run handles at most **1000** emails. A database error stops the run. |
| **MAIL-9** | The app sends by itself in the background (a timer about every 5 minutes), and the administrator can also trigger it. |
| **MAIL-10** | Stored error messages are cut to **500 characters**. A run in which some emails used up their retries is audited as a failure. |
| **MAIL-11** | Each announcement shows its delivery totals: recipients, sent, failed. |

**Where it lives:** `condo-core/src/recipients.rs`, `retry.rs`, `templates.rs`; `condo-db/src/announcements.rs`, `email_queue.rs`; `condo-mail/`; `condo-app/src/mailer.rs`.

---

## 6b. Notes and tasks (Notas)

The administrator's post-its and task backlog. They belong to the condominium, not to a year, so
the year selector never hides them.

| ID | Rule |
|---|---|
| **NOTE-1** | A **note** (`note`) is a free-form post-it. A **task** (`task`) is a post-it that can be ticked off. Both are one record, so a note can become a task and back. |
| **NOTE-2** | Required: a title of 1 to 160 characters. Optional: a text of up to 2000 characters. Blank text is stored as empty. |
| **NOTE-3** | A post-it has one of four colours (`sand`, `green`, `blue`, `rose`). They are drawn with the theme's own soft colours, so they follow light and dark mode. |
| **NOTE-4** | **Only tasks can be done.** Ticking a task stamps when it was done; ticking it again keeps the first time; reopening clears it. A note is never done: turning a done task into a note makes it open, and turning a note into a task makes it an open one. |
| **NOTE-5** | A post-it can be **pinned**. The backlog shows pinned tasks first, then the **oldest first**. Notes show pinned first, then the newest first. Done tasks show the most recently done first and are hidden until asked for. |
| **NOTE-6** | **Age is shown in Lisbon calendar days**, not blocks of 24 hours: "hoje", "ontem", "há 2 dias" up to 6 days, then "há N semanas" (7 to 29 days), "há N meses" (30 days each, up to 364 days) and "há N anos". A done task reads "concluída há ...". A time in the future reads "hoje". |
| **NOTE-7** | The **overview** lists the first **5** open tasks, in backlog order, with the total and a link to the Notas page. |
| **NOTE-8** | Removing a post-it asks for confirmation. Every change is audited with the **kind and title only; the text is left out on purpose**. |
| **NOTE-9** | Notes are part of the **base export** (`condo-base.json`) and are replaced by an import, so they survive a restore. |

**Where it lives:** `condo-core/src/notes.rs`, `condo-core/src/locale.rs` (`time_ago`), `condo-db/src/notes.rs`, `condo-db/migrations/0008_notes.sql`, `condo-ui/src/viewmodel/notes.rs`, `condo-ui/src/controller/notes.rs`, `condo-ui/ui/notes.slint`.

---

## 7. Data safety

| ID | Rule |
|---|---|
| **SAFE-1** | **Backup** writes a consistent snapshot of the database (even while the app runs), through a temporary file renamed into place, so a half-written backup never replaces a good one. |
| **SAFE-2** | **Restore** first checks that the backup is a healthy database this version can use. It then saves the current database as `before-restore-<time>.db`, so **a restore can itself be undone**. If anything fails before the final step, the current database is untouched. |
| **SAFE-3** | **Schema upgrades are safe.** Before upgrading the database, the app takes a verified snapshot in the `backups` folder, and keeps the **5 newest**. A database from a **newer** app version is refused. |
| **SAFE-4** | **JSON export** writes one base file (`condo-base.json`: users, settings, units, people, relationships, providers, notes, statement names) and **one file per year** (`condo-<year>.json`: movements, the shares of split income, charges, announcements with their jobs and attempts, audit events). It is read in one transaction, so the files agree with each other. Row ids are kept. |
| **SAFE-5** | A row belongs to a year by: movement by date; charge by due date; announcements, email jobs and audit events by creation time. |
| **SAFE-6** | **JSON import replaces everything.** The files are first loaded into a scratch database with the real constraints. A safety copy `before-import-<time>.db` is then saved, and the data is swapped in **one transaction**. On any error, nothing changes. |
| **SAFE-7** | An import must have **exactly one base file and no repeated year**. Older format files are upgraded on read: allocated payments become links from the income to the account they paid most. |
| **SAFE-8** | **Exports contain password hashes and the SMTP password.** They are written readable by their owner only (on Unix), but are only as safe as the folder they are kept in. |
| **SAFE-9** | The **audit log** is append-only JSON Lines, rotated by size (default 1 MiB). |
| **SAFE-10** | **Updates are verified.** The app checks for a new version at most once every 24 hours, if enabled. It trusts only a manifest whose **Ed25519 signature** verifies against the key compiled into the app, and a downloaded file is accepted only if its **SHA-256 and size** match. Downloads use HTTPS only. A version below the manifest's `minimum_version` gets a banner that cannot be dismissed. The check sends nothing about the person or the condominium. |

**Where it lives:** `condo-app/src/backup.rs`, `portable.rs`, `updates.rs`, `install.rs`; `condo-db/src/lib.rs`; `condo-audit/`; `condo-update/`; `docs/updates.md`.

---

## 8. Business-rule cheat sheet

For a quick answer, here are the questions people ask most.

| Question | Answer | Rule |
|---|---|---|
| Who gets billed? | The unit's owner, never the resident. | FIN-14 |
| Who gets announcements? | Active owners with a valid email, once per address. | ANN-3 to ANN-5 |
| Can a unit have two owners? | No, one active owner. Old co-owner data from before the rule is kept. | RES-7, RES-16 |
| Can a unit have no owner? | Not after it has had one. The owner only changes by replacement. | RES-14 |
| What happens to debt when a unit is sold? | The old owner keeps it. The new owner starts clean. | RES-15 |
| Can I delete a person, unit or charge? | No. Ending a relationship keeps the history. | GEN-5, FIN-16 |
| Is a charge due today overdue? | No. Only when the due date is before today. | BAL-2 |
| Does income with no owner count as paid? | No. Only income linked to an owner counts. | PAY-3 |
| One transfer pays for two of my units: how do I record it? | Split it between the two units (the amounts must add up to the transfer); each unit's part only pays that unit's quotas. | PAY-6 to PAY-10 |
| Can a payment exceed what is owed? | Yes: the rest is the owner's credit, used by quotas issued later. | PAY-4 |
| Is a half-paid quota "paid"? | No. It counts only when settled in full. | BAL-3 |
| What if I import the same statement twice? | Duplicates are skipped. | FIN-8 |
| What if two names match one movement? | The most specific wins. If it is ambiguous the movement stays unlinked. | NAM-7 |
| Will a new name overwrite my manual choices? | No, it only touches unlinked movements. | NAM-9 |
| Can I issue the same budget twice? | No. | BUD-10 |
| How are odd cents handled? | Shares round up. Instalments carry the odd cents in the first ones. | BUD-4, BUD-9 |
| How many times is a failed email retried? | 4 more times after the first (5 attempts in all), over about 16 hours. | MAIL-6 |
| Can a future date be used for an arrival or departure? | No. | RES-9, RES-12, RES-13 |

---

## 9. For AI agents: working with these rules

1. **Put rules in the right layer.** Pure rules (parsing, matching, arithmetic) go in `condo-core` with no I/O. Anything that changes state goes in `condo-db` as one transaction with its audit row (GEN-3, GEN-4). The UI crates only call those services. Check dependency direction: `ui → app → mail → db → core`.
2. **Never use floats for money** (GEN-1). Do not round with floating point. The budget code uses integer ceiling division.
3. **Do not bypass the services.** Writing SQL from the UI layer skips validation and audit.
4. **Do not add deletes.** History is a feature (GEN-5). If a requirement seems to need a delete, model it as an end date or a status.
5. **Do not rename stored values** such as the legacy value `resident_payment` kept in old files (NAM-11) or table and column names. Add a migration in `condo-db/migrations/` and a fixture for the upgrade tests instead.
6. **Schema changes need three things:** a new numbered migration, an upgrade test with a seed fixture, and (if the shape of exported data changes) a bump of the export `FORMAT_VERSION` with an upgrade path for old files.
7. **User-visible text is Portuguese (pt-PT).** Error messages that name a rule are shown to the administrator, so keep their wording clear and actionable.
8. **Tests encode these rules.** Before changing behaviour, find the test that covers the rule (search for the rule's keyword in `crates/*/tests/` and the `#[cfg(test)]` modules) and update it deliberately. Run `cargo test --workspace --locked`.
9. **When this document is wrong, fix it in the same change** as the code. Keep rule IDs stable. Retire an ID rather than reusing it.

### Known gaps (do not assume these exist)

- Changing a password and adding another administrator.
- Editing or deleting a charge, or a unit, from the UI (an opening balance can be corrected, FIN-20).
- Importing opening balances from a file. They are entered one account at a time.
- Code signing and notarisation, and a Windows installer.
- Per-owner shares by floor area or permilage. The budget is split **equally**. (Portuguese condominiums often split by *permilagem*. If that is needed it is a new rule, not a tweak of BUD-4.)
