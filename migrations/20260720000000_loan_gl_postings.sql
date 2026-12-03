-- Link general ledger entries to the loan they belong to, so loan disbursements
-- and repayments can be posted (and adjusted when a payment is edited/deleted).
ALTER TABLE general_ledger_entries
    ADD COLUMN IF NOT EXISTS loan_id UUID REFERENCES loans(id) ON DELETE SET NULL;

CREATE INDEX IF NOT EXISTS idx_gl_entries_loan ON general_ledger_entries(loan_id, account_code);
