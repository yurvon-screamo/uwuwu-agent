#!/usr/bin/env bash
# task-env — подготовка окружения задачи на исполнителе (сервер вызывает
# через slash-команду task-env: shell-блок исполняется ДО промпта, без LLM).
# Идемпотентен: существующий env переиспользуется — рефсы origin подтягиваются,
# рабочее состояние ворктри не трогается. Мастер-чекаут перед спавном
# best-effort освежается ff-pull под гардами (#2321, срез 3А) — одна строка
# исхода в stdout, отказ гарда спавн не роняет никогда.
# Схема канона: ~/agents-env/<row>/{repo,scratch,logs}, ветка work/task-<row>.
# Идентичность репозитория (#2636): reuse допустим, только когда cwd-чекаут
# и env — один репозиторий (общий git-common-dir или равный нормализованный
# origin); иначе громкий отказ до fetch, env не тронут. Финальная строка
# называет источник (путь чекаута + origin без userinfo).
set -euo pipefail

row="${1:?usage: task-env <row-id>}"
safe=$(printf '%s' "$row" | sed -E 's/^-+//; s/[^a-zA-Z0-9_-]//g')
[ -n "$safe" ] || { echo "task-env: некорректный row-id: $row" >&2; exit 1; }

env_root="${UWUWU_ENV_ROOT:-$HOME/agents-env}"
env_dir="$env_root/$safe"
repo="$env_dir/repo"
branch="work/task-$safe"

mkdir -p "$env_dir/scratch" "$env_dir/logs"

# Канонический путь каталога (симлинки разрешены) — гард src != repo ниже.
canon_dir() {
  (cd "$1" 2>/dev/null && pwd -P) || printf '%s' "$1"
}

# Userinfo в URL маскируется для показа и сравнения (#2636, случай 10):
# разные токены одного хоста/пути не плодят ложных отказов, секрет в
# stdout/stderr не печатается.
mask_userinfo() {
  printf '%s' "$1" | sed -E 's|://[^/@]+@|://***@|'
}

# Нормализованная форма origin для сравнения: маска userinfo, без префикса
# file://, без хвостовых «/» и «.git».
normalize_origin() {
  local o
  o=$(mask_userinfo "$1")
  o="${o#file://}"
  while true; do
    case "$o" in
      */) o="${o%/}" ;;
      *.git) o="${o%.git}" ;;
      *) break ;;
    esac
  done
  printf '%s' "$o"
}

