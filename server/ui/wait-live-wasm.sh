#!/usr/bin/env bash
# Верификация прода после пуша веб-UI одной командой (uwuwu#2418, UC-1/NFT-1):
# поллит /uwuwu_ui_bg.wasm на проде, пока его sha256 не совпадёт с локальным
# dist (режим хэша, дефолт) или маркерная строка не появится в байтах файла
# (режим маркера). Скачивание целиком каждый поллинг: статика без гейта,
# Cache-Control: no-cache выставлен сервером (web_ui.rs). Сборку не дублирует —
# локальный dist готовит build-wasm.sh снаружи.
#
# Использование:
#   server/ui/wait-live-wasm.sh
#   server/ui/wait-live-wasm.sh --file dist/uwuwu_ui_bg.wasm
#   server/ui/wait-live-wasm.sh --marker 'строка в свежей сборке'
#   Флаги: --base URL (дефолт https://agent.uwuwu.net),
#          --attempts N (дефолт 8), --interval SEC (дефолт 30)
# Exit: 0 — прод догнал (напечатан sha256), 1 — бюджет исчерпан (напечатаны
# последний хэш и число попыток), 2 — ошибка вызова (нет файла, битые флаги).
set -uo pipefail

base="https://agent.uwuwu.net"
attempts=8
interval=30
file=""
marker=""
positional=""
file_seen=0
marker_seen=0
positional_seen=0

usage() {
  cat <<'EOF'
Использование: wait-live-wasm.sh [--base URL] [--attempts N] [--interval SEC]
                                  [--file PATH | --marker STRING | PATH]
Режим хэша (дефолт): --file PATH или позиционный PATH; без обоих —
<каталог скрипта>/dist/uwuwu_ui_bg.wasm.
Режим маркера: --marker STRING (поиск по байтам, кириллица поддерживается).
Дефолты: --base https://agent.uwuwu.net --attempts 8 --interval 30.
Exit: 0 — совпало; 1 — бюджет исчерпан; 2 — ошибка вызова.
EOF
}

die2() {
  echo "wait-live-wasm: $*" >&2
  exit 2
}

while [ $# -gt 0 ]; do
  case "$1" in
    --base)
      [ $# -ge 2 ] || die2 "--base требует значение"
      base="$2"; shift 2 ;;
    --base=*) base="${1#--base=}"; shift ;;
    --attempts)
      [ $# -ge 2 ] || die2 "--attempts требует значение"
      attempts="$2"; shift 2 ;;
    --attempts=*) attempts="${1#--attempts=}"; shift ;;
    --interval)
      [ $# -ge 2 ] || die2 "--interval требует значение"
      interval="$2"; shift 2 ;;
    --interval=*) interval="${1#--interval=}"; shift ;;
    --file)
      [ $# -ge 2 ] || die2 "--file требует значение"
      file="$2"; file_seen=1; shift 2 ;;
    --file=*) file="${1#--file=}"; file_seen=1; shift ;;
    --marker)
      [ $# -ge 2 ] || die2 "--marker требует значение"
      marker="$2"; marker_seen=1; shift 2 ;;
    --marker=*) marker="${1#--marker=}"; marker_seen=1; shift ;;
    -h | --help) usage; exit 0 ;;
    --*) die2 "неизвестный флаг: $1" ;;
    *)
      [ "$positional_seen" -eq 0 ] || die2 "лишний позиционный аргумент: $1"
      positional="$1"; positional_seen=1; shift ;;
  esac
done

case "$attempts" in (*[!0-9]* | "") die2 "--attempts должно быть положительным числом: $attempts" ;; esac
case "$interval" in (*[!0-9]* | "") die2 "--interval должно быть положительным числом: $interval" ;; esac
[ "$attempts" -gt 0 ] || die2 "--attempts должно быть больше 0"
[ "$interval" -gt 0 ] || die2 "--interval должно быть больше 0"
# Пустое значение флага — ошибка вызова, а не тихая смена режима (#2418, ревью):
# иначе --marker '' молча уходит в хэш-режим по дефолтному dist (false-green),
# а --base= поллит url без хоста весь бюджет.
[ -n "$base" ] || die2 "--base не может быть пустым"
if [ "$file_seen" -eq 1 ] && [ -z "$file" ]; then
  die2 "--file не может быть пустым"
fi
if [ "$marker_seen" -eq 1 ] && [ -z "$marker" ]; then
  die2 "--marker не может быть пустым"
fi
if [ "$positional_seen" -eq 1 ] && [ -z "$positional" ]; then
  die2 "позиционный путь не может быть пустым"
fi
if [ -n "$file" ] && [ -n "$marker" ]; then
  die2 "--file и --marker взаимоисключающи"
fi
if [ -n "$positional" ] && [ -n "$file" ]; then
  die2 "позиционный путь и --file взаимоисключающи"
fi
if [ -n "$positional" ] && [ -n "$marker" ]; then
  die2 "позиционный путь и --marker взаимоисключающи"
fi
[ -n "$positional" ] && file="$positional"

script_dir="$(cd "$(dirname "$0")" && pwd)"
if [ -z "$file" ] && [ -z "$marker" ]; then
  file="$script_dir/dist/uwuwu_ui_bg.wasm"
fi

for cmd in curl sha256sum grep; do
  command -v "$cmd" >/dev/null 2>&1 || die2 "нужна команда $cmd"
done

expected=""
if [ -n "$file" ]; then
  [ -f "$file" ] || die2 "локальный wasm не найден: $file (соберите build-wasm.sh или укажите --file)"
  expected="$(sha256sum -- "$file" | cut -d' ' -f1)"
fi

base="${base%/}"
url="$base/uwuwu_ui_bg.wasm"

tmp="$(mktemp)" || die2 "mktemp не сработал"
trap 'rm -f "$tmp"' EXIT

last_hash="не получен"
attempt=0
while [ "$attempt" -lt "$attempts" ]; do
  attempt=$((attempt + 1))
  if ! curl -fsSL --connect-timeout 15 --max-time 120 -o "$tmp" "$url" 2>/dev/null; then
    echo "[$attempt/$attempts] $url — загрузка не удалась (последний хэш: $last_hash)"
  else
    last_hash="$(sha256sum -- "$tmp" | cut -d' ' -f1)"
    if [ -n "$marker" ]; then
      # Поиск по байтам без strings: LC_ALL=C grep -a -F (кириллический маркер
      # в UTF-8 байтах находится дословно, проверено на фикстуре #2418).
      if LC_ALL=C grep -a -F -q -- "$marker" "$tmp"; then
        echo "OK [$attempt/$attempts] маркер найден, sha256=$last_hash"
        exit 0
      fi
      echo "[$attempt/$attempts] маркер не найден, sha256=$last_hash"
    elif [ "$last_hash" = "$expected" ]; then
      echo "OK [$attempt/$attempts] хэш совпал с локальным ($file), sha256=$last_hash"
      exit 0
    else
      echo "[$attempt/$attempts] хэш не совпал: прод $last_hash"
    fi
  fi
  if [ "$attempt" -lt "$attempts" ]; then
    sleep "$interval"
  fi
done

echo "бюджет исчерпан: выполнено попыток $attempt, условие не наступило (последний хэш: $last_hash)" >&2
exit 1
