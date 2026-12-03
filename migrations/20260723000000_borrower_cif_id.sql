-- Store each customer's CIF ID instead of deriving it from the ID number on the
-- fly, so it never changes when the ID number is corrected and both the
-- Borrowers and Onboarding modules show the same identifier.

ALTER TABLE borrowers ADD COLUMN IF NOT EXISTS cif_id VARCHAR(60);

-- Existing customers keep the CIF ID onboarding already showed them.
UPDATE borrowers SET cif_id = 'CIF-' || id_number WHERE cif_id IS NULL;

-- New customers get one on insert, whichever module creates them. If that value
-- is taken (another customer's ID number was later edited away from it), add a
-- short suffix from the row's id.
CREATE OR REPLACE FUNCTION assign_borrower_cif_id()
RETURNS TRIGGER AS $$
BEGIN
    IF NEW.cif_id IS NULL OR NEW.cif_id = '' THEN
        NEW.cif_id := 'CIF-' || NEW.id_number;
        IF EXISTS (SELECT 1 FROM borrowers WHERE cif_id = NEW.cif_id) THEN
            NEW.cif_id := NEW.cif_id || '-' || upper(substr(replace(NEW.id::text, '-', ''), 1, 6));
        END IF;
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS borrowers_assign_cif_id ON borrowers;
CREATE TRIGGER borrowers_assign_cif_id
    BEFORE INSERT ON borrowers
    FOR EACH ROW
    EXECUTE FUNCTION assign_borrower_cif_id();

-- The CIF ID is permanent once assigned.
CREATE OR REPLACE FUNCTION keep_borrower_cif_id()
RETURNS TRIGGER AS $$
BEGIN
    NEW.cif_id := OLD.cif_id;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS borrowers_keep_cif_id ON borrowers;
CREATE TRIGGER borrowers_keep_cif_id
    BEFORE UPDATE OF cif_id ON borrowers
    FOR EACH ROW
    EXECUTE FUNCTION keep_borrower_cif_id();

ALTER TABLE borrowers ALTER COLUMN cif_id SET NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS idx_borrowers_cif_id ON borrowers(cif_id);
