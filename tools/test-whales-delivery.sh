#!/bin/sh
set -eu

cd "$(dirname "$0")/.."
project="whales-delivery-test-$(openssl rand -hex 6)"
export WHALES_DB_OWNER_PASSWORD="$(openssl rand -hex 24)"
export WHALES_DB_APP_PASSWORD="$(openssl rand -hex 24)"
export WHALES_NATS_OP_ADMIN_PASSWORD="$(openssl rand -hex 24)"
export WHALES_NATS_OP_PUBLISH_PASSWORD="$(openssl rand -hex 24)"
export WHALES_NATS_SHADOW_ADMIN_PASSWORD="$(openssl rand -hex 24)"
export WHALES_NATS_SHADOW_PUBLISH_PASSWORD="$(openssl rand -hex 24)"

stack() {
    docker compose -p "$project" -f compose.delivery.yaml -f compose.delivery.test.yaml --profile delivery "$@"
}
cleanup() {
    stack down --volumes --remove-orphans
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
stack up -d --wait --wait-timeout 90

pg_address=$(stack port whales-postgres 5432)
nats_address=$(stack port whales-nats 4222)
case "$pg_address" in 127.0.0.1:*) ;; *) exit 2 ;; esac
case "$nats_address" in 127.0.0.1:*) ;; *) exit 2 ;; esac
export WHALES_TEST_PG_DSN="host=127.0.0.1 port=${pg_address##*:} user=whales_owner dbname=whales_test_delivery password=$WHALES_DB_OWNER_PASSWORD"
export WHALES_TEST_PG_APP_DSN="host=127.0.0.1 port=${pg_address##*:} user=whales_app dbname=whales_test_delivery password=$WHALES_DB_APP_PASSWORD"
export WHALES_TEST_NATS_URL="nats://$nats_address"
cargo test --locked --manifest-path hunters/whales/Cargo.toml --test delivery_postgres --test delivery_jetstream --test subscriptions_postgres -- --ignored --nocapture
