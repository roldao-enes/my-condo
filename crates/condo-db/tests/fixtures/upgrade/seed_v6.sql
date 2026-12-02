-- What schema v6 adds: the opening balance flag on charges (debt carried over from before the app).
INSERT INTO finance_charges (id, owner_id, unit_id, description, due_date, amount, created_by, opening, created_at) VALUES
  (100, 5, 2, 'Saldo transitado de anos anteriores', '2025-12-31', 12345, 1, 1, '2026-01-02T09:00:00.000Z');
