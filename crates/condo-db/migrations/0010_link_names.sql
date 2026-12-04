-- migrate: foreign keys off
-- Tags are gone. A movement is linked to the provider it was paid to (an expense) or to the owner
-- and unit it came from (income), and nothing else classifies it: an expense with no provider is
-- an unexpected one.
--
-- The names that used to be tags now belong to what they stand for, so imports still link
-- automatically:
--
--   * `link_names`: a name in the bank statement that stands for a provider (matches expenses) or
--     for an owner's account (matches income).
--   * Provider tags and owner-payment tags are converted into link names. Expense tags that never
--     named a provider are dropped: what they classified is not kept, but the movements stay
--     linked as they were (to nobody, so unexpected).
--   * `finance_transactions` is rebuilt without `tag_id` and the old `category`; `finance_tags` is
--     dropped. Every other column and row is kept as it was.

CREATE TABLE link_names (
  id          INTEGER PRIMARY KEY AUTOINCREMENT,
  pattern     TEXT NOT NULL CHECK (length(pattern) BETWEEN 1 AND 500),
  match_type  TEXT NOT NULL CHECK (match_type IN ('exact', 'contains')),
  provider_id INTEGER REFERENCES providers (id) ON DELETE CASCADE,
  owner_id    INTEGER REFERENCES people (id) ON DELETE RESTRICT,
  unit_id     INTEGER REFERENCES units (id) ON DELETE RESTRICT,
  created_by  INTEGER NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
  CHECK (
    (provider_id IS NOT NULL AND owner_id IS NULL AND unit_id IS NULL)
    OR (provider_id IS NULL AND owner_id IS NOT NULL AND unit_id IS NOT NULL)
  )
);
-- A name belongs to one provider, and to one account.
CREATE UNIQUE INDEX link_names_provider ON link_names (pattern, match_type)
  WHERE provider_id IS NOT NULL;
CREATE UNIQUE INDEX link_names_owner ON link_names (pattern, match_type)
  WHERE provider_id IS NULL;

INSERT INTO link_names (pattern, match_type, provider_id, owner_id, unit_id, created_by)
  SELECT pattern, match_type, provider_id, NULL, NULL, created_by
    FROM finance_tags
   WHERE direction = 'debit' AND provider_id IS NOT NULL
   ORDER BY id;
INSERT INTO link_names (pattern, match_type, provider_id, owner_id, unit_id, created_by)
  SELECT pattern, match_type, NULL, owner_id, unit_id, created_by
    FROM finance_tags
   WHERE direction = 'credit' AND owner_id IS NOT NULL AND unit_id IS NOT NULL
   ORDER BY id;

CREATE TABLE finance_transactions_new (
  id           INTEGER PRIMARY KEY AUTOINCREMENT,
  fingerprint  TEXT NOT NULL UNIQUE CHECK (length(fingerprint) = 64),
  date         TEXT NOT NULL CHECK (date(date) = date),
  value_date   TEXT NOT NULL CHECK (date(value_date) = value_date),
  description  TEXT NOT NULL CHECK (length(description) BETWEEN 1 AND 500),
  amount       INTEGER NOT NULL CHECK (amount <> 0),
  balance      INTEGER NOT NULL,
  imported_by  INTEGER NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
  provider_id  INTEGER REFERENCES providers (id) ON DELETE SET NULL,
  owner_id     INTEGER REFERENCES people (id) ON DELETE RESTRICT,
  unit_id      INTEGER REFERENCES units (id) ON DELETE RESTRICT,
  auto_apply   INTEGER NOT NULL DEFAULT 1 CHECK (auto_apply IN (0, 1)),
  created_at   TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
  CONSTRAINT finance_transactions_owner_check CHECK (
    (owner_id IS NULL AND unit_id IS NULL)
    OR (amount > 0 AND owner_id IS NOT NULL AND unit_id IS NOT NULL)
  )
);
INSERT INTO finance_transactions_new
    (id, fingerprint, date, value_date, description, amount, balance, imported_by, provider_id,
     owner_id, unit_id, auto_apply, created_at)
  SELECT id, fingerprint, date, value_date, description, amount, balance, imported_by, provider_id,
         owner_id, unit_id, auto_apply, created_at
    FROM finance_transactions ORDER BY id;
-- Ids are never reused, even those of rows deleted since.
UPDATE sqlite_sequence SET seq = MAX(seq, COALESCE(
    (SELECT seq FROM sqlite_sequence WHERE name = 'finance_transactions'), 0))
  WHERE name = 'finance_transactions_new';
DROP TABLE finance_transactions;
ALTER TABLE finance_transactions_new RENAME TO finance_transactions;
CREATE INDEX finance_transactions_date ON finance_transactions (date);
CREATE INDEX finance_transactions_provider ON finance_transactions (provider_id);

DROP TABLE finance_tags;
