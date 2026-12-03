-- Link general ledger entries to the savings activity and expenses they post,
-- so deposits/withdrawals and approved/paid expenses reach the ledger and can be
-- reversed (expense deleted) or backfilled idempotently.
ALTER TABLE general_ledger_entries
    ADD COLUMN IF NOT EXISTS savings_account_id UUID REFERENCES savings_accounts(id) ON DELETE SET NULL,
    ADD COLUMN IF NOT EXISTS savings_transaction_id UUID REFERENCES savings_transactions(id) ON DELETE SET NULL,
    ADD COLUMN IF NOT EXISTS expense_id UUID REFERENCES expenses(id) ON DELETE SET NULL;

CREATE INDEX IF NOT EXISTS idx_gl_entries_savings_account ON general_ledger_entries(savings_account_id, account_code);
CREATE INDEX IF NOT EXISTS idx_gl_entries_savings_txn ON general_ledger_entries(savings_transaction_id);
CREATE INDEX IF NOT EXISTS idx_gl_entries_expense ON general_ledger_entries(expense_id, account_code);

-- Each expense category posts to its own expense account (5xxx).
ALTER TABLE expense_categories
    ADD COLUMN IF NOT EXISTS gl_account_code VARCHAR(50);

UPDATE expense_categories SET gl_account_code = CASE code
    WHEN 'OPE-RENT'  THEN '5101'
    WHEN 'OPE-UTIL'  THEN '5102'
    WHEN 'OPE-STAFF' THEN '5103'
    WHEN 'OPE-MARK'  THEN '5104'
    WHEN 'OPE-MISC'  THEN '5105'
END
WHERE gl_account_code IS NULL;
