-- Поля расщепления тела называются по-английски (#2373, слово владельца):
-- postanovka → statement, itog → result. Данные не трогаем, только имена.

ALTER TABLE tasks RENAME COLUMN postanovka TO statement;
ALTER TABLE tasks RENAME COLUMN itog TO result;
