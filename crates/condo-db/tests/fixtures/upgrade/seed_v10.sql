-- What schema v10 adds: names in the bank statement that stand for a provider or an owner's
-- account (the migration converts the old tags into them; this one is added on top).
INSERT INTO link_names (id, pattern, match_type, provider_id, owner_id, unit_id, created_by) VALUES
  (100, 'LIMPEZAS BRILHANTE', 'contains', 2, NULL, NULL, 1);
