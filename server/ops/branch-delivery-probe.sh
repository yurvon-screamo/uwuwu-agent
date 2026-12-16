#!/bin/bash
# branch-delivery-probe (#2610): фактическая проба доставки ветки строки
# в main доски. Запуск: cwd = мастер-чекаут доски на исполнителе,
# аргумент $1 = имя ветки из ячейки Branch строки.
# Сервер этот текст больше не встраивает (#2708): его шелл на
# Windows-исполнителе (PowerShell) скрипт не парсит. Семантику
# адаптер повторяет примитивными git-командами без кавычек
# (branch_probe/sequence.rs) — этот скрипт остаётся standalone-
# инструментом и объектом shell-теста рядом.
# Вывод — одна строка грамматики:
#   BRANCH-PROBE main=<main> form=<remote|local> ahead=<N>
#   BRANCH-PROBE error=<fetch|no-main|no-branch-ref>
# ahead считается по каждой резолвящейся форме ветки (remote-tracking
# origin/<branch> и локальная <branch>) независимо — итог максимум:
# локальные незапушенные коммиты не теряются за протухшим remote-tracking.
# Скрипт всегда выходит с кодом 0: вердикт несёт строка грамматики,
# адаптер парсит stdout.

branch="${1:-}"
if [ -z "$branch" ]; then
  echo "BRANCH-PROBE error=no-branch-ref"
  exit 0
fi

if ! git fetch origin --quiet 2>/dev/null; then
  echo "BRANCH-PROBE error=fetch"
  exit 0
fi

# main: origin/HEAD, затем origin/master, затем origin/main — по существованию.
main=""
head_ref="$(git symbolic-ref --quiet refs/remotes/origin/HEAD 2>/dev/null || true)"
if [ -n "$head_ref" ]; then
  candidate="${head_ref#refs/remotes/origin/}"
  if git rev-parse --verify --quiet "refs/remotes/origin/$candidate^{commit}" >/dev/null; then
    main="$candidate"
  fi
fi
if [ -z "$main" ]; then
  for candidate in master main; do
    if git rev-parse --verify --quiet "refs/remotes/origin/$candidate^{commit}" >/dev/null; then
      main="$candidate"
      break
    fi
  done
fi
if [ -z "$main" ]; then
  echo "BRANCH-PROBE error=no-main"
  exit 0
fi
main_ref="refs/remotes/origin/$main"

ahead_of() {
  git rev-list --count "$main_ref..$1" 2>/dev/null || echo ""
}

best_ahead=""
best_form=""
remote_ref="refs/remotes/origin/$branch"
if git rev-parse --verify --quiet "$remote_ref^{commit}" >/dev/null; then
  n="$(ahead_of "$remote_ref")"
  if [ -n "$n" ]; then
    best_ahead="$n"
    best_form="remote"
  fi
fi
local_ref="refs/heads/$branch"
if git rev-parse --verify --quiet "$local_ref^{commit}" >/dev/null; then
  n="$(ahead_of "$local_ref")"
  # максимум; ничья — remote (запушенное состояние канонично)
  if [ -n "$n" ] && { [ -z "$best_ahead" ] || [ "$n" -gt "$best_ahead" ]; }; then
    best_ahead="$n"
    best_form="local"
  fi
fi

if [ -z "$best_ahead" ]; then
  echo "BRANCH-PROBE error=no-branch-ref"
  exit 0
fi

echo "BRANCH-PROBE main=$main form=$best_form ahead=$best_ahead"
