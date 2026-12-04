-- Quotas are no longer paid one by one. What an owner has paid is the income linked to their
-- account (owner and unit), and it covers their quotas oldest due date first; nothing is
-- allocated by hand any more.
--
--   * An income that paid quotas but was never identified with its payer is linked to the
--     account whose quotas it paid most (an income that paid several accounts goes to the one it
--     paid most; ties go to the lower owner and unit). Nothing else about a movement changes.
--   * `finance_payments` is dropped, and with it `finance_transactions.auto_apply`, which only
--     said whether the allocations were made by itself.
--
-- Amounts can differ afterwards where an old allocation was not oldest-first (a quota paid out of
-- order, or an income split between accounts); everything still adds up per account.

UPDATE finance_transactions
   SET owner_id = (SELECT c.owner_id
                     FROM finance_payments p JOIN finance_charges c ON c.id = p.charge_id
                    WHERE p.transaction_id = finance_transactions.id
                    GROUP BY c.owner_id, c.unit_id
                    ORDER BY SUM(p.amount) DESC, c.owner_id, c.unit_id LIMIT 1),
       unit_id = (SELECT c.unit_id
                    FROM finance_payments p JOIN finance_charges c ON c.id = p.charge_id
                   WHERE p.transaction_id = finance_transactions.id
                   GROUP BY c.owner_id, c.unit_id
                   ORDER BY SUM(p.amount) DESC, c.owner_id, c.unit_id LIMIT 1)
 WHERE owner_id IS NULL
   AND amount > 0
   AND EXISTS (SELECT 1 FROM finance_payments p WHERE p.transaction_id = finance_transactions.id);

DROP TABLE finance_payments;
ALTER TABLE finance_transactions DROP COLUMN auto_apply;
