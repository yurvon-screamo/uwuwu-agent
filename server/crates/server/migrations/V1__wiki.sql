CREATE TABLE wiki_docs (
    slug text PRIMARY KEY,
    content text NOT NULL,
    doc_hash text NOT NULL CHECK (doc_hash ~ '^[0-9a-f]{40}$'),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE wiki_doc_revisions (
    id bigserial PRIMARY KEY,
    rev text NOT NULL UNIQUE,
    slug text NOT NULL,
    op text NOT NULL CHECK (op IN ('import', 'write', 'append', 'delete')),
    rev_before text,
    rev_after text,
    content text,
    message text NOT NULL DEFAULT '',
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX wiki_doc_revisions_slug_id ON wiki_doc_revisions (slug, id DESC);

CREATE TABLE db_meta (
    key text PRIMARY KEY,
    value text
);
