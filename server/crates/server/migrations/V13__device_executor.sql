-- Исполнители как устройства реестра (#2475): url/is_default/enabled
-- на устройстве, привязка проектов отдельной таблицей, карты моделей
-- спавна — синглтон spawn_settings. Дефолт не больше одного (частичный
-- уникальный индекс). Сиды ниже переносят прод-состав из конфига
-- сервера на момент миграции: kisa (дефолт) и redmi (1xgames).
-- Карты — prod-значения [executor.model_aliases]/[executor.models]
-- из server/config.toml на 13.12.2026.

ALTER TABLE devices
    ADD COLUMN url text NOT NULL DEFAULT '',
    ADD COLUMN is_default boolean NOT NULL DEFAULT false,
    ADD COLUMN enabled boolean NOT NULL DEFAULT true;

CREATE UNIQUE INDEX devices_one_default
    ON devices(is_default) WHERE is_default;

CREATE TABLE device_projects (
    project text PRIMARY KEY,
    device_id bigint NOT NULL REFERENCES devices(id) ON DELETE RESTRICT
);

CREATE TABLE spawn_settings (
    id integer PRIMARY KEY CHECK (id = 1),
    aliases_json text NOT NULL,
    assignments_json text NOT NULL
);

INSERT INTO spawn_settings (id, aliases_json, assignments_json) VALUES (
    1,
    '{"flash":"meta/muse-ember-1.1#high","common":"meta/muse-ember-1.1#high","smart":"meta/muse-ember-1.1#max"}',
    '{"default":"common","developer":"flash","plan-reviewer":"smart","code-quality-reviewer":"smart","tester":"flash","test-reviewer":"smart","analyst":"common","analyst-reviewer":"common","dreamer":"flash"}'
);

-- kisa: фактический прод-адрес — релей Railway (env UWUWU_EXECUTOR_URL
-- перекрывал [executor].url в конфиге, см. Деплоймент); публичный
-- https://opencode.uwuwu.net остаётся запасным — правится в UI.
-- INSERT (не UPDATE): на чистой базе без готового kisa дефолт обязан
-- появиться миграцией, иначе роутер остался бы без дефолта (#2475 ревью).
INSERT INTO devices (name, spec, last_seen_ms, url, is_default, enabled)
VALUES (
    'kisa',
    'Основной узел контура',
    0,
    'http://relay.railway.internal:2335',
    true,
    true
)
ON CONFLICT (name) DO UPDATE
   SET url = EXCLUDED.url, is_default = true, enabled = true;

INSERT INTO devices (name, spec, last_seen_ms, url, is_default, enabled)
VALUES (
    'redmi',
    'Windows · второй узел контура',
    0,
    'http://relay.railway.internal:2336',
    false,
    true
)
ON CONFLICT (name) DO UPDATE
   SET url = EXCLUDED.url, enabled = true;

INSERT INTO device_projects (project, device_id)
SELECT '1xgames', id FROM devices WHERE name = 'redmi'
ON CONFLICT (project) DO NOTHING;
