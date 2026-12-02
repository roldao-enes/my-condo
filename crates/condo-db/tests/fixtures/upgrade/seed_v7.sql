-- What schema v7 adds: an opening balance can be a credit (the owner paid ahead).
INSERT INTO finance_charges (id, owner_id, unit_id, description, due_date, amount, created_by, opening, credit, created_at) VALUES
  (101, 4, 3, 'Saldo transitado de anos anteriores', '2025-12-31', 2050, 1, 1, 1, '2026-01-02T09:01:00.000Z');
