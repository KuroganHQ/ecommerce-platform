#!/usr/bin/env bash
# Runs a command against a Postgres of its own: `scripts/with-test-db.sh <command...>`.
# `CREATE DATABASE` copies template1, so migrating template1 once gives every #[sqlx::test] a
# migrated database.
set -euo pipefail
cd "$(dirname "$0")/.."

image="$(sed -n 's/^ *image: \(postgres:.*\)$/\1/p' docker-compose.yml)"

id="$(docker run --detach --rm --publish 127.0.0.1::5432 \
  --label ecommerce-test-db --tmpfs /var/lib/postgresql/data --shm-size 1g \
  --env POSTGRES_PASSWORD=test --env APP_OWNER_PASSWORD=test \
  --env APP_RUNTIME_PASSWORD=test --env AUTH_DB_PASSWORD=test \
  --volume "$PWD/docker/postgres/init-roles.sh:/docker-entrypoint-initdb.d/10-init-roles.sh:ro" \
  --entrypoint timeout "$image" --kill-after=10 1h docker-entrypoint.sh postgres \
  -c fsync=off -c synchronous_commit=off -c full_page_writes=off \
  -c max_connections=400 -c shared_buffers=512MB)"
trap 'docker rm --force --volumes "$id" >/dev/null' EXIT

for _ in {1..150}; do
  docker exec "$id" pg_isready -q -h 127.0.0.1 -U postgres -d app && ready=1 && break
  sleep 0.2
done
[[ -n "${ready:-}" ]] || { docker logs --tail 20 "$id" >&2; echo "test-db: Postgres did not start" >&2; exit 1; }

docker exec "$id" psql -q -U postgres -c 'ALTER DATABASE template1 OWNER TO app_owner'
server="postgres://app_owner:test@$(docker port "$id" 5432/tcp | head -n 1)"
DATABASE_URL="$server/template1" cargo run --quiet --locked -p api -- migrate

DATABASE_URL="$server/app_test" "$@"
