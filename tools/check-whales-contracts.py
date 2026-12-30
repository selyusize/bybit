#!/usr/bin/env python3
from copy import deepcopy
import json
from pathlib import Path

from jsonschema import Draft202012Validator, FormatChecker

root = Path(__file__).resolve().parents[1] / "shared/contracts/whales/v1"
names = ("flow-burst", "large-trade", "stream-status", "cross-market", "position-change")

for name in names:
    schema = json.loads((root / f"{name}.schema.json").read_text())
    example = json.loads((root / "examples" / f"{name}.json").read_text())
    Draft202012Validator.check_schema(schema)
    validator = Draft202012Validator(schema, format_checker=FormatChecker())
    validator.validate(example)
    wrong = deepcopy(example)
    wrong["type"] = wrong["type"].replace(".v1", ".v2")
    assert not validator.is_valid(wrong), name
    wrong = deepcopy(example)
    wrong["unknown"] = True
    assert not validator.is_valid(wrong), name
    wrong = deepcopy(example)
    wrong["data"]["unknown"] = True
    assert not validator.is_valid(wrong), name
    wrong = deepcopy(example)
    wrong["data"]["applied_revision"] = 0
    assert not validator.is_valid(wrong), name
    wrong = deepcopy(example)
    wrong["data"]["symbol"] = "BTC.*"
    assert not validator.is_valid(wrong), name
    wrong = deepcopy(example)
    wrong["occurred_at"] = "yesterday"
    assert not validator.is_valid(wrong), name
    for field in example["data"]:
        wrong = deepcopy(example)
        del wrong["data"][field]
        assert not validator.is_valid(wrong), (name, field)
    for field in ("buy_usdt", "price", "before_qty"):
        if field in example["data"]:
            wrong = deepcopy(example)
            wrong["data"][field] = 100
            assert not validator.is_valid(wrong), (name, field)
    print(f"{name}: schema, example and negative cases OK")
