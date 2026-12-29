# Factory task body templates

A task body — the issue body of the «Задачи <Proj>» kanban (uwuwu-hub).
The factory does not parse the body: the agent reads it itself (`uwuwu_task_get`), the spawn prompt carries
only the task's data. The analyst reworks a request body per the skeleton of the matching type —
this document is its elaboration standard (frame proportionality: a light task — a light skeleton).
Body sections themselves stay Russian: task bodies are user-facing content the owner reads and writes
(the same carrier-noun class as the board columns).

## Format rules (mandatory)

- **Markdown must survive the round-trip of the issue body**: headings `##`, lists, bold.
  No HTML and no wiki syntax `[[ ]]` — the issue body is raw GitHub markdown.
  Diagrams — mermaid in the issue body (GitHub renders it natively) or a picture asset;
  the `visual-diagrams` skill. Images/files — attachments via `attachment_put` (#2374): an eternal
  URL and a link in the text; evidence screenshots — only eternal attachment URLs or repo-committed
  snapshots by path, never a signed `blob_put` URL with a TTL; an expired non-evidence link —
  re-sign via `blob_get` and replace in the carrier.
- **No paired tildes outside code spans** in markdown fields of bodies and comments: on the hub a pair of tildes is
  GitHub strikethrough syntax — an accidental pair in a paragraph (`~30K`, `~250K`) silently changes
  how the text looks. Approximations — `≈` or «около», examples
  with a tilde — only in code spans.
- **No H1 in the body content**: the doc name already renders as a heading, `# {title}` is imported by the core
  as a real heading block — the export gets a duplicate H1.
- **Comments are not a body section**: `uwuwu_task_comment` writes real issue comments,
  they are not written into the body; a full body replacement does not touch them — that is the decision history
  (review verdicts, owner replies).
- **Agent comments are posted by the server under its GH token** — the same account as the owner's user
  comments in the UI: indistinguishable by author.

## Section canon

The order is fixed by type. Optional sections do not breed empty stubs.

- **feature** and every type of its pipeline (docs, other, refactoring, qa, infrastructure):
  `## Итог` (the first section; appears at the finish, written by the developer and updated on their
  rounds; not part of the create skeleton) → `## Постановка` (context → what to do) →
  `## План` (at the finish — `## Решение`) → `## Юзкейсы` (opt.) → `## Сиквенсы` (opt.) →
  `## Проверка` (required) → `## Отчёт инженера` (the final section) → `## Смежное` (opt.).
  A docs-only finish (edits only in uwuwu docs) is legal: no PR, the PR cell = the wiki artifact URL.
  For `## Смежное`, read the neighbour's order formulation with a live `uwuwu_task_get` and quote it
  verbatim. Write «порядок зафиксирован в телах обеих строк» only after editing the second body or
  with a link to one coordination comment on both rows.
- **spike**: `## Итог` → `## Контекст` → `## Варианты` → `## Вывод` → `## Границы`.
  Итог — a header digest, Вывод — the details with evidence; no duplicated roles.
  The finish — the Needs attention status; follow-up tasks are opened by the board owner.
- **bug**: `## Итог` → `## Сценарий (BDD)` → `## Красный тест` → `## Причина` → `## Фикс` →
  `## Профилактика`. TDD discipline: the red test first; it did not reproduce — stop and ask the owner.

**Requirement records**: the analyst puts US/UC/NFT records in `## Постановка` as a table
(local ID · frame · source). Each record carries a source: (а) a verbatim owner quote covering
the formulation; (б) a link to an existing spec record — no duplicate minted; (в) a canon doc
with the canon mark when derived. Local IDs — Latin (US-1, UC-2, NFT-3); the dreamer assigns
global IDs at transfer; IDs are not reused, withdrawn records remain. Bug/spike — no records;
docs/other/refactoring/qa/infrastructure — records only when the task carries a new or
changed requirement. Direct/fast-track rows: the session formulates records from the owner's
verbatim order (source = the order itself). A record without a source is invalid.
Rows that left analytics before this rule go as is — a missing records table is not a defect.

**Отчёт инженера** — the final H2 section: a short checklist — what is done, how it was checked
(command → result), rollback and risks, flags. The template is below; no other report canon exists.

## Anti-patterns (the body is a clean draft, not a log)

- Conversational inserts («я посмотрел…», «ок, поправлю») — impersonal form.
- Progress logs: turn progress — kanban statuses and comments, not the body.
- Duplicate sections; appending paragraphs at the bottom without re-reading the whole.
- Live counters — «Как проверено» names the verdict on a named commit («на `abc1234` — `cargo test --workspace` зелёный, 344 passed»): the number is a fact of that state, not a promise of a live digit; a number does not move without a new commit.

## Template: the «Итог» section (the final header, all types)

A digest for whoever opened the task: it points to details, not repeats them.

```markdown
## Итог

**Что сделано:** <1–2 предложения — суть>
**Где живёт:** <PR, вики-артефакты, конфиги/миграции>
**Как проверено:** <итог self-check + вердикты ревью/теста кратко>
**Компромиссы/флаги:** <или «нет»>
**Детали:** <указатели: секции тела, ключевые треды>
```

A result that depends on a prod-config value or another switch staying off after the merge:
«Итог» starts with the line «В проде не действует до <действие>» and names the switch-on row
(type infrastructure) — or the owner's word why it is not filed (uwuwu#3321).

On a clean pass path the verification line stays «в тестировании» — the test verdict lives
in a comment next to it; the body is not a log, «Итог» is updated only by the developer on their rounds.

## Template: a feature task

```markdown
## Постановка

<контекст → что сделать; ссылки на доки и ADR>

<таблица записей требований: локальный ID · рамка · источник · класс — (а) цитата
владельца / (б) существующая запись спеки / (в) канон-док; у записи, покрытой
цитатой частично, пометки по частям (интерпретация / вывод из <doc>)>

## План

<скелет Design-стадии feature: контекст/источники → срезы с зависимостями → контракты
(типы/сигнатуры/API) → критерии приёмки (гиркин-сценарии) → стратегия верификации,
независимая от исполнителя; в финале секция перерастает в «Решение». При общих файлах со
смежной живой строкой — таблица «файл → кто что правит»: что меняю я / что меняет сосед,
статус соседа со штампом времени; порядок — симметричное правило «второй по мержу ребейзит»,
ни одна строка не объявляется первой. Выход только при зависимости: твоя часть готова, а мерж
запрещён до мерджа смежной строки — вопрос владельцу (Needs attention), не ожидание>

## Проверка

<исполняемое: команды, тесты, живой прогон>
```

## Template: a spike task (research)

For tasks whose result is a conclusion and a recommendation, not a feature.
The Design stage: the spike plan lives in a `## План` section — right after `## Контекст`
(hypothesis → what counts as the answer → how we verify → research boundaries); at the finish
the plan goes away, the body moves to the report skeleton below.

```markdown
## Контекст

<что проверяем и зачем>

## Варианты

<что рассматривали: суть → плюсы/минусы/замеры; сравнение — таблица>

## Вывод

<рекомендация + доказательства: «путь A, потому что …»>

## Границы

<что НЕ исследовано и почему; где вывод не действует>
```

## Template: a bug task (TDD)

The Design stage: the bug plan lives in a `## План` section — right after `## Сценарий (BDD)`
(the reproduction scenario → the red-test plan → the expected mechanism); the red test
is mandatory before code. The finish — the skeleton below.

```markdown
## Сценарий (BDD)

Сценарий: <название>
  Дано <состояние мира>
  Когда <действие>
  Тогда <ожидание>  # факт: <что было на самом деле>

## Красный тест

<имя теста, который воспроизводит; не воспроизвёлся на стенде → детали окружения>

## Причина

<механизм: почему система так себя вела>

## Фикс

<что изменилось; красный тест теперь зелёный>

## Профилактика

<как класс бага закрыт: тест/инвариант/линтер>
```

## Template: the «Отчёт инженера» section

The final section of a feature body. Four points, no H3/H4 template, no duplicated prose:

```markdown
## Отчёт инженера

- **Что сделано:** <суть дельты>
- **Как проверено:** <команда → вывод; запущенные проверки>
- **Откат и риски:** <что ломается при откате, что остаётся не покрытым>
- **Флаги:** <неочевидные решения, расхождения, вопросы>
```

A claim about git state or a check result needs the command and its output in the same session:
without them the claim is not evidence.
