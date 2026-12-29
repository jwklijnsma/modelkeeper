#!/bin/bash
# Starts the panel ("serve") or its scheduler ("schedule"); anything else is passed on to
# modelkeeper itself, for example: modelkeeper-entrypoint modelkeeper:user you@example.net
# Only "serve" migrates the database and creates the first administrator.
set -euo pipefail

if [ "${1:-serve}" = healthcheck ]; then
  exec 3<>"/dev/tcp/127.0.0.1/${SERVER_PORT:-8080}"
  printf 'GET /up HTTP/1.0\r\nHost: localhost\r\n\r\n' >&3
  read -r _ status _ <&3
  [ "$status" = 200 ]
  exit
fi

role="${1:-serve}"

if [ -z "${APP_KEY:-}" ]; then
  if [ "$role" = serve ] && [ ! -s /data/app.key ]; then
    (umask 077; modelkeeper key:generate --show > /data/app.key.new && mv /data/app.key.new /data/app.key)
    echo "modelkeeper: new app key in /data/app.key (keep it: it decrypts the two-factor secrets)"
  fi
  for _ in $(seq 60); do [ -s /data/app.key ] && break; sleep 1; done
  APP_KEY="$(cat /data/app.key)"
  export APP_KEY
fi

case "$role" in
  serve)
    modelkeeper migrate --force
    modelkeeper modelkeeper:install
    if [ -n "${MK_ADMIN_EMAIL:-}" ]; then
      modelkeeper modelkeeper:user "$MK_ADMIN_EMAIL" --if-no-users
    fi
    modelkeeper modelkeeper:sync --wait 20 || echo "modelkeeper: the registry does not answer yet; the scheduler keeps trying"
    unset MK_ADMIN_PASSWORD
    exec modelkeeper
    ;;
  schedule)
    # The database is ready once the panel answers its first migration.
    for _ in $(seq 60); do modelkeeper migrate:status >/dev/null 2>&1 && break; sleep 1; done
    exec modelkeeper schedule:work
    ;;
  *)
    exec modelkeeper "$@"
    ;;
esac
