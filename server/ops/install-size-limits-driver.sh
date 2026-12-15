#!/usr/bin/env bash
# Установка merge-драйвера снимка size_limits (uwuwu#2465) в локальный
# git-конфиг клона: merge.size-limits.driver -> server/ops/size-limits-merge-driver.sh.
# Идемпотентен; повторный запуск обновляет путь драйвера. task-env ставит
# драйвер сам при спавне row, зовя этот скрипт с путём repo (best-effort) —
# ручной запуск нужен мастер-чекауту/личному клону владельца один раз.
# Аргумент: [repo-dir] — репозиторий, в чей конфиг ставим (по умолчанию cwd).
# Без конфига .gitattributes откатывается к обычному текстовому конфликту
# снимка (безопасный fallback).
set -euo pipefail

root="$(git -C "${1:-.}" rev-parse --show-toplevel)"
# Первичен драйвер из места самого установщика: при спавне task-env зовёт
# установщик из мастер-чекаута, а git-конфиг общий на все ворктри — путь из
# эфемерного env стал бы висячим после его сноса (uwuwu#2518). Драйвер
# целевого дерева — fallback для установщика без собственного драйвера.
own_driver="$(cd "$(dirname "$0")" && pwd)/size-limits-merge-driver.sh"
driver="$own_driver"
[ -x "$driver" ] || driver="$root/server/ops/size-limits-merge-driver.sh"
[ -x "$driver" ] || { echo "install-size-limits-driver: нет исполняемого $own_driver или $driver" >&2; exit 1; }

case "$driver" in
  *" "*|*'"'*) driver_cmd="\"$driver\" %O %A %B %L %P" ;;
  *) driver_cmd="$driver %O %A %B %L %P" ;;
esac

git -C "$root" config merge.size-limits.driver "$driver_cmd"
git -C "$root" config merge.size-limits.name "size_limits baseline: 3-way merge по ключам снимка (uwuwu#2465)"
echo "merge driver size-limits установлен: $driver_cmd"
