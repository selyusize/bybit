#!/bin/sh
set -eu
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
mkdir "$root/live" "$root/archives"
printf '[]\n' > "$root/profiles.json"
export BYBIT_HISTORY_ROOT="$root" BYBIT_HISTORY_BUDGET_GB=2
export WHALES_RESEARCH_PROFILE_FILE="$root/profiles.json" WHALES_RESEARCH_RUN_ID=fixture
docker compose --env-file /dev/null -f compose.yaml --profile record config --format json > "$root/base.json"
docker compose --env-file /dev/null -f compose.yaml -f compose.research.yaml --profile record config --format json > "$root/research.json"
python3 - "$root" <<'PY'
import json
import pathlib
import sys
root = pathlib.Path(sys.argv[1])
base, research = [json.loads((root / name).read_text())["services"]["whales"] for name in ("base.json", "research.json")]
assert "WHALES_RESEARCH_PROFILES" not in base["environment"]
assert "WHALES_RESEARCH_JOURNAL" not in base["environment"]
settings = research["environment"]
assert settings["WHALES_RESEARCH_JOURNAL"] == "/history/live/fixture.control.ndjson"
profile, = [v for v in research["volumes"] if v["target"] == settings["WHALES_RESEARCH_PROFILES"]]
assert pathlib.Path(profile["source"]).resolve() == (root / "profiles.json").resolve()
assert profile["read_only"] and not profile["bind"].get("create_host_path", False)
assert research["read_only"] and len(research["volumes"]) == len(base["volumes"]) + 1
PY
unset WHALES_RESEARCH_RUN_ID
if docker compose --env-file /dev/null -f compose.yaml -f compose.research.yaml --profile record config --quiet 2>/dev/null; then
    echo "Не задан уникальный идентификатор журнала" >&2
    exit 1
fi
