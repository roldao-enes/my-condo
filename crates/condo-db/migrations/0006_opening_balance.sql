-- Debt carried over from before the app managed the condominium.
--
-- An opening balance is an ordinary charge, so payments settle it, it becomes overdue and it
-- shows in the owner's debt like any quota. This flag only tells it apart: there is at most one
-- per account (owner and unit), and it is the one charge whose amount may be corrected later.
--
-- Nothing existing is touched; every charge already there is an ordinary one.

ALTER TABLE finance_charges
  ADD COLUMN opening INTEGER NOT NULL DEFAULT 0 CHECK (opening IN (0, 1));

CREATE UNIQUE INDEX finance_charges_one_opening
  ON finance_charges (owner_id, unit_id) WHERE opening = 1;
