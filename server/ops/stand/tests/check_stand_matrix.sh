#!/usr/bin/env bash
# Гард матрицы стендов (#2391, S3): множество stems из glob
# *_stand_e2e.rs равно множеству файла server/ops/stand/e2e-matrix.txt,
# каждый stem ровно один раз, tier — smoke или full. Формат матрицы:
# непустые строки «stem пробел tier», строки с # — комментарии.
set -u

ROOT="$(cd "$(dirname "$0")/../../../.." && pwd)"
MATRIX="$ROOT/server/ops/stand/e2e-matrix.txt"
TESTS_DIR="$ROOT/server/crates/server/tests"

[ -f "$MATRIX" ] || { echo "матрица не найдена: $MATRIX" >&2; exit 1; }

actual="$(find "$TESTS_DIR" -maxdepth 1 -name '*_stand_e2e.rs' -printf '%f\n' 2>/dev/null | sed 's/\.rs$//' | sort)"
listed="$(awk 'NF && $1 !~ /^#/ {print $1}' "$MATRIX" | sort)"
tiers_bad="$(awk 'NF && $1 !~ /^#/ && $2 != "smoke" && $2 != "full" {print $0}' "$MATRIX")"
fields_bad="$(awk 'NF && $1 !~ /^#/ && NF != 2 {print $0}' "$MATRIX")"

fail=0
if [ -n "$fields_bad" ]; then
  echo "строки матрицы не формата «stem tier» (ровно два поля):" >&2
  echo "$fields_bad" >&2
  fail=1
fi
if [ -n "$tiers_bad" ]; then
  echo "строки матрицы с tier вне smoke/full:" >&2
  echo "$tiers_bad" >&2
  fail=1
fi
dups="$(printf '%s\n' "$listed" | uniq -d)"
if [ -n "$dups" ]; then
  echo "дубли stem в матрице:" >&2
  echo "$dups" >&2
  fail=1
fi
if [ "$actual" != "$listed" ]; then
  echo "множество стендов не равно матрице; расхождения (diff файлы -> матрица):" >&2
  diff <(printf '%s\n' "$actual") <(printf '%s\n' "$listed") >&2 || true
  fail=1
fi
[ "$fail" = 0 ] && echo "stand matrix OK: $(printf '%s\n' "$listed" | wc -l) стендов"
exit "$fail"
