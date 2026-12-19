"""Compare the Rust CLI against an exhaustive scan of open bins per input."""

from collections import defaultdict
from fractions import Fraction
import json
from pathlib import Path
from random import Random
import subprocess
import sys
import tempfile


def reference(rows, config):
    budget = config.get("max_rewrite_bytes")
    left = sum(r["size_bytes"] for r in rows) if budget is None else budget
    target = config["target_bytes"]
    cap = target if budget is None else min(target, budget)
    parts = defaultdict(list)
    skipped = {}
    for row in rows:
        size = row["size_bytes"]
        key = tuple(sorted(row["partition"].items()))
        part = parts[key]
        if row.get("has_deletion_vector"):
            reason = "deletion_vector"
        elif not size:
            reason = "empty"
        elif size >= target:
            reason = "at_or_above_target"
        elif size > config["max_input_bytes"]:
            reason = "above_input_limit"
        elif size >= cap:
            reason = "budget_too_small"
        else:
            part.append((-size, row["path"]))
            continue
        skipped[row["path"]] = reason

    groups = []
    for key in sorted(parts):
        bins = []
        for negative, path in sorted(parts[key]):
            size = -negative
            fits = [(cap - used - size, i) for i, (used, _) in enumerate(bins)
                    if used + size <= cap]
            if fits:
                index = min(fits)[1]
                bins[index][0] += size
                bins[index][1].append(path)
            else:
                bins.append([size, [path]])
        for used, paths in bins:
            if len(paths) == 1:
                skipped[paths[0]] = "singleton"
            else:
                groups.append((used, paths))

    selected, deferred = [], []
    for used, paths in sorted(groups, key=lambda g: Fraction(1 - len(g[1]), g[0])):
        if used <= left:
            selected.append((used, paths))
            left -= used
        else:
            deferred.append((used, paths))
    return selected, deferred, skipped


def verify(rows, config, result):
    expected = reference(rows, config)
    assert result["config"] == config
    index = {row["path"]: row for row in rows}
    represented = []
    for mode, groups in zip(("selected", "deferred"), expected[:2]):
        actual = []
        for group in result[mode]:
            paths = [entry["path"] for entry in group["files"]]
            assert len(paths) >= 2
            for item in group["files"]:
                row = index[item["path"]]
                assert group["partition"] == row["partition"]
                assert row["size_bytes"] == item["size_bytes"]
            total = sum(index[p]["size_bytes"] for p in paths)
            assert total == group["bytes"] <= config["target_bytes"]
            actual.append((total, paths))
            represented.extend(paths)
        assert actual == groups

    skipped = {x["file"]["path"]: x["reason"] for x in result["skipped"]}
    assert skipped == expected[2]
    for entry in result["skipped"]:
        item = entry["file"]
        assert item == {"has_deletion_vector": False, **index[item["path"]]}
        represented.append(item["path"])
    assert sorted(represented) == sorted(index)
    read = sum(used for used, _ in expected[0])
    saved = sum(len(paths) - 1 for _, paths in expected[0])
    assert result["summary"] == dict(
        files_before=len(rows), files_after=len(rows) - saved, files_removed=saved,
        total_bytes=sum(r["size_bytes"] for r in rows),
        partitions=len({tuple(sorted(r["partition"].items())) for r in rows}),
        read_bytes=read, estimated_write_bytes=read, estimated_io_bytes=2 * read,
    )


def main(binary):
    rng = Random(451)
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / "config.json"
        for case in range(100):
            target = rng.randint(2, 250)
            config = dict(target_bytes=target, max_input_bytes=rng.randint(1, target),
                          max_rewrite_bytes=rng.choice([None, 0, target // 2, target * 3, 911]))
            path.write_text(json.dumps(config), encoding="utf-8")
            rows = [
                dict(path=f"file-{i}.parquet", size_bytes=rng.randint(0, target + 2),
                     partition={"day": str(i % 2), "region": str(rng.randrange(3))},
                     has_deletion_vector=rng.random() < 0.05)
                for i in range(rng.randint(0, 240))
            ]

            def run():
                data = "\n".join(map(json.dumps, rows)).encode()
                return subprocess.check_output([binary, "-", "--config", path], input=data)

            raw = run()
            verify(rows, config, json.loads(raw))
            rng.shuffle(rows)
            assert raw == run(), f"unstable output for case {case}"
    print("ORACLE 100 snapshots matched, including 100 shuffled replays")


if __name__ == "__main__":
    main(sys.argv[1])
