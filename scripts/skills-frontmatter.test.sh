#!/usr/bin/env bash
# skills-frontmatter.test.sh — строгий YAML-парс шапки каждого skills/*/SKILL.md (uwuwu#2152).
#
# Что пинит: frontmatter любого скилла каталога разбирается строгим парсером без
# ошибки. Регресс ровно этого класса — `hub: ` внутри plain scalar в description
# visual-diagrams — ломает парс; до правки тест красный на этом файле.
# Парсер — python3 + PyYAML, тот же, что в репро-команде задачи: новых зависимостей
# репо не добавляет, только системный интерпретатор, уже используемый в репро.
#
# Контроли с двух сторон: корректная шапка обязана пройти, дефектная («двоеточие
# + пробел» в plain scalar) — быть отвергнутой. Иначе тест может зеленить на
# сломанном парсере или пустом каталоге.
#
# Запуск: bash scripts/skills-frontmatter.test.sh   (сети не требует)
# Выход: 0 — все шапки зелёные и оба контроля сработали; 1 — есть провал.
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"

# Строгий парс шапки (#2224): файл обязан начинаться с `---`, блок между
# парой разделителей — непустой YAML-mapping. Без проверки формы пустой
# ввод и список проходили вакуумно (safe_load("") → None, exit 0).
fm_ok() {
  python3 - "$1" 2>/dev/null <<'PYEOF'
import sys

lines = open(sys.argv[1]).read().splitlines()
if not lines or lines[0] != "---":
    sys.exit(1)
try:
    end = lines.index("---", 1)
except ValueError:
    sys.exit(1)
block = "\n".join(lines[1:end])
if not block.strip():
    sys.exit(1)
import yaml

data = yaml.safe_load(block)
sys.exit(0 if isinstance(data, dict) and data else 1)
PYEOF
}

PASS=0; FAIL=0
ok()  { PASS=$((PASS+1)); echo "ok: $1"; }
bad() { FAIL=$((FAIL+1)); echo "FAIL: $1"; }

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

printf -- '---\nname: control\ndescription: good hub — dash, no defect\n---\n' > "$TMP/good.md"
if fm_ok "$TMP/good.md"; then
  ok "позитивный контроль: корректная шапка проходит"
else
  bad "позитивный контроль: корректная шапка отвергнута"
fi

printf -- '---\nname: control\ndescription: bad in uwuwu (hub: colon + space)\n---\n' > "$TMP/bad.md"
if fm_ok "$TMP/bad.md"; then
  bad "негативный контроль: дефектная шапка прошла"
else
  ok "негативный контроль: дефектная шапка отвергнута"
fi

# Классы вакуумного зелёного (#2224): нет шапки, пустой блок, не-mapping,
# текст перед первым разделителем — каждый обязан краснеть.
printf -- 'name: control\ndescription: no header at all\n' > "$TMP/no-header.md"
if fm_ok "$TMP/no-header.md"; then
  bad "негатив: файл без шапки прошёл"
else
  ok "негатив: файл без шапки отвергнут"
fi

printf -- '---\n---\nbody\n' > "$TMP/empty.md"
if fm_ok "$TMP/empty.md"; then
  bad "негатив: пустой блок шапки прошёл"
else
  ok "негатив: пустой блок шапки отвергнут"
fi

printf -- '---\n- one\n- two\n---\n' > "$TMP/list.md"
if fm_ok "$TMP/list.md"; then
  bad "негатив: список вместо mapping прошёл"
else
  ok "негатив: список вместо mapping отвергнут"
fi

printf -- '---\njust text\n---\n' > "$TMP/scalar.md"
if fm_ok "$TMP/scalar.md"; then
  bad "негатив: скаляр вместо mapping прошёл"
else
  ok "негатив: скаляр вместо mapping отвергнут"
fi

printf -- '---\n{}\n---\n' > "$TMP/emptydict.md"
if fm_ok "$TMP/emptydict.md"; then
  bad "негатив: пустой dict прошёл"
else
  ok "негатив: пустой dict отвергнут"
fi

printf -- 'текст перед шапкой\n---\nname: control\n---\n' > "$TMP/late.md"
if fm_ok "$TMP/late.md"; then
  bad "негатив: шапка не с первой строки прошла"
else
  ok "негатив: шапка не с первой строки отвергнута"
fi

# Пустой каталог — провал, а не вакуумный зелёный.
shopt -s nullglob
files=("$ROOT"/skills/*/SKILL.md)
if [ "${#files[@]}" -eq 0 ]; then
  bad "каталог скиллов пуст"
else
  for f in "${files[@]}"; do
    if fm_ok "$f"; then
      ok "$(basename "$(dirname "$f")"): frontmatter"
    else
      bad "$f: frontmatter"
    fi
  done
fi

echo "итог: $PASS ok, $FAIL fail"
[ "$FAIL" -eq 0 ]
