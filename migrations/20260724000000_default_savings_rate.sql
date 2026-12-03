-- One default interest rate for new savings accounts, used by both the Savings
-- module and onboarding (they had drifted apart: 2.5% vs 3.5%). 3.5% is what
-- onboarded customers have been getting. Editable under Settings.
INSERT INTO system_settings (key, value, type, category, description, editable) VALUES
('default_savings_interest_rate', '3.5', 'number', 'Savings', 'Default annual interest rate (%) for new savings accounts, including those opened during onboarding', true)
ON CONFLICT (key) DO NOTHING;
