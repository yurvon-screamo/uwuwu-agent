#!/bin/sh
# rathole-server из env (токен не в репо): конфиг генерируется в рантайме.
# Семантика rathole: [server].bind_addr — control-канал клиентов (публичный
# TCP-прокси Railway), [server.services.X].bind_addr — ОБЯЗАТЕЛЬНЫЙ свой порт
# для посетителей туннеля. Сервисы opencode на 2335 (гейт дефолтного исполнителя)
# и opencode2 на 2336 (именованный исполнитель) видны только внутри Railway
# (relay.railway.internal:23XX), в интернет не торчат — наружу смотрит
# лишь control-порт (TCP proxy → rathole-клиенты исполнителей).
# Сервис ollama (:2334) возвращён по слову владельца 26.11 (#1687):
# uwuwu-server → http://relay.railway.internal:2334 → туннель → Ollama дефолтного исполнителя.
set -e
: "${RATHOLE_TOKEN:?RATHOLE_TOKEN не задан}"
: "${PORT:?PORT не задан}"
printf '[server]\nbind_addr="0.0.0.0:%s"\n\n[server.services.opencode]\ntoken="%s"\nbind_addr="0.0.0.0:2335"\n\n[server.services.opencode2]\ntoken="%s"\nbind_addr="0.0.0.0:2336"\n\n[server.services.ollama]\ntoken="%s"\nbind_addr="0.0.0.0:2334"\n' \
  "$PORT" "$RATHOLE_TOKEN" "$RATHOLE_TOKEN" "$RATHOLE_TOKEN" > /tmp/rathole.toml
exec rathole /tmp/rathole.toml
