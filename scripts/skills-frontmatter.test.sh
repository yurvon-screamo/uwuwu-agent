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

# Строгий парс первого fm-блока (между первой и второй ---). pipefail ловит
# отказ парсера даже при успешном awk.
fm_ok() {
  awk 'BEGIN{n=0} /^---$/{n++; next} n==1' "$1" \
    | python3 -c 'import sys, yaml; yaml.safe_load(sys.stdin.read())' 2>/dev/null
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
