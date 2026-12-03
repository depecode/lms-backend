-- The company profile and company_name setting were seeded with a made-up
-- company ("LMS Pro Africa Ltd", RC-1298471, a Lekki address, a CBN licence
-- number...). The company is CENTURY SOLUTIONS; its registration, licence and
-- contact details are not known yet, so they are cleared rather than invented.
-- Only rows still holding the sample values are changed, so details entered in
-- Settings → Company Profile are never overwritten.

UPDATE company_profile SET
    name = 'CENTURY SOLUTIONS',
    registration_number = '',
    website = NULL,
    phone = '',
    email = '',
    address = '',
    city = '',
    state = NULL,
    zip_code = NULL,
    tax_id = NULL,
    license_number = NULL,
    license_expiry_date = NULL,
    updated_at = CURRENT_TIMESTAMP
WHERE name = 'LMS Pro Africa Ltd' AND registration_number = 'RC-1298471';

UPDATE system_settings SET value = 'CENTURY SOLUTIONS'
WHERE key = 'company_name' AND value = 'LMS Pro Africa Ltd';
