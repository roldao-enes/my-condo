-- What schema v5 adds: the yearly budget (expected cost per provider, and the fund).
INSERT INTO budgets (id, year, fund, updated_at) VALUES (1, 2024, 60000, '2024-12-01T10:00:00.000Z');
INSERT INTO budget_lines (id, year, provider_id, label, amount, created_at) VALUES
  (1, 2024, 1, 'Eletricidade das zonas comuns', 90000, '2024-12-01T10:01:00.000Z'),
  (2, 2024, 2, 'Limpeza das escadas', 120000, '2024-12-01T10:02:00.000Z'),
  (3, 2024, NULL, 'Manutenção do elevador', 45050, '2024-12-01T10:03:00.000Z');
