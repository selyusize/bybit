#!/bin/sh
set -eu

psql --set=ON_ERROR_STOP=1 --username "$POSTGRES_USER" --dbname "$POSTGRES_DB" <<'SQL'
\getenv app_password WHALES_DB_APP_PASSWORD
\getenv db_name POSTGRES_DB
CREATE ROLE whales_app LOGIN PASSWORD :'app_password' NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION;
REVOKE CONNECT ON DATABASE :"db_name" FROM PUBLIC;
GRANT CONNECT ON DATABASE :"db_name" TO whales_app;
REVOKE ALL ON SCHEMA public FROM PUBLIC;
GRANT USAGE ON SCHEMA whales TO whales_app;
GRANT SELECT, INSERT ON whales.observations, whales.outbox TO whales_app;
GRANT UPDATE (first_attempt_at, prepared_payload, sent_at, suppressed_at, suppression_reason) ON whales.outbox TO whales_app;
GRANT SELECT ON whales.subscriptions, whales.subscription_revisions, whales.runtime_watermark TO whales_app;
GRANT INSERT (id, owner, desired_revision) ON whales.subscriptions TO whales_app;
GRANT INSERT (id, revision, spec) ON whales.subscription_revisions TO whales_app;
GRANT UPDATE (desired_revision) ON whales.subscriptions TO whales_app;
ALTER ROLE whales_app SET statement_timeout = '5s';
ALTER ROLE whales_app SET lock_timeout = '4s';
ALTER ROLE whales_app SET idle_in_transaction_session_timeout = '10s';
SQL
