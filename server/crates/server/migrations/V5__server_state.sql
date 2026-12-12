-- Состояние сервера в PostgreSQL (#2347 С4): секции прежнего state.json
-- строками (section, key) с типизированными serde-формами значений.
CREATE TABLE server_state (
    section text NOT NULL,
    key text NOT NULL DEFAULT '',
    value jsonb NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (section, key)
);
