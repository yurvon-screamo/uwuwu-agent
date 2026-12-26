#!/usr/bin/env bash
# task-env-gc — снос env закрытых задач на исполнителе (#1431, батч
# #1526, срез slash-команды: прямой shell). Сервер вызывает скрипт ОДНИМ
# прямым shell-вызовом POST /session/:id/shell на проход со списком
# строк-кандидатов (sweep <row> [<row> ...], строка уже развёрнута
# сервером — никакого резолва $1 носителем нет); решение о кандидате
# (терминальность, возраст закрытия, сессии) — на сервере, скрипт несёт
# гарды ФС и циклит строки сам. Вердикты в STDOUT строками
# «ENV-GC <row> <verdict>» — по строке на каждую строку батча; все они
# доезжают stdout одного shell-сообщения в ленте bootstrap-сессии
# (type shell, без user-сообщений и LLM-поворота), сервер собирает их
# parse-all'ом. Порядок сноса — ADR-041: worktree remove → rm -rf
# env → prune → branch -d.
#
# Гард-цепочка (первый отказ — вердикт без мутаций), per-row:
#   ABSENT  — env-каталога нет (уже снесён вручную/ранее);
#   NOREPO  — repo/.git отсутствует (чистота и ownership недоказуемы —
#             автоснос исключён, ручной разбор);
#   FOREIGN — ворктри не зарегистрирован в чекауте проекта (cwd вызова):
#             env_root общий у нескольких проектов, чужое не трогаем;
#   DIRTY   — трекнутая грязь в git status --porcelain (строки не «??»);
#   UNTRACKED — только untracked-грязь: env снесён с --force (#2359 NFT-3:
#             untracked работу места не несёт, строку не держит);
#   SWEPT   — env чист и снесён; FAIL — status неуспешен / мутация не
#             доведена до конца.
#
# Контракт per-row функции: страховка цикла `|| echo FAIL-вердикт`
# ловит только не-ноль статуса самой функции (явный return ≠ 0; `||`
# гасит set -e внутри тела — упавшая команда функцию не прерывает, все
# guard-ветки ниже явные). exit внутри функции запрещён: унёс бы весь
# батч, потеряв вердикты остальных строк.
set -euo pipefail

cmd="${1:-}"
shift || true
if [ "$cmd" != "sweep" ] || [ "$#" -eq 0 ]; then
  echo "usage: task-env-gc.sh sweep <row-id> [<row-id>...]" >&2
  exit 1
fi

safe_row() {
  printf '%s' "$1" | sed -E 's/^-+//; s/[^a-zA-Z0-9_-]//g'
}

