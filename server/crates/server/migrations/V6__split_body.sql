-- Тело задачи расщепляется на постановку и итог (#2373): монолитная
-- колонка body заменяется парой явных полей. Бэкфилл: секция «## Итог»
-- (до следующего заголовка H2 или конца) уходит в itog, остаток — в
-- postanovka; заголовок секции в постановку не попадает. Тела без
-- секции получают itog='' и postanovka=тело как есть.
-- IF NOT EXISTS: повторный прогон после сбоя на середине дочищает хвост.
-- Экстракция — позиционная (strpos), без regex-lookahead: PG ARE его
-- в этой форме не держит (первый прогон пал на \z, второй уводил захват
-- до конца строки).

ALTER TABLE tasks ADD COLUMN IF NOT EXISTS postanovka text NOT NULL DEFAULT '';
ALTER TABLE tasks ADD COLUMN IF NOT EXISTS itog text NOT NULL DEFAULT '';

WITH calc AS (
    SELECT
        number,
        body,
        CASE
            WHEN body LIKE '## Итог' || chr(10) || '%'
                OR body LIKE '## Итог %'
                OR body = '## Итог'
            THEN 0
            WHEN strpos(body, chr(10) || '## Итог' || chr(10)) > 0
                OR strpos(body, chr(10) || '## Итог ') > 0
            THEN LEAST(
                NULLIF(strpos(body, chr(10) || '## Итог' || chr(10)), 0),
                NULLIF(strpos(body, chr(10) || '## Итог '), 0)
            )
            ELSE -1
        END AS hpos
    FROM tasks
), placed AS (
    SELECT
        number,
        body,
        hpos,
        CASE
            WHEN hpos < 0 THEN NULL
            WHEN strpos(substring(body FROM hpos + 1), chr(10)) = 0
                THEN length(body) + 1
            ELSE hpos + strpos(substring(body FROM hpos + 1), chr(10)) + 1
        END AS cstart
    FROM calc
), ranged AS (
    SELECT
        *,
        CASE
            WHEN cstart IS NULL THEN NULL
            WHEN strpos(substring(body FROM cstart), chr(10) || '## ') > 0
                THEN cstart + strpos(substring(body FROM cstart), chr(10) || '## ') - 1
            ELSE NULL
        END AS npos
    FROM placed
)
UPDATE tasks t SET
    itog = CASE
        WHEN r.hpos < 0 THEN ''
        ELSE btrim(
            substring(r.body FROM r.cstart
                      FOR (COALESCE(r.npos, length(r.body) + 1) - r.cstart)),
            chr(10) || chr(13) || ' ' || chr(9)
        )
    END,
    postanovka = CASE
        WHEN r.hpos < 0 THEN t.body
        ELSE btrim(
            (CASE WHEN r.hpos > 0 THEN substring(r.body FROM 1 FOR r.hpos - 1) ELSE '' END)
            || COALESCE(substring(r.body FROM r.npos + 1), ''),
            chr(10) || chr(13)
        )
    END
FROM ranged r
WHERE r.number = t.number;

ALTER TABLE tasks DROP COLUMN IF EXISTS body;
