#!/bin/sh
set -eu

case "$1" in
    check|build) ;;
    *) exit 2 ;;
esac

# Отдельное присваивание сохраняет код ошибки обнаружения пакетов.
manifests=$(cargo run --quiet --locked --manifest-path tools/archtest/Cargo.toml -- --list-manifests)
if [ -z "$manifests" ]; then
    echo "Пакетов сервисов и shared/ пока нет. Собирать нечего."
    exit 0
fi

printf '%s\n' "$manifests" | while IFS= read -r manifest; do
    echo "$1 $manifest"
    if [ "$1" = build ]; then
        cargo build --locked --release --manifest-path "$manifest" </dev/null
    else
        cargo fmt --manifest-path "$manifest" -- --check </dev/null
        cargo clippy --locked --manifest-path "$manifest" --all-targets --no-deps -- -D warnings </dev/null
        cargo test --locked --manifest-path "$manifest" --all-targets </dev/null
        if [ -f "${manifest%/*}/src/lib.rs" ]; then
            cargo test --locked --manifest-path "$manifest" --doc </dev/null
        fi
    fi
done
