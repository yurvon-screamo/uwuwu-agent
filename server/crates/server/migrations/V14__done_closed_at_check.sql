-- Инвариант closed_at ⇔ status='Done' на носителе (#2495): колонка
-- status канонична (слово владельца 15.12.2026), closed_at — производный
-- признак Done. Свип расщеплённых строк в колонку (Done без даты —
-- бэкфилл из updated_at, прочие теряют дату), затем CHECK: фантом
-- «список по колонке, гард по дате» невозможен конструкцией носителя.

UPDATE tasks SET closed_at = NULL
WHERE status <> 'Done' AND closed_at IS NOT NULL;

UPDATE tasks SET closed_at = COALESCE(closed_at, updated_at, now())
WHERE status = 'Done' AND closed_at IS NULL;

ALTER TABLE tasks
    ADD CONSTRAINT tasks_done_closed_at_invariant
    CHECK ((status = 'Done') = (closed_at IS NOT NULL));
