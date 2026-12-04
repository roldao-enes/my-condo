-- Schema v12 adds the shares of a split income. Movement 4 is a 100 € transfer from an owner of
-- two units that pays for both; it has no single owner and unit of its own.
INSERT INTO finance_transactions
  (fingerprint, date, value_date, description, amount, balance, imported_by)
  VALUES (printf('%064d', 12), '2025-03-05', '2025-03-05', 'TRF Condómino duas frações', 10000, 10000, 1);
INSERT INTO finance_income_shares (transaction_id, owner_id, unit_id, amount)
  SELECT (SELECT max(id) FROM finance_transactions), o.person_id, o.unit_id, 5000
    FROM occupancies o WHERE o.role = 'owner' ORDER BY o.id LIMIT 2;
