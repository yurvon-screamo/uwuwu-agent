#!/usr/bin/env bash
# snapshot-retry.sh — ровно один повтор снимкового шага CI по сигнатуре
# SIGSEGV рендерера (#2470, UC-1/NFT-1).
#
# Форма запуска зафиксирована планом: cargo-режим, команда приходит
# аргументами от workflow (например: cargo test --test snapshot_board
# --test snapshot_screens -- --test-threads=1), скрипт владеет только
# повтором и детектом. Сигнатура — дословная подстрока CI-лога попытки 1
# рана 49104856007: "(signal: 11, SIGSEGV: invalid memory reference)";
# код возврата cargo одинаков у segfault и у mismatch (101), поэтому
# различает только эта строка.
#
# Решение: код 0 — pass; код ненулевой с сигнатурой в выводе — та же
# команда повторяется ровно один раз, итог равен итогу второго запуска;
# код ненулевой без сигнатуры (mismatch пикселей, паника) — красный
# сразу, без повтора (NFT-1). Третьего запуска нет никогда.
#
# Запуск: bash snapshot-retry.sh <команда...>   (из server/ui)
# Выход: код команды; без команды — 2.
set -uo pipefail

if [ "$#" -eq 0 ]; then
  echo "snapshot-retry: команда не передана" >&2
  exit 2
fi

SIGNATURE='signal: 11, SIGSEGV'
LOG="$(mktemp)"
trap 'rm -f "$LOG"' EXIT

echo "snapshot-retry: попытка 1/2: $*"
# tee: вывод стримится в CI-лог живьём и параллельно пишется в файл
# для детекта сигнатуры (при убийстве шага по тайм-ауту уже напечатанное
# не теряется); код команды — PIPESTATUS[0], не код tee.
"$@" 2>&1 | tee "$LOG"
attempt_code=${PIPESTATUS[0]}

if [ "$attempt_code" -eq 0 ]; then
  exit 0
fi

if ! grep -qF -- "$SIGNATURE" "$LOG"; then
  echo "snapshot-retry: отказ без сигнатуры SIGSEGV — повтор не выполняется" >&2
  exit "$attempt_code"
fi

echo "snapshot-retry: сигнатура SIGSEGV в выводе попытки 1 — повторяю ровно один раз: $*"
"$@" 2>&1 | tee "$LOG"
attempt_code=${PIPESTATUS[0]}

if [ "$attempt_code" -eq 0 ]; then
  echo "snapshot-retry: попытка 2/2 зелёная"
else
  echo "snapshot-retry: попытка 2/2 красная (код $attempt_code)" >&2
fi
exit "$attempt_code"
