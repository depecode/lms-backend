-- The initial seed stored a placeholder value that was not a valid bcrypt hash,
-- so the documented admin password never verified. Replace it with a real
-- bcrypt hash of 'password123'. Only touches the row if it still holds the
-- original placeholder, so a password that has since been changed is left alone.
UPDATE users
SET password_hash = '$2a$12$JO16pPtKnUx34e08.JOfi.O9tPNudAXsxbuZupn469cDsqHIgf44u'
WHERE email = 'admin@lmspro.com'
  AND password_hash = '$2b$12$K38ZfB2d2e1B6X1B8mDqIe2621C4G7xV9aTjG8nF3nE5sY9tNfK6G';
