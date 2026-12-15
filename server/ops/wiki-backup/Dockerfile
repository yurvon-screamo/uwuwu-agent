# Образ cron-сервиса бэкапа (uwuwu#2276, D1): клиентские инструменты
# PostgreSQL 18 из базового образа + curl/jq своим слоем.
FROM postgres:18
RUN apt-get update \
 && apt-get install -y --no-install-recommends curl jq ca-certificates \
 && rm -rf /var/lib/apt/lists/*
# Контекст сборки Railway — корень репо (dockerfilePath из корня).
COPY server/ops/wiki-backup/backup.sh /usr/local/bin/backup.sh
RUN chmod 0755 /usr/local/bin/backup.sh
ENTRYPOINT ["/usr/local/bin/backup.sh"]
