-- Задачи контура в PostgreSQL (#1531): задачи, комментарии, ревизии тел,
-- сессии слотов, журнал событий, цели. Один инстанс с вики (#2216).

CREATE SEQUENCE IF NOT EXISTS tasks_number_seq;

CREATE TABLE tasks (
    number bigint PRIMARY KEY,
    project text NOT NULL,
    title text NOT NULL,
    status text NOT NULL,
    kind text,
    priority text NOT NULL DEFAULT '',
    complexity text NOT NULL DEFAULT 'regular',
    automerge boolean NOT NULL DEFAULT false,
    direct boolean NOT NULL DEFAULT false,
    depth text NOT NULL DEFAULT 'full',
    branch text,
    pr_url text,
    closed_at timestamptz,
    prev_status text,
    body text NOT NULL DEFAULT '',
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX tasks_project_status ON tasks (project, status);
CREATE UNIQUE INDEX tasks_title_unique ON tasks (project, title)
    WHERE status <> 'Deleted';

CREATE TABLE task_comments (
    id bigserial PRIMARY KEY,
    node_id text NOT NULL UNIQUE,
    number bigint NOT NULL REFERENCES tasks(number),
    actor_kind text NOT NULL DEFAULT 'agent',
    actor_ref text,
    body text NOT NULL,
    reply_to bigint,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX task_comments_number_created ON task_comments (number, id);

CREATE TABLE task_body_revisions (
    id bigserial PRIMARY KEY,
    number bigint NOT NULL REFERENCES tasks(number),
    editor text NOT NULL DEFAULT '',
    content text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX task_body_revisions_number_id ON task_body_revisions (number, id DESC);

CREATE TABLE task_sessions (
    id bigserial PRIMARY KEY,
    number bigint NOT NULL REFERENCES tasks(number),
    slot text NOT NULL,
    session_id text NOT NULL,
    claimed_at timestamptz NOT NULL DEFAULT now(),
    cleared_at timestamptz
);

CREATE INDEX task_sessions_current ON task_sessions (number, slot, id DESC)
    WHERE cleared_at IS NULL;

CREATE TABLE task_events (
    id bigserial PRIMARY KEY,
    number bigint,
    actor_kind text NOT NULL DEFAULT 'agent',
    actor_ref text,
    op text NOT NULL,
    payload jsonb NOT NULL DEFAULT '{}'::jsonb,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX task_events_number_id ON task_events (number, id DESC);

CREATE TABLE goals (
    id bigint PRIMARY KEY,
    project text NOT NULL,
    title text NOT NULL,
    body text NOT NULL DEFAULT '',
    status text NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'closed')),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
