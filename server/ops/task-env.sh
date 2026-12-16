#!/usr/bin/env bash
# task-env — подготовка окружения задачи на исполнителе (сервер вызывает
# через slash-команду task-env: shell-блок исполняется ДО промпта, без LLM).
# Идемпотентен: существующий env переиспользуется — рефсы origin подтягиваются,
# рабочее состояние ворктри не трогается. Мастер-чекаут перед спавном
# best-effort освежается ff-pull под гардами (#2321, срез 3А) — одна строка
# исхода в stdout, отказ гарда спавн не роняет никогда.
# Схема канона: ~/agents-env/<row>/{repo,scratch,logs}, ветка work/task-<row>.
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
  # переиспользование: подтянуть рефсы, не трогая рабочее состояние
  git -C "$repo" fetch -q origin || true
  # src мастер-чекаута — родитель общего git-каталога ворктри
  common=$(git -C "$repo" rev-parse --git-common-dir 2>/dev/null || true)
  case "$common" in
    /*) ;;
    *) common="$repo/$common" ;;
  esac
  src=$(dirname "$common")
  reuse=true
else
  # worktree от текущего мастер-чекаута (cwd команды = чекаут проекта)
  src="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"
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
# нет установщика в src (ветка ещё не в master) или он упал — громкая
# строка-предупреждение в stdout, спавн не падает никогда (uwuwu#2655).
size_limits_installer="$src/server/ops/install-size-limits-driver.sh"
if [ -x "$size_limits_installer" ]; then
  if ! "$size_limits_installer" "$repo" >/dev/null 2>&1; then
    echo "size-limits merge driver: предупреждение: установщик завершился с ошибкой — драйвер не установлен, мерж снимка может дать текстовый конфликт (спавн продолжается)"
  fi
else
  echo "size-limits merge driver: предупреждение: установщик не найден ($size_limits_installer) — драйвер не установлен, мерж снимка может дать текстовый конфликт (спавн продолжается)"
fi

echo "env ready: $repo (branch $branch)"
