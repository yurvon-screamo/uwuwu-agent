#!/usr/bin/env bash
# stand_config.sh — срез обязательных секций рантайма из server/config.toml
# для стендов ops/stand (#1822; источник значений — uwuwu#1726).
#
# Стенды объявлены «без GitHub/LLM»: конфиг стенда собирается из среза
# живого прод-конфига (единый источник значений) + локальных оверрайдов
# стенда. Срез — allow-list: секции, обязательные по validate_runtime
# (config.rs: search, pipeline, api, github, blob, bots), плюс носитель
# карты моделей ([executor.model_aliases] + [executor.models]). Секции
# активации в срез не едут: [quota] (#1822) требует свой env — без него
# стенд отказывает старт громко, с экспортированным ключом — ходит на
# настоящего api.z.ai (живая зависимость, результат зависит от квоты
# подписки). Хвосты-кандидаты того же класса — [notify], [oauth] (NOTICED
# плана #1822): allow-list держит их вне стендов автоматом. Пин утечки —
# ops/stand/tests/stand_tests.sh (проба 5).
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
  # [executor.model_aliases]/[executor.models]/[search]/[pipeline] сам),
  # не дописывается — слепое дополнение давало duplicate key и мёртвый
  # старт сервера. Дописывается только недостающее, по-секционно. Форма
  # `if ! grep` — не `grep || …`: под set -e зовущего несработавший grep
  # на последней итерации уронил бы вызов со статусом 1.
  for sec in executor.model_aliases executor.models search pipeline api github blob bots; do
    if ! grep -q "^\[$sec\]" "$1"; then
      stand_slice_section "$src" "$sec" >> "$1"
    fi
  done
}
