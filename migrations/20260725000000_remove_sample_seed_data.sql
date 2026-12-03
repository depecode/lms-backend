-- The initial schema seeded sample business data into every install: a made-up
-- ₦15M opening cash balance, two "other income" records for loans that never
-- existed (LN-001 / LN-002), three sample loan products and a sample branch with
-- its staff row. Remove them so a new install starts with real data only.
-- Each delete is guarded so nothing that real records depend on is removed.
-- The admin login (admin@lmspro.com) is kept so the system can be signed into.

-- Sample opening balance
DELETE FROM general_ledger_entries
WHERE reference = 'OPEN-2026'
  AND module = 'General Ledger'
  AND description IN ('Opening Cash Balance', 'Opening Capital Balance');

-- Sample other-income records, and any ledger lines posted for them
DELETE FROM general_ledger_entries
WHERE other_income_id IN (
        SELECT id FROM other_incomes
        WHERE (reference, description) IN (('INC-001', 'Loan processing charge for LN-001'),
                                           ('INC-002', 'Late payment fine for LN-002')))
   OR reference IN ('COR-INC-001', 'COR-INC-002');

DELETE FROM other_incomes
WHERE (reference, description) IN (('INC-001', 'Loan processing charge for LN-001'),
                                   ('INC-002', 'Late payment fine for LN-002'));

-- Sample loan products nobody has applied for
DELETE FROM loan_products lp
WHERE lp.name IN ('Emergency Personal Loan', 'SME Business Growth Fund', 'First-Time Home Buyers')
  AND NOT EXISTS (SELECT 1 FROM loans l WHERE l.product_id = lp.id);

-- Sample branch and its staff row, if no customer is registered there
DELETE FROM staff
WHERE branch_id = 'a3b8d4e9-0123-4567-89ab-cdef01234568'
  AND NOT EXISTS (SELECT 1 FROM borrowers b WHERE b.branch_id = 'a3b8d4e9-0123-4567-89ab-cdef01234568');

DELETE FROM branches br
WHERE br.id = 'a3b8d4e9-0123-4567-89ab-cdef01234568'
  AND br.code = 'HQ-001'
  AND NOT EXISTS (SELECT 1 FROM borrowers b WHERE b.branch_id = br.id)
  AND NOT EXISTS (SELECT 1 FROM staff s WHERE s.branch_id = br.id);
