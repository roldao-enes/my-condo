-- Expenses link straight to the provider they paid, and credits apply on their own.
--
--   * `finance_transactions.provider_id`: who an expense was paid to. It replaces the old
--     recurring/extraordinary classification, which nothing reads any more: the legacy
--     `category` columns of `finance_transactions` and `finance_tags` stay in place, unread, and
--     expense tags are written with the constant `recurring`. Removing a provider unlinks its
--     movements (they are then reported under the bank description).
--   * `finance_transactions.auto_apply`: whether an income identified with an owner is applied to
--     that owner's quotas by itself. A person who un-matches a payment turns it off, so it is not
--     silently redone; identifying the income again turns it back on.
--
-- Only the new columns are written: tags and movements keep everything they held. A movement
-- already classified by a provider's tag is linked to that provider; every other one stays
-- unlinked, and the tag that classified it still names it.

ALTER TABLE finance_transactions
  ADD COLUMN provider_id INTEGER REFERENCES providers (id) ON DELETE SET NULL;
CREATE INDEX finance_transactions_provider ON finance_transactions (provider_id);

ALTER TABLE finance_transactions
  ADD COLUMN auto_apply INTEGER NOT NULL DEFAULT 1 CHECK (auto_apply IN (0, 1));

UPDATE finance_transactions
   SET provider_id = (SELECT provider_id FROM finance_tags WHERE id = finance_transactions.tag_id)
 WHERE amount < 0 AND tag_id IS NOT NULL;
