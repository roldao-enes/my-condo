-- What schema v9 adds: an expense linked straight to its provider, and an income a person asked
-- not to have applied to quotas by itself (`auto_apply` off).
INSERT INTO finance_transactions (id, fingerprint, date, value_date, description, amount, balance, category, imported_by, tag_id, provider_id, owner_id, unit_id, auto_apply, created_at) VALUES
  (4, 'dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd', '2026-02-03', '2026-02-03', 'DD ÁRIA ENERGIA FEV', -8200, 41800, 'unclassified', 1, 4, 1, NULL, NULL, 1, '2026-02-04T09:00:00.000Z'),
  (5, 'eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee', '2026-02-05', '2026-02-05', 'TRF Rita Lopes quota', 3000, 44800, 'unclassified', 1, NULL, NULL, 4, 3, 0, '2026-02-06T09:00:00.000Z');
