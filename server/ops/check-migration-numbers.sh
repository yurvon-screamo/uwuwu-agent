#!/usr/bin/env bash
# check-migration-numbers.sh — CI-гейт номера новой миграции (uwuwu#2488).
#
# Зачем: ветка задачи #2399 несла V9__comment_channels.sql, когда в проде уже
# был применён V10 (#2444). Git конфликта не увидел (разные имена), refinery
# отказал только на старте прода — crash-loop до ручной перенумерации.
# Гейт ловит разрыв на PR, до мержа и деплоя.
#
# Контракт:
#   вход    — базовая ветка аргументом $1 (по умолчанию origin/master;
#             CI передаёт origin/<github.base_ref> по образцу джобы changes);
#   максимум базы — номера файлов шаблона V<число>__<имя>.sql в каталоге
#             миграций на базовой ветке (git ls-tree, не рабочая копия);
#   проверяются — только добавленные в ветку файлы того же каталога
#             (git diff --diff-filter=A базы с HEAD, трёхточечный дифф);
#   отказ    — номер нового файла не выше максимума базы, дубль номера
#             внутри PR или .sql вне шаблона: громко, с именем файла,
#             максимумом базы и подсказкой следующего свободного номера.
#             Не-sql файлы refinery не берёт — гейт их пропускает.
#   без новых миграций — проход.
#
# Граница класса (NOTICED, гейт не ловит): гонка двух одновременных PR с одной
# следующей миграцией (каждый зелён против своей базы, встреча — на merge),
# переименование и правка содержимого уже применённой миграции (--diff-filter=A
# видит только добавления) — закрывается ребейзом перед мержем и правилом доков.
#
# Выход: 0 — проход; 1 — отказ гейта; 2 — ошибка окружения (не git, нет базы).
set -uo pipefail

BASE="${1:-origin/master}"
MIG_DIR="${MIGRATIONS_DIR:-server/crates/server/migrations}"
PATTERN='^V([0-9]+)__([^/]+)\.sql$'

fail_env() {
  echo "check-migration-numbers: $1" >&2
  exit 2
}

git rev-parse --is-inside-work-tree >/dev/null 2>&1 || fail_env "не git-репозиторий"
git rev-parse --verify --quiet "$BASE^{commit}" >/dev/null \
  || fail_env "базовая ссылка не найдена: $BASE (нужен fetch-depth: 0)"

# Максимум базы: только файлы шаблона на базовой ветке.
base_max=0
while IFS= read -r path; do
  name="${path##*/}"
  if [[ "$name" =~ $PATTERN ]]; then
    n=$((10#${BASH_REMATCH[1]}))
    [ "$n" -gt "$base_max" ] && base_max=$n
  fi
done < <(git ls-tree -r --name-only "$BASE" -- "$MIG_DIR")

added="$(git diff --name-only --diff-filter=A "$BASE...HEAD" -- "$MIG_DIR")"
if [ -z "$added" ]; then
  echo "check-migration-numbers: новых миграций нет (база $BASE, максимум V$base_max) — проход"
  exit 0
fi

declare -A seen=()
problems=()
new_numbers=()
while IFS= read -r path; do
  [ -n "$path" ] || continue
  name="${path##*/}"
  case "$name" in
    *.sql) ;;
    *)
      echo "check-migration-numbers: пропущено (не .sql, refinery не берёт): $path"
      continue
      ;;
  esac
  if [[ "$name" =~ $PATTERN ]]; then
    n=$((10#${BASH_REMATCH[1]}))
    new_numbers+=("$n")
    if [ -n "${seen[$n]:-}" ]; then
      problems+=("$path: дубль номера V$n внутри PR (уже есть ${seen[$n]})")
    else
      seen[$n]="$path"
    fi
    if [ "$n" -le "$base_max" ]; then
      problems+=("$path: номер V$n не выше максимума базы V$base_max ($BASE)")
    fi
  else
    problems+=("$path: .sql вне шаблона V<число>__<имя>.sql — refinery такой файл проигнорирует")
  fi
done <<< "$added"

if [ "${#problems[@]}" -eq 0 ]; then
  echo "check-migration-numbers: номера новых миграций выше максимума базы V$base_max ($BASE) — проход"
  exit 0
fi

# Следующий свободный номер: первый выше максимума базы, не занятый новыми.
next_free=$((base_max + 1))
while [ -n "${seen[$next_free]:-}" ]; do
  next_free=$((next_free + 1))
done

echo "check-migration-numbers: ОТКАЗ гейта номера миграции (база $BASE, максимум V$base_max):" >&2
for p in "${problems[@]}"; do
  echo "  - $p" >&2
done
echo "перенумеруйте новые миграции: следующий свободный номер — V$next_free" >&2
exit 1
