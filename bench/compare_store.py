"""Compare medians from two bench/store_bench.py output directories."""
import argparse
import json
from pathlib import Path
from statistics import median


def medians(directory):
    rows = json.loads((directory / "rows.json").read_text())
    if not rows:
        raise ValueError(f"No measurements in {directory}")
    result = {}
    for name in sorted({row["name"] for row in rows}):
        samples = [row for row in rows if row["name"] == name]
        labels = {row["label"] for row in samples}
        if len(labels) != len(samples) or len(labels) < 3:
            raise ValueError(f"Need at least three distinct measured rounds for {name}")
        result[name] = (labels, median(r["rps"] for r in samples), median(r["p95"] for r in samples))
    return result


def compare(before, after, tolerance):
    if before.keys() != after.keys():
        raise ValueError("Both runs need identical workloads")
    failed = []
    print("workload          previous  candidate    change  p95 ms (before/after)")
    for name, (labels, baseline, old_p95) in before.items():
        new_labels, current, p95 = after[name]
        if labels != new_labels:
            raise ValueError(f"Different measured rounds for {name}")
        change = 100 * (current / baseline - 1)
        print(f"{name:<16} {baseline:9.0f} {current:10.0f} {change:+8.2f}%  {old_p95:.3f}/{p95:.3f}")
        if change < -tolerance:
            failed.append(name)
    if failed:
        raise SystemExit("Throughput below threshold for " + ", ".join(failed))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("previous", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("--max-loss", type=float, required=True, help="Permitted throughput loss in percent")
    args = parser.parse_args()
    if not 0 <= args.max_loss <= 100:
        parser.error("--max-loss must be between 0 and 100")
    compare(medians(args.previous), medians(args.candidate), args.max_loss)
