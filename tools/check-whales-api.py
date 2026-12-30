#!/usr/bin/env python3
from copy import deepcopy
import json
from pathlib import Path

import yaml
from jsonschema import Draft202012Validator, FormatChecker
from openapi_spec_validator import validate_spec
from referencing import Registry, Resource

root = Path(__file__).resolve().parents[1] / "shared/contracts/whales/v1"
path = root / "openapi.yaml"
api = yaml.safe_load(path.read_text())
# Bundle the five local JSON Schemas for the OpenAPI validator, which does not
# retain the document URI through nested Schema Object references.
bundled = deepcopy(api)
events = bundled["components"]["schemas"]["Event"]["oneOf"]
for i, event in enumerate(events):
    ref = event["$ref"]
    assert ref in {p.name for p in root.glob("*.schema.json")}
    events[i] = json.loads((root / ref).read_text())
validate_spec(bundled, base_uri=path.as_uri())
assert api["security"] == [{"bearerAuth": []}]
for methods in api["paths"].values():
    for method, operation in methods.items():
        if method in {"get", "put"}:
            assert operation.get("security", api["security"]) == api["security"]
            assert {"400", "401", "403", "500", "503"} <= operation["responses"].keys()

schemas = api["components"]["schemas"]
registry = Registry().with_resources(
    (p.as_uri(), Resource.from_contents(json.loads(p.read_text())))
    for p in root.glob("*.schema.json")
)

def validator(name):
    schema = {
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": path.as_uri(),
        "components": {"schemas": schemas},
        "$ref": f"#/components/schemas/{name}",
    }
    Draft202012Validator.check_schema(schema)
    return Draft202012Validator(schema, registry=registry, format_checker=FormatChecker())

request = json.loads((root / "examples/subscription-put.json").read_text())
assert request == schemas["PutSubscription"]["examples"][0]
put = validator("PutSubscription")
put.validate(request)
for field in ("unknown", "owner", "principal"):
    wrong = deepcopy(request)
    wrong[field] = "not-allowed"
    assert not put.is_valid(wrong), field
    wrong = deepcopy(request)
    wrong["spec"][field] = "not-allowed"
    assert not put.is_valid(wrong), field
for field, value in (
    ("symbols", ["BTC.*"]),
    ("events", ["observation.flow_burst.v2"]),
    ("symbols", []),
    ("max_age_ms", 0),
    ("max_age_ms", 86400001),
):
    wrong = deepcopy(request)
    wrong["spec"][field] = value
    assert not put.is_valid(wrong), field
for value in (-1, 9223372036854775808, "1"):
    wrong = deepcopy(request)
    wrong["expected_revision"] = value
    assert not put.is_valid(wrong), value

state = json.loads((root / "examples/subscription-state.json").read_text())
assert state["spec"] == request["spec"]
validator("Subscription").validate(state)
wrong = deepcopy(state)
wrong["applied_revision"] = 0
assert not validator("Subscription").is_valid(wrong)
known = deepcopy(state)
known["applied_revision"] = known["desired_revision"]
for instrument in known["instruments"]:
    instrument.update(state="unknown", reason="instrument_state_unavailable")
validator("Subscription").validate(known)


for name in ("flow-burst", "large-trade", "stream-status", "cross-market", "position-change"):
    event = json.loads((root / "examples" / f"{name}.json").read_text())
    observation = {"observation_id": "observation-" + "0" * 64, "event": event}
    validator("ObservationPage").validate({"items": [observation], "next_cursor": None})
    overview = {
        "observation": observation,
        "declaration": {"id": "risk-watch", "revision": 1, "spec": request["spec"]},
        "calculation_parameters": {"threshold_usdt": "10"},
        "source_states": [],
        "evidence_refs": ["segment-12/830-1060"],
    }
    validator("ObservationOverview").validate(overview)
    wrong = deepcopy(overview)
    wrong["observation"]["event"]["type"] = event["type"].replace(".v1", ".v2")
    assert not validator("ObservationOverview").is_valid(wrong), name
print("Whales OpenAPI 3.1: structure, authentication, declarations, snapshots and five event schemas OK")
