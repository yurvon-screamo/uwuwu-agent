-- Последовательность id целей (#1531 ревью Common-4): глобальный PK goals
-- не должен пересекаться между проектами при создании из UI.
CREATE SEQUENCE IF NOT EXISTS goals_id_seq;
SELECT setval('goals_id_seq', COALESCE((SELECT max(id) FROM goals), 0) + 1, false);
