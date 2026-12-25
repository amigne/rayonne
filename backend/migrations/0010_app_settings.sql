-- Settings that the global administrator changes without a restart. Values that are not
-- secret are stored as they are (`value`). Secrets, such as API keys, are encrypted with
-- the master key (`value_enc`, AES-256-GCM), and the API never gives them back.
CREATE TABLE app_settings (
    key        text PRIMARY KEY,
    value      text,
    value_enc  bytea,
    updated_at timestamptz NOT NULL DEFAULT now()
);
