-- The yearly budget: what each provider is expected to cost in a year, plus the amount to put
-- into the monetary fund. Dividing the total equally between the owners gives each one's share.
--
-- Nothing existing is touched; both tables are new.

CREATE TABLE budgets (
  id          INTEGER PRIMARY KEY AUTOINCREMENT,
  year        INTEGER NOT NULL UNIQUE CHECK (year BETWEEN 1900 AND 9999),
  -- Cents set aside for the fund.
  fund        INTEGER NOT NULL DEFAULT 0 CHECK (fund >= 0),
  -- When the owners' quotas were issued from this budget; NULL while they were not.
  emitted_at  TEXT,
  updated_at  TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE budget_lines (
  id           INTEGER PRIMARY KEY AUTOINCREMENT,
  year         INTEGER NOT NULL CHECK (year BETWEEN 1900 AND 9999),
  -- Removing a provider keeps the line (the label says what it was).
  provider_id  INTEGER REFERENCES providers (id) ON DELETE SET NULL,
  label        TEXT NOT NULL CHECK (length(label) BETWEEN 1 AND 160),
  -- Cents expected for the whole year.
  amount       INTEGER NOT NULL CHECK (amount >= 0),
  created_at   TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
CREATE INDEX budget_lines_year ON budget_lines (year);
