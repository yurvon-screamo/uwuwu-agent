-- Нативные вложения задач и комментариев (#2374): метаданные в
-- PostgreSQL, байты — в том же бакете Tigris через порт BlobStore.
-- Вечный URL /attachments/<uuid> отдаёт сервер без подписи и TTL.
-- Номер V10 по координации с #2399/PR #743 (V9 занята каналами
-- комментариев; второй по мержу перенумеровывает свою миграцию).

CREATE TABLE attachments (
    id uuid PRIMARY KEY,
    blob_key text NOT NULL,
    project text NOT NULL,
    task_number bigint NULL REFERENCES tasks(number),
    comment_id bigint NULL REFERENCES task_comments(id),
    filename text NOT NULL,
    content_type text NOT NULL,
    size bigint NULL,
    sha256 text NULL,
    state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'ready')),
    created_by text NOT NULL DEFAULT '',
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX attachments_task_number ON attachments (task_number)
    WHERE task_number IS NOT NULL;
