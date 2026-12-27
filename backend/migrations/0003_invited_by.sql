-- Who made an invitation, which only counts while they may still make it.
ALTER TABLE invitations
    ADD COLUMN IF NOT EXISTS invited_by uuid REFERENCES users(id) ON DELETE CASCADE;
