-- Каналы комментариев (#2399): пользовательский канал отдельно,
-- рабочие — пары исполнитель+ревьювер по стадиям, системный — прочее.
-- Бэкфилл по actor_kind (UC-2): owner -> user; analyst/analyst-reviewer
-- -> analys; design/plan-reviewer -> design; developer/
-- code-quality-reviewer -> dev; tester/test-reviewer -> test;
-- system/unknown/agent/legacy и всё без пары -> system.
-- reply_to не трогается: цепочки тредов целы.

ALTER TABLE task_comments ADD COLUMN channel text NOT NULL DEFAULT 'system';

ALTER TABLE task_comments
    ADD CONSTRAINT task_comments_channel_check
    CHECK (channel IN ('user', 'analys', 'design', 'dev', 'test', 'system'));

UPDATE task_comments SET channel = CASE actor_kind
    WHEN 'owner' THEN 'user'
    WHEN 'analyst' THEN 'analys'
    WHEN 'analyst-reviewer' THEN 'analys'
    WHEN 'design' THEN 'design'
    WHEN 'plan-reviewer' THEN 'design'
    WHEN 'developer' THEN 'dev'
    WHEN 'code-quality-reviewer' THEN 'dev'
    WHEN 'tester' THEN 'test'
    WHEN 'test-reviewer' THEN 'test'
    ELSE 'system'
END;

CREATE INDEX task_comments_number_channel ON task_comments (number, channel, id);