sweep_one() {
  local row="$1"
  local safe
  safe=$(safe_row "$row")
  if [ -z "$safe" ]; then
    echo "ENV-GC $row FAIL (некорректный row-id)"
    return 0
  fi

  local env_root="${UWUWU_ENV_ROOT:-$HOME/agents-env}"
  local env_dir="$env_root/$safe"
  local repo="$env_dir/repo"
  local branch="work/task-$safe"

  if [ ! -d "$env_dir" ]; then
    echo "ENV-GC $safe ABSENT"
    return 0
  fi
  if [ ! -e "$repo/.git" ]; then
    # Каркас без repo (#3156): worktree уже снёс ручной cleanup после
    # мержа, остались только logs/scratch — доказывать нечего, снос
    # env-каталога целиком. Присутствующий битый repo — прежний NOREPO.
    if [ ! -d "$repo" ] && [ -z "$(find "$env_dir" -mindepth 1 -maxdepth 1 ! -name logs ! -name scratch -print -quit)" ]; then
      rm -rf "$env_dir" || { echo "ENV-GC $safe FAIL (rm -rf каркаса)"; return 0; }
      echo "ENV-GC $safe SWEPT"
      return 0
    fi
    echo "ENV-GC $safe NOREPO"
    return 0
  fi

  # Ownership: ворктри обязан быть зарегистрирован в чекауте проекта
  # (cwd команды = чекаут, как у task-env). Путь сверяется канонически —
  # расхождение (ручной каталог, другой проект) = FOREIGN.
  local src
  src="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"
  if ! git -C "$src" worktree list --porcelain | grep -Fxq "worktree $repo"; then
    echo "ENV-GC $safe FOREIGN"
    return 0
  fi

  # Чистота (#2359 NFT-3): porcelain захватывается вместе с кодом
  # выхода — status неуспешен (битый индекс, недоступный репозиторий)
  # означает «чистоту не знаю»: FAIL без мутаций и без --force, как
  # «не знаю» ≠ «можно сносить» на сервере. Строки «??» — untracked:
  # снос не блокируют (вердикт UNTRACKED). Всё остальное — трекнутая
  # грязь: жёсткий DIRTY без сноса.
  local porcelain=""
  if ! porcelain="$(git -C "$repo" status --porcelain 2>/dev/null)"; then
    echo "ENV-GC $safe FAIL (status)"
    return 0
  fi
  local tracked
  tracked="$(printf '%s\n' "$porcelain" | grep -v '^?? ' || true)"
  if [ -n "$tracked" ]; then
    echo "ENV-GC $safe DIRTY"
    return 0
  fi
  local untracked_only=0
  if [ -n "$porcelain" ]; then
    untracked_only=1
  fi

  # worktree remove без --force на чистом env: porcelain пуст проверен
  # выше — ignored (target/node_modules) уходит сам, вторая грязь-защита
  # остаётся живой. Untracked-only путь идёт с --force: git без него
  # отказывает («contains modified or untracked files»), а разрушительная
  # сила форса ограничена проверкой «трекутой грязи нет» за миг до remove
  # в том же проходе (#2359).
  # Исключение (#2848): дерево с инициализированным сабмодулем git без
  # --force не снимает даже при пустом porcelain («fatal: working trees
  # containing submodules cannot be moved or removed»); деинициализация
  # сабмодулей отказ не снимает. Повтор с --force — только когда plain
  # remove отказал И есть инициализированные сабмодули (строки submodule
  # status без ведущего «-»): трекнутая грязь отсечена DIRTY выше, для
  # прочих причин отказа вторая грязь-защита plain remove остаётся.
  # Stderr разведочного plain remove собирается в переменную: на
  # сабмодульном пути его fatal — ожидаемый исход, а не отказ; при
  # итоговом FAIL причина (locked, права) печатается в stderr ниже.
  # Гейт сабмодулей читается в переменную: пайп cmd|grep -q под pipefail
  # ловит SIGPIPE вместо статуса grep (SC2337).
  local removed=0
  local sub_status=""
  local plain_err=""
  local gate_passed=0
  if [ "$untracked_only" -eq 1 ]; then
    if git -C "$src" worktree remove --force "$repo"; then
      removed=1
    fi
  elif plain_err="$(git -C "$src" worktree remove "$repo" 2>&1 >/dev/null)"; then
    removed=1
  else
    sub_status="$(git -C "$repo" submodule status 2>/dev/null || true)"
    if grep -Eq '^[ +U]' <<< "$sub_status"; then
      gate_passed=1
      if git -C "$src" worktree remove --force "$repo"; then
        removed=1
      fi
    fi
  fi
  if [ "$removed" -ne 1 ]; then
    # Буфер plain-отказа печатается только когда гейт отказал: гейт
    # пройден — настоящую причину уже напечатал сам --force-вызов.
    if [ "$gate_passed" -eq 0 ] && [ -n "$plain_err" ]; then
      printf '%s\n' "$plain_err" >&2
    fi
    echo "ENV-GC $safe FAIL (worktree remove)"
    return 0
  fi
  rm -rf "$env_dir" || { echo "ENV-GC $safe FAIL (rm -rf)"; return 0; }
  git -C "$src" worktree prune || true
  # Строчный -d отказывается на несмерженной ветке: ветка переживает снос
  # (refs не диск), отказ — заметка серверу, вердикт не портит.
  if ! git -C "$src" branch -d "$branch" >/dev/null 2>&1; then
    echo "task-env-gc: ветка $branch переживает снос (не смержена?)"
  fi
  if [ -e "$env_dir" ]; then
    echo "ENV-GC $safe FAIL (rm -rf не довёл)"
    return 0
  fi
  if [ "$untracked_only" -eq 1 ]; then
    echo "ENV-GC $safe UNTRACKED"
  else
    echo "ENV-GC $safe SWEPT"
  fi
  return 0
}

# Цикл батча: страховка `||` — на не-ноль статуса per-row функции
# (явный return ≠ 0; set -e внутри тела гасится — см. контракт выше).
# В текущем теле не-ноль недостижим (все исходы явные) — страховка на
# будущие правки; фикс-кейс FAIL живёт в блоке снятия worktree
# (removed=0 после plain/--force попыток) в sweep_one.
for row in "$@"; do
  sweep_one "$row" || echo "ENV-GC $(safe_row "$row") FAIL (внезапный падеж строки)"
done
