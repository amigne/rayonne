-- Turning TOTP on takes two steps: the pending secret only becomes `totp_secret`, the
-- second factor in use, once a first code has been checked.
ALTER TABLE users ADD COLUMN totp_pending_secret text;
