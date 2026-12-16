#!/usr/bin/env bash
# Merge-driver снимка size_limits (uwuwu#2465, гейт uwuwu#2333): при слиянии
# master в ветку PR снимок не конфликтует текстуально, если стороны изменили
# разные ключи. Драйвер делает 3-way merge снимков по ключам (%O/%A/%B):
# ключ изменён только одной стороной — берётся её значение; обе стороны
# установили ключ в одинаковое значение — оно; обе стороны изменили один
# ключ по-разному и ключ есть во всех трёх сторонах — сумма дельт
# ours + theirs − base, если она положительна (uwuwu#2655: класс боли
# пяти мержей #2608 — same-key рост одного файла обеими сторонами).
# Неверная сумма не ослабляет канон #2333: пин сравнивает снимок с фактом
# сканирования слитого дерева точно в обе стороны, поэтому неверная
# догадка — красный пин с рецептом bless и поименованной причиной, а
# тихий зелёный возможен только когда догадка равна факту.
#
# Почему не bless-скан дерева: git зовёт драйвер ДО мержа остальных файлов
# (проверено пробой на мини-репозитории 14.12.2026) — скан увидел бы
# до-мерж дерево, а не слитое. Снимок после этого драйвера равен скану
# слитого дерева, только если снимки обеих сторон самосогласованы с их
# деревьями; для same-key суммы — ещё и если правки исходника сошлись
# текстуально в разных местах (сумма дельт тогда равна факту).
# Исключения — выход 1, git оставляет конфликт человеку; все они громкие,
# тихого зелёного не возникает (fail-safe):
# - сумма дельт ключа ноль или отрицательна (рендерить нечего; отрицательное
#   значение в снимке дало бы панику разбора пина вместо рецепта bless);
# - ключ удалён одной стороной и изменён другой (дельта удаления неизвестна:
#   отсутствие в снимке значит «не выше канона», точного числа нет);
# - обе стороны добавили один ключ с разными значениями при пустой базе
#   (дельты нет — базы ключа нет);
# - битая схема снимка любой из сторон;
# - нет python3/tomllib;
# - сторона принесла рост дерева без bless (её снимок отстаёт от её дерева —
#   первый цикл #2411): склейка снимков о росте не знает, пин после чистого
#   мержа красный. Этот остаток — вариант 2 отдельной строкой;
# - обе стороны изменили один ключ в одинаковое значение, а дерево после
#   текстового мержа — сумма обеих правок: снимок позади дерева, пин красный;
# - сдвиг ordinal одноимённых функций одной стороной.
#
# Контракт git merge driver: аргументы %O %A %B %L %P, результат — в %A,
# exit 0 = чистый мерж. Конфиг ставит install-size-limits-driver.sh
# (task-env — при спавне row); без конфига git откатывается к текстовому
# конфликту (безопасный fallback).
set -u

if ! command -v python3 >/dev/null 2>&1; then
  echo "size-limits merge driver: нет python3 — конфликт оставлен человеку" >&2
  exit 1
fi

exec python3 - "$@" <<'PYEOF'
import sys

try:
    import tomllib
except ModuleNotFoundError:
    print("size-limits merge driver: нет tomllib (python >= 3.11) — конфликт", file=sys.stderr)
    sys.exit(1)

HEADER = (
    "# Сгенерировано пином size_limits (uwuwu#2333), не править руками.\n"
    "# Bless: UWUWU_SIZE_LIMITS_BLESS=1 cargo test -p uwuwu-server --test size_limits\n"
)


def is_int(v):
    return isinstance(v, int) and not isinstance(v, bool)  # bool — подкласс int


def load(path):
    with open(path, "rb") as fh:
        data = tomllib.load(fh)
    if not isinstance(data, dict) or set(data) - {"files", "functions"}:
        raise ValueError("неожиданная схема снимка")
    files = data.get("files", {})
    if not isinstance(files, dict) or not all(is_int(v) for v in files.values()):
        raise ValueError("неожиданная схема [files]")
    fns = {}
    for e in data.get("functions", []):
        if (
            not isinstance(e, dict)
            or set(e) != {"file", "name", "ordinal", "lines"}
            or not isinstance(e["file"], str)
            or not isinstance(e["name"], str)
            or not is_int(e["ordinal"])
            or not is_int(e["lines"])
        ):
            raise ValueError("неожиданная схема записи функции")
        key = (e["file"], e["name"], e["ordinal"])
        if key in fns:
            raise ValueError(f"дубль записи функции {key}")
        fns[key] = e["lines"]
    return files, fns


def merge3(base, ours, theirs, table):
    out, conflicts = {}, []
    for key in sorted(set(base) | set(ours) | set(theirs)):
        b, o, t = base.get(key), ours.get(key), theirs.get(key)
        if o == t:
            chosen = o
        elif o == b:
            chosen = t
        elif t == b:
            chosen = o
        elif b is not None and o is not None and t is not None and o + t - b > 0:
            # uwuwu#2655: same-key в трёх сторонах — сумма дельт. Неверная
            # догадка краснит пин снимка с рецептом bless (fail-safe #2333);
            # неположительный итог сюда не попадает и остаётся конфликтом.
            chosen = o + t - b
        else:
            conflicts.append(f"{table} {key}: снимок {b}, ветка {o}, master {t}")
            continue
        if chosen is not None:
            out[key] = chosen
    return out, conflicts


def quote(s):
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


def render(files, fns):
    lines = [HEADER + "[files]"]
    lines += [f"{quote(p)} = {n}" for p, n in sorted(files.items())]
    for (f, name, ordinal), n in sorted(fns.items()):
        lines += [
            "",
            "[[functions]]",
            f"file = {quote(f)}",
            f"name = {quote(name)}",
            f"ordinal = {ordinal}",
            f"lines = {n}",
        ]
    return "\n".join(lines) + "\n"


def main(argv):
    if len(argv) < 4:
        print("size-limits merge driver: жду %O %A %B %L %P", file=sys.stderr)
        return 1
    ancestor_p, ours_p, theirs_p = argv[1], argv[2], argv[3]
    try:
        b_files, b_fns = load(ancestor_p)
        o_files, o_fns = load(ours_p)
        t_files, t_fns = load(theirs_p)
    except Exception as e:  # битый снимок любой из сторон — конфликт, не гадание
        print(f"size-limits merge driver: снимок не разобран ({e}) — конфликт", file=sys.stderr)
        return 1
    files, c1 = merge3(b_files, o_files, t_files, "файл")
    fns, c2 = merge3(b_fns, o_fns, t_fns, "функция")
    conflicts = c1 + c2
    if conflicts:
        print("size-limits merge driver: ключ изменён обеими сторонами, нужен ручной bless:", file=sys.stderr)
        for c in conflicts[:20]:
            print(f"  {c}", file=sys.stderr)
        return 1
    with open(ours_p, "w", encoding="utf-8") as fh:
        fh.write(render(files, fns))
    return 0


sys.exit(main(sys.argv))
PYEOF
