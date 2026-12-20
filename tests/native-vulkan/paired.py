"""Controlled paired GTX test. Usage: python3 tests/native-vulkan/paired.py OUTPUT_DIR"""
import csv
import math
import os
from pathlib import Path
import re
import shutil
import statistics
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
APP = ROOT / "target/release/larp"


def percentile(values, percent):
    return sorted(values)[math.ceil(len(values) * percent / 100) - 1]


def run(cache, warm, log):
    env = dict(os.environ, SMOKE_REQUIRE_1660_SUPER="1", SMOKE_TRACE_FRAMES="1")
    for var in ("VK_ICD_FILENAMES", "VK_DRIVER_FILES", "VK_ADD_DRIVER_FILES"):
        env.pop(var, None)
    with log.open("w") as f:
        subprocess.run([APP, "probe", cache], check=True, env=env, stdout=f, stderr=f)
    text = log.read_text()
    if not all(token in text for token in (
        "GTX 1660 SUPER", "vendor=10de", "interactive_creates=0",
        "loading_creates=2", f"cache_loaded={str(warm).lower()}",
    )):
        raise RuntimeError(f"Invalid device, pipeline count or cache state in {log}")
    samples = [tuple(map(int, line.split()[1:])) for line in text.splitlines()
               if line.startswith("frame_ns ")]
    if len(samples) != 120 or any(a+b != t or i != j for j, (i,a,b,t) in enumerate(samples)):
        raise RuntimeError(f"Incomplete capture in {log}")
    heaps = re.findall(r"Local heap 0 budget=(\d+) usage=(\d+)", text)
    if len(heaps) != 3:
        raise RuntimeError("This test requires VK_EXT_memory_budget")
    return samples, [int(x) for x in heaps[-1]], [
        int(re.search(rf"driver_{stage}_create_ns=(\d+)", text)[1])
        for stage in ("compute", "graphics")
    ]


def main(out):
    if out == ROOT or ROOT in out.parents:
        raise ValueError("Keep measurements outside the repository")
    out.mkdir(mode=0o700, parents=True, exist_ok=False)
    all_samples = {"cold": [], "warm": []}
    stats = {"cold": [], "warm": []}
    with tempfile.TemporaryDirectory() as tmp, (out / "rounds.tsv").open("w") as f:
        writer = csv.writer(f, delimiter="\t")
        writer.writerow("pair position cache p50_ns p95_ns p99_ns max_ns heap0_budget_B heap0_usage_B create_compute_ns create_graphics_ns".split())
        seed = Path(tmp) / "seed"
        run(seed, False, out / "seed.log")
        for pair in range(1, 21):
            for pos, warm in enumerate((False, True) if pair % 2 else (True, False), 1):
                kind = "warm" if warm else "cold"
                path = Path(tmp) / f"{pair}-{kind}"
                if warm:
                    shutil.copytree(seed, path)
                rows, heap, creation = run(path, warm, out / f"{pair:02d}-{kind}.log")
                all_samples[kind].extend(rows)
                times = [r[-1] for r in rows]
                row = [percentile(times, p) for p in (50, 95, 99, 100)] + heap + creation
                stats[kind].append(row)
                writer.writerow([pair, pos, kind, *row])
                f.flush()
    for kind, rows in all_samples.items():
        print(kind, "median per column", list(map(statistics.median, zip(*stats[kind]))))
        for i, label in enumerate(("compute", "draw", "total"), 1):
            print(label, "pooled ns", [percentile([r[i] for r in rows], p) for p in (50,95,99,100)])
        slow = [r for r in rows if r[-1] >= 1_000_000]
        print(">=1ms total / compute dominant / first frame",len(slow),
              sum(r[1]>r[2] for r in slow),sum(r[0]==0 for r in slow))
    diffs = [b[2]-a[2] for a,b in zip(stats["cold"],stats["warm"])]
    print("warm p99 greater in", sum(d>0 for d in diffs), "of", len(diffs),
          "median paired delta ns",statistics.median(diffs))


if __name__ == "__main__":
    main(Path(sys.argv[1]).resolve())
