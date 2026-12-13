-- Инвариант closed_at ⇔ status='Done' (#2410): строки, вернувшиеся из
-- Done обычным переходом, остались с заполненным closed_at — гард
-- чтения (w_row_status) видел их Done и резал любой выход из NA.
-- Свип: неживым статусам closed_at чистим, Done без даты — бэкфилл
-- из updated_at. NA с prev_status вне resume-множества (Done/Deleted —
-- «источник» невалиден для возврата по ответу) — prev_status=NULL:
-- работает легаси-фолбэк resume-набора в гарде и пикере UI.

UPDATE tasks SET closed_at = NULL
WHERE status <> 'Done' AND closed_at IS NOT NULL;

UPDATE tasks SET closed_at = COALESCE(closed_at, updated_at, now())
WHERE status = 'Done' AND closed_at IS NULL;

UPDATE tasks SET prev_status = NULL
WHERE status = 'Needs attention' AND prev_status IN ('Done', 'Deleted');
