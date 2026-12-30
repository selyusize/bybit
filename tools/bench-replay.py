#!/usr/bin/env python3
import argparse
import datetime
import hashlib
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import time

SESSION = "10000000-0000-0000-0000-000000000001"
START_MS = 1797724800000
DAY_MS = 86400000


def generate(directory, count, frames):
    paths = []
    step_ms = 30 * DAY_MS // (count * frames)
    for index in range(count):
        first = index * frames + 1
        last = first + frames - 1
        path = directory / f"binance-{SESSION}-{first:016d}.zst"
        raw_bytes = 0
        with path.open("wb") as target, subprocess.Popen(
            ["zstd", "-q", "-3", "-c"],
            stdin=subprocess.PIPE, stdout=target,
        ) as compressor:
            for seq in range(first, last + 1):
                ts = START_MS + (seq - 1) * step_ms
                symbol = "BTCUSDT" if seq % 2 else "ETHUSDT"
                event = {
                    "e": "aggTrade", "E": ts, "s": symbol, "a": seq,
                    "p": "50000" if seq % 2 else "3500", "q": "0.02",
                    "f": seq * 4, "l": seq * 4 + 3, "T": ts,
                    "m": bool(seq % 3),
                }
                raw = {
                    "venue": "binance", "session_id": SESSION, "sequence": seq,
                    "received_at": datetime.datetime.fromtimestamp(
                        ts / 1000, datetime.timezone.utc
                    ).isoformat(timespec="milliseconds").replace("+00:00", "Z"),
                    "adapter_version": "synthetic-bench",
                    "payload": json.dumps(event, separators=(",", ":")),
                }
                line = json.dumps(raw, separators=(",", ":")).encode() + b"\n"
                raw_bytes += len(line)
                compressor.stdin.write(line)
            compressor.stdin.close()
            if compressor.wait():
                raise RuntimeError("zstd failed")
        with path.open("rb") as source:
            digest = hashlib.file_digest(source, "sha256").hexdigest()
        manifest = {
            "version": 1, "key": f"live/{path.name}",
            "stored_bytes": path.stat().st_size, "session_id": SESSION,
            "first": first, "last": last, "bytes": raw_bytes, "sha256": digest,
            "end": "shutdown" if index == count - 1 else "rotation",
        }
        path.with_suffix(".json").write_text(json.dumps(manifest), encoding="utf-8")
        paths.append(path)
    return paths, step_ms


def benchmark(binary, paths, expected, step_ms):
    started = time.monotonic()
    process = subprocess.Popen(
        [str(binary), "replay", "--ndjson", *map(str, paths)],
        stdout=subprocess.PIPE,
    )
    lines = 0
    gaps = 0
    events = 0
    last = b""
    with process.stdout:
        for line in process.stdout:
            lines += 1
            gaps += line.startswith(b'{"kind":"gap"')
            events += line.startswith(b'{"kind":"event"')
            last = line
    _, status, usage = os.wait4(process.pid, 0)
    process.returncode = os.waitstatus_to_exitcode(status)
    elapsed = time.monotonic() - started
    if process.returncode or lines != expected + 1 or events != expected or gaps:
        raise RuntimeError(f"replay failed: exit={process.returncode}, lines={lines}, gaps={gaps}")
    summary = json.loads(last)
    if summary.get("kind") != "summary" or summary["duplicate_trades"] or summary["conflicting_trades"]:
        raise RuntimeError(f"unexpected summary: {summary}")
    rss_bytes = usage.ru_maxrss if sys.platform == "darwin" else usage.ru_maxrss * 1024
    return {
        "segments": len(paths), "events": expected, "gap_rows": gaps,
        "synthetic_days": round(expected * step_ms / DAY_MS, 2),
        "wall_seconds": round(elapsed, 3),
        "events_per_second": round(expected / elapsed),
        "peak_rss_mib": round(rss_bytes / (1024 * 1024), 2),
        "summary": summary,
    }


def main():
    parser = argparse.ArgumentParser(description="Synthetic local NDJSON replay benchmark")
    parser.add_argument("binary", type=pathlib.Path)
    parser.add_argument("--segments", type=int, default=10)
    parser.add_argument("--frames-per-segment", type=int, default=100000)
    args = parser.parse_args()
    if not 1 <= args.segments <= 20 or not 1 <= args.frames_per_segment <= 200000:
        parser.error("limits: 1..20 segments; 1..200000 frames per segment")
    with tempfile.TemporaryDirectory(prefix="whales-synthetic-") as directory:
        paths, step = generate(pathlib.Path(directory), args.segments, args.frames_per_segment)
        results = [benchmark(args.binary.resolve(), paths[:1], args.frames_per_segment, step)]
        if len(paths) > 1:
            results.append(benchmark(args.binary.resolve(), paths, len(paths) * args.frames_per_segment, step))
        print(json.dumps({"synthetic": True, "results": results}, indent=2))


if __name__ == "__main__":
    main()
