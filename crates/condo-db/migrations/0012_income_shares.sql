-- An income is normally linked to one account (owner and unit): `finance_transactions.owner_id`
-- and `unit_id`. When one transfer pays for several units, it can instead be split into shares,
-- one per account, adding up to the movement. A split movement has no owner or unit of its own
-- on the movement (they stay NULL); its shares say who it came from and how much each covers.
--
-- Nothing existing is touched: every movement already there keeps its single link.

CREATE TABLE finance_income_shares (
  id              INTEGER PRIMARY KEY AUTOINCREMENT,
  transaction_id  INTEGER NOT NULL REFERENCES finance_transactions (id) ON DELETE CASCADE,
  owner_id        INTEGER NOT NULL REFERENCES people (id) ON DELETE RESTRICT,
  unit_id         INTEGER NOT NULL REFERENCES units (id) ON DELETE RESTRICT,
  amount          INTEGER NOT NULL CHECK (amount > 0),
  UNIQUE (transaction_id, owner_id, unit_id)
);
