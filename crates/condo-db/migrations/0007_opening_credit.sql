-- An opening balance can also be a credit: an owner who had paid ahead when the app took over.
-- `amount` stays a positive number of cents; `credit` says the owner is owed that much instead of
-- owing it. Only meaningful together with `opening = 1`.
--
-- Year 0 is 2026, so a balance carried over is that of 2025 and earlier and falls due on
-- 2025-12-31. Version 6 dated it 2024-12-31; those rows are moved. Nothing else is touched.

ALTER TABLE finance_charges
  ADD COLUMN credit INTEGER NOT NULL DEFAULT 0 CHECK (credit IN (0, 1) AND (credit = 0 OR opening = 1));

UPDATE finance_charges SET due_date = '2025-12-31' WHERE opening = 1 AND due_date = '2024-12-31';
