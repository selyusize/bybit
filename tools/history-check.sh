#!/bin/sh
# Local macOS preflight. Never create missing paths on the startup disk.
set -eu

fail() {
    echo "$1" >&2
    exit 1
}

setting() {
    sed -n "s/^$1=//p" .env
}

test -r .env || fail "Нет локальных настроек истории в .env"
root=${BYBIT_HISTORY_ROOT:-$(setting BYBIT_HISTORY_ROOT)}
uuid=$(setting BYBIT_HISTORY_VOLUME_UUID)
budget=$(setting BYBIT_HISTORY_BUDGET_GB)
case "$budget" in ''|*[!0-9]*) fail "Укажите бюджет истории в целых ГБ" ;; esac

volume=$(dirname "$root")
test -n "$uuid" && test -d "$volume" || fail "Внешний том истории недоступен"
info=$(diskutil info -plist "$volume") || fail "Не удалось проверить том истории"
property() {
    printf '%s' "$info" | plutil -extract "$1" raw -
}

test "$(property MountPoint)" = "$volume" &&
    test "$(property Internal)" = false &&
    test "$(property VolumeUUID)" = "$uuid" || fail "Подключите настроенный внешний SSD"

for dir in "$root" "$root/archives" "$root/live"; do
    test -d "$dir" && test ! -L "$dir" && test -w "$dir" &&
        test "$(stat -f %d "$dir")" = "$(stat -f %d "$volume")" ||
        fail "Каталог истории недоступен на SSD — $dir"
done

usage=$(du -sk "$root")
used_kib=${usage%%[[:space:]]*}
used=$((used_kib * 1024))
limit=$((budget * 1000000000))
echo "История $root — занято $used байт, бюджет $budget ГБ"
test "$used" -lt "$limit" || fail "Бюджет истории исчерпан"
df -h "$root"
