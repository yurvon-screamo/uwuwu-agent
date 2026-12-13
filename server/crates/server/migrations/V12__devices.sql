-- Реестр устройств контура (#2415): машины-узлы с именем,
-- конфигурацией строкой и меткой последнего видения. Статус
-- «онлайн» не хранится: вычисляется сервером из last_seen_ms
-- (окно свежести — константа обработчиков).
-- Номер V12: V11 занята каналами комментариев (#2399, уже в мастере).

CREATE TABLE devices (
    id bigserial PRIMARY KEY,
    name text NOT NULL UNIQUE,
    spec text NOT NULL,
    last_seen_ms bigint NOT NULL
);
