-- Columns needed so data the frontend collects is actually stored.

-- Borrowers: branch assignment and the extra onboarding (KYC) details.
ALTER TABLE borrowers
    ADD COLUMN IF NOT EXISTS branch_id UUID REFERENCES branches(id) ON DELETE SET NULL,
    ADD COLUMN IF NOT EXISTS gender VARCHAR(20),
    ADD COLUMN IF NOT EXISTS id_type VARCHAR(50),
    ADD COLUMN IF NOT EXISTS id_expiry_date DATE,
    ADD COLUMN IF NOT EXISTS state VARCHAR(100),
    ADD COLUMN IF NOT EXISTS postal_code VARCHAR(20),
    ADD COLUMN IF NOT EXISTS occupation VARCHAR(100),
    ADD COLUMN IF NOT EXISTS employment_type VARCHAR(50),
    ADD COLUMN IF NOT EXISTS monthly_income NUMERIC(15,2),
    ADD COLUMN IF NOT EXISTS emergency_contact_name VARCHAR(150),
    ADD COLUMN IF NOT EXISTS emergency_contact_phone VARCHAR(50),
    ADD COLUMN IF NOT EXISTS emergency_contact_relationship VARCHAR(50);

CREATE INDEX IF NOT EXISTS idx_borrowers_branch ON borrowers(branch_id);

-- Loan products: the user-facing product code (e.g. PROD-001).
ALTER TABLE loan_products ADD COLUMN IF NOT EXISTS code VARCHAR(50);

-- Documents: document category and the uploaded file itself. Files are stored
-- in the database because the hosting platform's disk is not persistent.
ALTER TABLE documents
    ADD COLUMN IF NOT EXISTS doc_type VARCHAR(50) NOT NULL DEFAULT 'Other',
    ADD COLUMN IF NOT EXISTS file_data BYTEA;

-- Pre-qualified credit limit shown at the end of onboarding.
INSERT INTO system_settings (key, value, type, category, description, editable) VALUES
('default_loan_limit', '5000000', 'number', 'Loan', 'Default pre-qualified credit limit offered to newly onboarded customers', true)
ON CONFLICT (key) DO NOTHING;

-- Log of generated reports (drives the reporting KPIs and "last generated").
CREATE TABLE IF NOT EXISTS report_runs (
    id UUID PRIMARY KEY DEFAULT uuid_generate_v4(),
    report_id VARCHAR(50) NOT NULL,
    status VARCHAR(20) NOT NULL CHECK (status IN ('Success', 'Failed')),
    row_count INT NOT NULL DEFAULT 0,
    generated_by VARCHAR(255),
    error TEXT,
    created_at TIMESTAMP WITH TIME ZONE DEFAULT CURRENT_TIMESTAMP NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_report_runs_report ON report_runs(report_id, created_at DESC);
