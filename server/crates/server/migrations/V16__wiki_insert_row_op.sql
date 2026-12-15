-- Атомарная вставка строки таблицы (#2614): ревизия вставки пишется с
-- op 'insert_row' — чек-constraint V1 расширяется тем же списком.

ALTER TABLE wiki_doc_revisions
    DROP CONSTRAINT wiki_doc_revisions_op_check;

ALTER TABLE wiki_doc_revisions
    ADD CONSTRAINT wiki_doc_revisions_op_check
    CHECK (op IN ('import', 'write', 'append', 'delete', 'insert_row'));