# Канонический родитель git-common-dir каталога (носитель мастер-чекаута).
common_parent() {
  local common
  common=$(git -C "$1" rev-parse --git-common-dir 2>/dev/null || true)
  if [ -z "$common" ]; then
    printf '%s' "$1"
    return 0
  fi
  case "$common" in
    /*) ;;
    *) common="$1/$common" ;;
  esac
  canon_dir "$(dirname "$common")"
}

# Строка стороны для отказного stderr и финального echo: путь + origin.
describe_repo() {
  local disp
  disp=$(mask_userinfo "$2")
  if [ -n "$disp" ]; then
    printf '%s (origin %s)' "$1" "$disp"
  else
    printf '%s (origin none)' "$1"
  fi
}

# Best-effort refresh мастер-чекаута (#2321): ff-only pull под гардами.
# Исход — одна строка; функция никогда не роняет вызывающий скрипт
# (все шаги с || return 0, вызов обёрнут в || true).
refresh_master() {
  local src="$1"
  [ -n "$src" ] && [ -d "$src" ] || { echo "master refresh: пропущен (не master)"; return 0; }

  # Классический чекаут (src == repo): HEAD env не двигается никогда.
  if [ "$(canon_dir "$src")" = "$(canon_dir "$repo")" ]; then
    echo "master refresh: пропущен (classic checkout)"
    return 0
  fi

  # Чисто по отслеживаемым файлам; неотслеживаемые не трогаем и не боимся.
  if [ -n "$(git -C "$src" status --porcelain --untracked-files=no 2>/dev/null)" ]; then
    echo "master refresh: пропущен (грязно)"
    return 0
  fi

  # Только ветка default (origin/HEAD, фолбэк master).
  local defbranch curbranch
  defbranch=$(git -C "$src" symbolic-ref --short refs/remotes/origin/HEAD 2>/dev/null | sed 's|^origin/||' || true)
  [ -n "$defbranch" ] || defbranch=master
  curbranch=$(git -C "$src" symbolic-ref --short -q HEAD 2>/dev/null || true)
  if [ "$curbranch" != "$defbranch" ]; then
    echo "master refresh: пропущен (не master)"
    return 0
  fi

  # ff возможен только когда HEAD — предок origin/<default>.
  if ! git -C "$src" merge-base --is-ancestor HEAD "origin/$defbranch" 2>/dev/null; then
    echo "master refresh: пропущен (дивергенция)"
    return 0
  fi

  local target sourced
  target=$(git -C "$src" rev-parse --short "origin/$defbranch" 2>/dev/null || true)
  sourced=$(git -C "$src" rev-parse --short HEAD 2>/dev/null || true)
  if [ "$target" = "$sourced" ]; then
    echo "master refresh: актуален ($sourced)"
    return 0
  fi

  # Merge упал при чистых отслеживаемых и предке-HEAD — неотслеживаемый
  # файл на пути ff (закрытый список причин, хвост git в строку не тащим).
  if git -C "$src" merge --ff-only -q "origin/$defbranch" >/dev/null 2>&1; then
    echo "master refresh: обновлён $sourced -> $target"
  else
    echo "master refresh: пропущен (ff запрещён неотслеживаемым файлом)"
  fi
  return 0
}

# .git — файл у ворктри, каталог у чекаута: проверяем наличие git-носителя.
if [ -e "$repo/.git" ] && git -C "$repo" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  # src мастер-чекаута — родитель общего git-каталога ворктри
  common=$(git -C "$repo" rev-parse --git-common-dir 2>/dev/null || true)
  case "$common" in
    /*) ;;
    *) common="$repo/$common" ;;
  esac
  src=$(dirname "$common")
  # Гард идентичности (#2636) — ДО fetch и refresh: env нужен cwd-чекауту
  # проекта строки, а не молчаливый reuse чужого репозитория. Один
  # репозиторий = общий родитель git-common-dir ИЛИ равные непустые
  # нормализованные origin; пустые origin равенства не доказывают.
  env_path=$(canon_dir "$src")
  env_origin_raw=$(git -C "$repo" config --get remote.origin.url 2>/dev/null || true)
  env_origin=$(normalize_origin "$env_origin_raw")
  cwd_top=$(git rev-parse --show-toplevel 2>/dev/null || true)
  if [ -z "$cwd_top" ]; then
    echo "task-env: отказ reuse: cwd не внутри git-чекаута проекта — контракт: cwd = чекаут проекта" >&2
    echo "  env-источник: $(describe_repo "$env_path" "$env_origin_raw")" >&2
    exit 1
  fi
  cwd_path=$(common_parent "$cwd_top")
  cwd_origin_raw=$(git -C "$cwd_top" config --get remote.origin.url 2>/dev/null || true)
  cwd_origin=$(normalize_origin "$cwd_origin_raw")
  same_repo=false
  if [ "$env_path" = "$cwd_path" ]; then
    same_repo=true
  fi
  if [ "$same_repo" = false ] && [ -n "$env_origin" ] && [ "$env_origin" = "$cwd_origin" ]; then
    same_repo=true
  fi
  if [ "$same_repo" = false ]; then
    echo "task-env: отказ reuse: cwd и существующий env — разные репозитории (env не тронут)" >&2
    echo "  env: $(describe_repo "$env_path" "$env_origin_raw")" >&2
    echo "  cwd: $(describe_repo "$cwd_path" "$cwd_origin_raw")" >&2
    echo "  подсказка: запустите task-env из чекаута проекта строки" >&2
    exit 1
  fi
  # переиспользование: подтянуть рефсы, не трогая рабочее состояние
  git -C "$repo" fetch -q origin || true
  source_dir="$src"
  source_origin_raw="$env_origin_raw"
  reuse=true
else
  # worktree от текущего мастер-чекаута (cwd команды = чекаут проекта)
  src="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"
  source_dir="$src"
  source_origin_raw=$(git -C "$src" config --get remote.origin.url 2>/dev/null || true)
  # гигиена stale-регистраций (env снесён, регистрация осталась)
  git -C "$src" worktree prune 2>/dev/null || true
  git -C "$src" fetch -q origin
  reuse=false
fi

# Освежить мастер-чекаут до создания/подъёма env; спавн не падает никогда.
refresh_master "$src" || true

if [ "$reuse" = false ]; then
  base=$(git -C "$src" rev-parse --verify origin/HEAD 2>/dev/null \
    || git -C "$src" rev-parse --verify origin/master \
    || git -C "$src" rev-parse --verify origin/main)
  if git show-ref --verify --quiet "refs/heads/$branch"; then
    git -C "$src" worktree add -q "$repo" "$branch"
  else
    git -C "$src" worktree add -q -b "$branch" "$repo" "$base"
  fi
fi

# Merge-драйвер снимка size_limits (uwuwu#2465): конфиг общий на все
# ворктри (common dir) — вливание master в ветку этой row не будет платным
# bless-циклом за чужой дрейф. Одна реализация установки — установщик
# (квотинг пути с пробелами там); task-env только зовёт его best-effort:
# нет установщика рядом со скриптом (ветка ещё не в master) или он упал —
# громкая строка-предупреждение в stdout, спавн не падает никогда (#2655).
# Установщик ищется рядом с самим task-env.sh (хаб), а не в чекауте
# проекта-исполнителя: у проектов без снимка size_limits установщика в их
# чекауте нет по построению, и спавн печатал ложное предупреждение
# (#2841). Проекты без `merge=size-limits` у снимка в .gitattributes
# блок пропускают молча — драйвер им не нужен.
if git -C "$repo" check-attr merge -- server/crates/server/tests/size_limits_baseline.toml 2>/dev/null | grep -q ': merge: size-limits$'; then
  hub_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" 2>/dev/null && pwd)" || hub_dir=""
  size_limits_installer="$hub_dir/install-size-limits-driver.sh"
  if [ -x "$size_limits_installer" ]; then
    if ! "$size_limits_installer" "$repo" >/dev/null 2>&1; then
      echo "size-limits merge driver: предупреждение: установщик завершился с ошибкой — драйвер не установлен, мерж снимка может дать текстовый конфликт (спавн продолжается)"
    fi
  else
    echo "size-limits merge driver: предупреждение: установщик не найден ($size_limits_installer) — драйвер не установлен, мерж снимка может дать текстовый конфликт (спавн продолжается)"
  fi
fi

echo "env ready: $repo (branch $branch) [source: $(describe_repo "$(canon_dir "$source_dir")" "$source_origin_raw")]"
