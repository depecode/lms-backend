-- Other income used to post a single debit line to the income account when a
-- record was set to Posted: one-sided (ledger out of balance) and on the wrong
-- side (it reduced income). From now on posting is Dr 1001 Cash / Cr 4xxx,
-- linked to the income record so it can be reversed and backfilled.
ALTER TABLE general_ledger_entries
    ADD COLUMN IF NOT EXISTS other_income_id UUID REFERENCES other_incomes(id) ON DELETE SET NULL;

CREATE INDEX IF NOT EXISTS idx_gl_entries_other_income ON general_ledger_entries(other_income_id, account_code);

-- The seeded income records pointed at 4001 (loan interest, owned by loan
-- repayments) and 4002 (unused). Move them to the fee accounts the form offers.
UPDATE other_incomes SET gl_account = '4010' WHERE reference = 'INC-001' AND gl_account = '4001';
UPDATE other_incomes SET gl_account = '4030' WHERE reference = 'INC-002' AND gl_account = '4002';

-- Link the old one-sided entries to their income record.
UPDATE general_ledger_entries g
SET other_income_id = oi.id
FROM other_incomes oi
WHERE g.module = 'Other Income'
  AND g.other_income_id IS NULL
  AND g.reference = oi.reference;

-- Cancel each old one-sided debit with a matching credit (history is kept; the
-- pair nets to zero). The server's startup backfill then posts every Posted
-- record correctly.
INSERT INTO general_ledger_entries
    (date, account_code, account_name, debit, credit, reference, description, module, other_income_id)
SELECT CURRENT_DATE, g.account_code, g.account_name, 0.00, g.debit,
       'COR-' || g.reference,
       'Correction: cancels one-sided other-income posting of ' || g.date,
       'Other Income', g.other_income_id
FROM general_ledger_entries g
WHERE g.module = 'Other Income'
  AND g.account_name = 'Other Income Receipts'
  AND g.credit = 0
  AND g.debit > 0;

-- Give those lines their account's proper name so the trial balance shows one
-- row per account (names match crate::db::ledger::other_income_account).
UPDATE general_ledger_entries SET account_name = CASE account_code
    WHEN '4001' THEN 'Interest Income on Loans'
    WHEN '4010' THEN 'Processing Fees'
    WHEN '4020' THEN 'Late Payment Fees'
    WHEN '4030' THEN 'Penalties'
    WHEN '4040' THEN 'Interest Income'
    WHEN '4050' THEN 'Service Charges'
    ELSE 'Other Income'
END
WHERE module = 'Other Income' AND account_name = 'Other Income Receipts';
