#!/usr/bin/env bash
# stand_config.sh — срез обязательных секций рантайма из server/config.toml
# для стендов ops/stand (#1822; источник значений — uwuwu#1726).
#
# Стенды объявлены «без GitHub/LLM»: конфиг стенда собирается из среза
# живого прод-конфига (единый источник значений) + локальных оверрайдов
# стенда. Срез — allow-list: секции, обязательные по validate_runtime
# (config.rs: db, search, pipeline, api, github, blob). Карты моделей
# и маршруты в конфиг больше не едут (#2475): их стенды задают env
# UWUWU_MEMORY_MODELS_JSON / UWUWU_MEMORY_ROUTES_JSON. Секции
# активации в срез не едут: [quota] (#1822) требует свой env — без него
# стенд отказывает старт громко, с экспортированным ключом — ходит на
# настоящего api.z.ai (живая зависимость, результат зависит от квоты
# подписки). Хвост того же класса — [notify]: allow-list держит его вне
# стендов автоматом. Пин утечки — ops/stand/tests/stand_tests.sh.
# [oauth] стенду теперь нужна всегда (гейт /mcp только OAuth, #2318):
# стенд дописывает СВОЮ loopback-секцию хелпером ниже — продовая из
# среза не едет (issuer чужого порта).
#
# Использование:
#   source "$(dirname "$0")/stand_config.sh"
#   stand_append_runtime_sections "$cfg_file"

# stand_slice_section FILE SECTION — печать секции: от заголовка [section]
# до следующего заголовка (эксклюзив). Секции нет — пусто: обязательность
# секций рантайма громко ловит Config::load стенда («отсутствует обязательная
# секция …»), состав среза пинит stand_tests.sh.
stand_slice_section() { # $1 — файл, $2 — имя секции без скобок
  awk -v sec="[$2]" '$0 == sec { on = 1; print; next } on && /^\[/ { exit } on { print }' "$1"
}

# stand_append_runtime_sections FILE — дописать обязательные секции рантайма
# живого конфига в конфиг стенда (порядок секций в TOML не значим; верхняя
# зона bare-ключей стенда закрыта первым же заголовком).
stand_append_runtime_sections() { # $1 — файл конфига стенда
  local root src sec
  root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
  src="$root/config.toml"
  # Гард #1837: секция, уже живущая в цели (memory-конфиг с #1833 несёт
  # [search]/[pipeline] сам), не дописывается — слепое дополнение давало
  # duplicate key и мёртвый старт сервера. Дописывается только
  # недостающее, по-секционно. Форма `if ! grep` — не `grep || …`:
  # под set -e зовущего несработавший grep на последней итерации уронил
  # бы вызов со статусом 1.
  for sec in db search pipeline api github blob; do
    if ! grep -q "^\[$sec\]" "$1"; then
      stand_slice_section "$src" "$sec" >> "$1"
    fi
  done
}

# stand_append_oauth_section FILE PORT [EXTRA_LINE] — дописать loopback-[oauth]
# стенда (issuer/resource на фактический порт сервера) в конфиг стенда.
# EXTRA_LINE (#2682) — необязательная строка внутрь секции (например,
# factory_actor_refs фазы 5). Секция уже есть — пропуск (гард двойной
# записи, как у среза выше).
stand_append_oauth_section() { # $1 — файл конфига, $2 — порт сервера, $3 — доп. строка секции
  if grep -q "^\[oauth\]" "$1"; then
    return 0
  fi
  cat >> "$1" <<EOF

[oauth]
issuer = "http://127.0.0.1:$2"
resource = "http://127.0.0.1:$2/mcp"
password_env = "UWUWU_OAUTH_LOGIN_PASSWORD"
EOF
  if [ -n "${3:-}" ]; then
    printf '%s\n' "$3" >> "$1"
  fi
}

# stand_fetch_oauth_token PORT PASSWORD TOKEN_FILE — дождаться /health
# живого сервера стенда (liveness без секретов, #2318) и пройти
# OAuth-флоу (oauth_token.py рядом), записав access-токен в TOKEN_FILE
# (мок читает файл на каждый вызов). Таймаут/отказ флоу — громкий
# return 1: под set -e стенд умирает здесь, а не на позднем 401.
stand_fetch_oauth_token() { # $1 — порт, $2 — пароль, $3 — файл токена, $4 — имя клиента (опц., #2682)
  local dir port tNow deadline
  dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
  port="$1"
  deadline=$(( $(date +%s) + 30 ))
  while :; do
    if [ "$(curl -s --max-time 2 -o /dev/null -w '%{http_code}' "http://127.0.0.1:$port/health")" = "200" ]; then
      break
    fi
    tNow="$(date +%s)"
    if [ "$tNow" -ge "$deadline" ]; then
      echo "stand_fetch_oauth_token: /health на порту $port не ответил за 30с" >&2
      return 1
    fi
    sleep 1
  done
  if [ -n "${4:-}" ]; then
    python3 "$dir/oauth_token.py" "http://127.0.0.1:$port" "$2" "$4" > "$3"
  else
    python3 "$dir/oauth_token.py" "http://127.0.0.1:$port" "$2" > "$3"
  fi
}
