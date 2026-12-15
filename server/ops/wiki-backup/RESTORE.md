# Восстановление PostgreSQL из бэкапа (uwuwu#2276)

Точка восстановления — время дампа: ежедневный `pg_dump` custom-форматом
всей базы в blob-бакет Tigris, префикс `backups/uwuwu-pg/`, рядом
`.meta.json` со счётчиками `wiki_docs` / `wiki_doc_revisions` / `tasks`
на момент дампа. Данных `search_chunks` и `search_meta` в дампе нет
(схемы пустые): поиск честно перестраивается `semantic-sync` после
подъёма сервера, холодное окно поиска — по Деплойменту.

Разрушающие шаги (DROP DATABASE, откат предыдущим дампом) — только по
слову владельца на момент восстановления.

## Основная процедура: in-place на том же сервисе Postgres

Общие обозначения для всех шагов (env `DATABASE_URL`, `UWUWU_S3_*`
экспортированы в окружение оператора; значения не печатать):

```sh
ENDPOINT_HOST="${UWUWU_S3_ENDPOINT#*://}"; ENDPOINT_HOST="${ENDPOINT_HOST%%/*}"
BASE_URL="https://${UWUWU_S3_BUCKET}.${ENDPOINT_HOST}"
SIGV4="aws:amz:${UWUWU_S3_REGION}:s3"
s3get() { curl --aws-sigv4 "$SIGV4" --user "${UWUWU_S3_ACCESS_KEY}:${UWUWU_S3_SECRET}" \
  -H 'x-amz-content-sha256: UNSIGNED-PAYLOAD' --fail -o "$2" "$1"; }
# вызов: s3get "${BASE_URL}/backups/uwuwu-pg/<ключ>" <локальный_файл>
```

0. Скачать выбранный дамп с его `.meta.json` и проверить ДО любых
   разрушающих шагов — битый файл должен вскрыться здесь, а не после DROP:

   ```sh
   DUMP_KEY="backups/uwuwu-pg/uwuwu-pg-<дата>.dump"
   s3get "${BASE_URL}/${DUMP_KEY}" restore.dump
   s3get "${BASE_URL}/${DUMP_KEY%.dump}.meta.json" restore.meta.json
   test "$(sha256sum restore.dump | awk '{print $1}')" = "$(jq -r .sha256 restore.meta.json)"
   pg_restore --list restore.dump >/dev/null
   ```

   Оба `test`/`pg_restore --list` обязаны пройти; дальше — только при
   совпадении sha256 и читаемом TOC.
1. Остановить cron-сервис `wiki-backup` на время восстановления —
   иначе расписание `15 3 * * *` UTC даст дамп посреди DROP.
2. Остановить сервис `uwuwu-server`.
3. Аварийный дамп текущей базы в тот же префикс ключом
   `backups/uwuwu-pg/emergency-<timestamp>.dump` (ключ вне шаблона
   ретеншена, фоновый проход его не тронет):

   ```sh
   pg_dump "$DATABASE_URL" -Fc \
     --exclude-table-data=search_chunks --exclude-table-data=search_meta \
     -f emergency.dump
   curl --aws-sigv4 "$SIGV4" --user "${UWUWU_S3_ACCESS_KEY}:${UWUWU_S3_SECRET}" \
     -H 'x-amz-content-sha256: UNSIGNED-PAYLOAD' \
     -H 'Content-Type: application/octet-stream' \
     --data-binary @emergency.dump -X PUT --fail \
     "${BASE_URL}/backups/uwuwu-pg/emergency-$(date -u +%Y%m%dT%H%M%SZ).dump"
   ```

4. Отрезать подключения и пересоздать базу. DROP/CREATE исполняется
   из maintenance-БД `postgres`, не из целевой: подключение через
   `DATABASE_URL` сидит внутри самой сносимой базы и DROP не даст.
   ADMIN_URL — тот же URL с именем базы, заменённым на `postgres`:

   ```sh
   ADMIN_URL="${DATABASE_URL%/*}/postgres"
   DB_NAME="${DATABASE_URL##*/}"; DB_NAME="${DB_NAME%%\?*}"
   psql "$ADMIN_URL" -v ON_ERROR_STOP=1 \
     -c "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = '${DB_NAME}' AND pid <> pg_backend_pid();" \
     -c "DROP DATABASE \"${DB_NAME}\";" \
     -c "CREATE DATABASE \"${DB_NAME}\";"
   ```
5. Восстановить выбранный дамп:

   ```sh
   pg_restore --no-owner --dbname="$DATABASE_URL" restore.dump
   ```
6. Сверить счётчики восстановленной базы (`wiki_docs`,
   `wiki_doc_revisions`, `tasks`) со счётчиками `.meta.json` этого
   дампа — строгое равенство: метаданные сняты тем же снимком, что и
   дамп (D3 в теле #2276). Выборочно: `doc_hash` дока равен первым
   40 hex sha256(content).
7. Поднять сервис `uwuwu-server`. Миграции no-op по `schema_history`
   из дампа; поиск перестраивается semantic-sync.
8. Вернуть cron-сервис `wiki-backup` в работу.

Нюанс `db_meta`: внутри дампа `backup.*` отстают на один проход —
`backup.last_ok` в восстановленной базе это предыдущий успешный
запуск до этого дампа. Первый плановый проход перепишет; отставанием
простоя не трактуется.

## Откат при расхождении

Пока сервер остановлен и счётчики не сошлись — боевой базы ещё нет:
восстанавливается предыдущий дамп шагами 4–6. Аварийный дамп из шага 3
лежит ключом `emergency-*`; он — последний образ до-восстановительной
базы, его можно вернуть теми же шагами.

## Запасной вариант: свежая база + переключение

Создать отдельную БД, `pg_restore` туда, сверить счётчики, переключить
`DATABASE_URL` сервиса `uwuwu-server` на неё. Живой `DATABASE_URL` —
reference на сервис Postgres; буквальный URL в обход reference хуже
для операционки, поэтому это запасная строка, не основной путь.

## Чего дамп не покрывает

Файлы volume `/data` (`oauth-clients.json`, `oauth-tokens.redb`,
`secrets.redb`) в дамп базы не входят. При живой in-place процедуре
volume не трогается и файлы переживают восстановление базы; при
потере самого volume они теряются независимо от дампа.
