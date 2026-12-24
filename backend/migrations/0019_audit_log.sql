-- Who did what, and when. Users, libraries and books are named as they were at
-- the time and without foreign keys, so that entries outlive them.
CREATE TABLE audit_log (
    id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    at          timestamptz NOT NULL DEFAULT now(),
    -- Missing when nobody was signed in, as for a failed sign-in.
    actor_id    uuid,
    actor       text,
    action      text NOT NULL,
    outcome     text NOT NULL CHECK (outcome IN ('success', 'refused', 'failed')),
    library_id  uuid,
    target_kind text,
    target_id   uuid,
    target      text,
    details     jsonb NOT NULL DEFAULT '{}'
);
CREATE INDEX idx_audit_log_at ON audit_log (at);
CREATE INDEX idx_audit_log_library ON audit_log (library_id, id DESC);

-- Entries are only ever added, then removed after the retention period. This
-- guards against mistakes in the application, not against the owner of the
-- database.
CREATE FUNCTION audit_log_is_append_only() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' AND current_setting('rayonne.audit_retention', true) = 'on' THEN
        RETURN NULL;
    END IF;
    RAISE EXCEPTION 'the audit log cannot be changed';
END $$;
CREATE TRIGGER audit_log_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON audit_log
    FOR EACH STATEMENT EXECUTE FUNCTION audit_log_is_append_only();
