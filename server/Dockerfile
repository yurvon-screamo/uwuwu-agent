# uwuwu-server: образ Railway (root directory сервиса = server/)
# Workspace: crates/{domain,usecase,server}
FROM rust:slim AS build
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates gcc libc6-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY ui ./ui
COPY ops/thp_off.c ops/thp_off.c
# uwuwu#2675/#2610: branch_probe.rs встраивает скрипт через include_str! —
# без этой строки сборка образа падала на компиляции uwuwu-usecase.
COPY ops/branch-delivery-probe.sh ops/
# uwuwu#1798: config.toml нужен только в финальном образе (/app/config.toml),
# стадия build от него не зависит — сырой слой чтения удалён.
# BuildKit cache mounts: registry + target переживают билды — инкрементальная
# сборка вместо полной пересборки дерева крейтов на каждую правку.
# Явные id обязательны и в формате s/<service-uuid>-<path>: билдер Railway
# отвергает безымянные маунты как невалидный Dockerfile ("missing an id
# argument" — билд 275d5fd5 FAILED 15.11; опыт Railway CLI Operations).
# Гоча: target под cache mount не попадает в слои — бинарь копируем
# в обычный слой до конца RUN.
# uwuwu#2362: сначала wasm-UI (ui/dist), затем сервер с UWUWU_UI_DIST —
# build.rs сервера встраивает статику в бинарь (web_ui.rs), корень
# agent.uwuwu.net отдаёт интерфейс. CLI wasm-bindgen — версия из ui/Cargo.lock.
# touch перед cargo build: refinery embed_migrations! сканирует каталог миграций
# в момент компиляции; без форса новый .sql при кеше target не попадает в
# бинарь (прод crash-loop 2026-12-13: V9 missing при применённой V10 в БД).
RUN --mount=type=cache,id=s/a340b061-1816-4db5-a915-0444ec0084fe-/usr/local/cargo/registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=s/a340b061-1816-4db5-a915-0444ec0084fe-/build/target,target=/build/target \
    rustup target add wasm32-unknown-unknown \
    && wb_ver="$(grep -A1 '^name = "wasm-bindgen"$' ui/Cargo.lock | grep -oE '[0-9]+\.[0-9]+\.[0-9]+' | head -n1)" \
    && cargo install wasm-bindgen-cli --version "$wb_ver" --locked \
    && (cd ui && ./build-wasm.sh) \
    && touch crates/server/src/db/migrations.rs \
    && UWUWU_UI_DIST=/build/ui/dist cargo build --release --bin uwuwu-server \
    && cp /build/target/release/uwuwu-server /build/uwuwu-server \
    && cc -O2 -o /build/thp_off ops/thp_off.c

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /build/uwuwu-server /usr/local/bin/uwuwu-server
COPY --from=build /build/thp_off /usr/local/bin/thp_off
COPY config.toml /app/config.toml
WORKDIR /app
ENV UWUWU_SERVER_CONFIG=/app/config.toml
EXPOSE 8090
# Healthcheck контейнера: TCP-порт жив. Основной платформенный хелфчек —
# Railway HTTP GET /health (healthcheckPath сервиса, #2445): деплой без
# ответа /health не становится SUCCESS (инцидент #2444: crash-loop
# числился успешным). TCP здесь — лишь локальный/container-уровень.
HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
  CMD bash -c 'exec 3<>/dev/tcp/127.0.0.1/8090' || exit 1
# CMD через thp_off (срез A #1294): prctl PR_SET_THP_DISABLE переживает
# execve — весь процесс без THP; Railway-метрика = cgroup, THP раздувает
# cgroup-учёт (прецедент TrailBase, A/B −34%). Откат — revert коммита.
CMD ["thp_off", "uwuwu-server"]
