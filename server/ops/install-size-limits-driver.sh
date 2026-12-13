#!/usr/bin/env bash
# Установка merge-драйвера снимка size_limits (uwuwu#2465) в локальный
# git-конфиг клона: merge.size-limits.driver -> server/ops/size-limits-merge-driver.sh.
# Идемпотентен; повторный запуск обновляет путь драйвера. task-env ставит
# драйвер сам при спавне row (best-effort) — ручной запуск нужен мастер-
# чекауту/личному клону владельца один раз. Без конфига .gitattributes
# откатывается к обычному текстовому конфликту снимка (безопасный fallback).
set -euo pipefail

root="$(git rev-parse --show-toplevel)"
driver="$root/server/ops/size-limits-merge-driver.sh"
[ -x "$driver" ] || { echo "install-size-limits-driver: нет исполняемого $driver" >&2; exit 1; }

case "$driver" in
  *" "*|*'"'*) driver_cmd="\"$driver\" %O %A %B %L %P" ;;
  *) driver_cmd="$driver %O %A %B %L %P" ;;
esac

git config merge.size-limits.driver "$driver_cmd"
git config merge.size-limits.name "size_limits baseline: 3-way merge по ключам снимка (uwuwu#2465)"
echo "merge driver size-limits установлен: $driver_cmd"
