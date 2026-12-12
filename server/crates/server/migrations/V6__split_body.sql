-- Тело задачи расщепляется на постановку и итог (#2373): монолитная
-- колонка body заменяется парой явных полей. Бэкфилл: секция «## Итог»
-- (до следующего заголовка H2 или конца) уходит в itog, остаток — в
-- postanovka; заголовок секции в постановку не попадает. Тела без
-- секции получают itog='' и postanovka=тело как есть.

ALTER TABLE tasks ADD COLUMN postanovka text NOT NULL DEFAULT '';
ALTER TABLE tasks ADD COLUMN itog text NOT NULL DEFAULT '';

UPDATE tasks SET
    itog = COALESCE(
        substring(body from '(?:^|\n)## Итог[ \t]*\n(.*?)(?=\n## |\z)'),
        ''
    ),
    postanovka = ltrim(
        regexp_replace(
            body,
            '(?:^|\n)## Итог[ \t]*\n.*?(?=\n## |\z)',
            chr(10),
            'g'
        ),
        chr(10)
    );

ALTER TABLE tasks DROP COLUMN body;
