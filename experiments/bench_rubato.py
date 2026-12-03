"""Run the frozen main-100 rubato panel; both maps go through bench_audio."""
import argparse
import json
import re
import subprocess
from pathlib import Path
from statistics import mean

ROOT = Path(__file__).resolve().parents[1]
VARIABLE = ("hall world-fragments-i world-fragments-iii swan-song sedap-malam "
            "skia bubble-dream fluffy m1lli0n-pp do-i-smile").split()


def score_rows(report, ids):
    rows = {}
    for line in report.splitlines():
        fields = line.split()
        if not fields or fields[0] not in ids:
            continue
        # Anchor to the numeric suffix; the Result column can have several words.
        match = re.search(r"([\d.]+)%\s+(-|\d+/\d+)\s+(\d+)\s+(\d+)/(\d+)\s+"
                          r"\([\d.]+%\)\s+(\d+)\s*$", line)
        if not match:
            raise ValueError(f"unexpected bench_audio row: {line}")
        coverage, cuts, extras, hits, reference, unmatched = match.groups()
        matched, total = (0, 0) if cuts == "-" else map(int, cuts.split("/"))
        rows[fields[0]] = (float(coverage), matched, total, int(extras),
                           int(hits), int(reference), int(unmatched))
    if set(rows) != set(ids):
        raise ValueError("missing bench_audio scores")
    return rows


def summary(rows):
    bpm, cuts, total, extras, hits, reference, unmatched = zip(*rows)
    h, n, u = sum(hits), sum(reference), sum(unmatched)
    return (f"{2*h/(n+h+u):.3f} | {h}/{n} | {u} | {mean(bpm):.1f}% | "
            f"{sum(cuts)}/{sum(total)} | {sum(extras)}")


def excerpt_catalog(out, references):
    # Trim reference events only for scoring. Both endpoints below are chart
    # anchors or the official comparison end; predictions remain full-song.
    cases = []
    for name, start, end in [("hall", 289.787, 302.848), ("skia", 157.439032, 170.8)]:
        source = references[name]
        ref = json.loads(source.read_text())
        ref["files"]["audio"] = str(source.parent / ref["files"]["audio"])
        ref["tempo"] = [e for e in ref["tempo"] if e["time"] >= start]
        if ref["tempo"][0]["time"] != start:
            raise ValueError(f"missing excerpt anchor for {name}")
        path = out / f"{name}-excerpt.json"
        path.write_text(json.dumps(ref))
        cases.append(dict(id=name, group="variable", reference=str(path), comparison_end=end))
    catalog = out / "excerpts.json"
    catalog.write_text(json.dumps(cases))
    return catalog


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out-dir", type=Path, required=True)
    parser.add_argument("--bin-dir", type=Path, default=ROOT / "target/release")
    args = parser.parse_args()
    out = args.out_dir.resolve()
    bins = args.bin_dir.resolve()
    for method in ("v1", "dp"):
        (out / method).mkdir(parents=True, exist_ok=True)
    catalog = json.loads((ROOT / "benchmark/cases.json").read_text())
    references = {c["id"]: ROOT / c["reference"] for c in catalog}
    pool = sorted(c["id"] for c in catalog if c["group"] == "constant")
    controls = [pool[i * (len(pool)-1) // 9] for i in range(10)]
    ids = VARIABLE + controls

    def bench(*options, selected=ids):
        return subprocess.check_output([bins / "bench_audio", "--jobs", "4", *options, *selected],
                                       cwd=ROOT, text=True)

    (out / "v1-direct.txt").write_text(bench("--auto-range", "--write-predictions", out / "v1"))
    for name in ids:
        ref = references[name]
        audio = ref.parent / json.loads(ref.read_text())["files"]["audio"]
        # The decoder only sees the audio path. No reference tempo, beats or
        # evaluation interval enter the tracker or its stationary decision.
        with (out / "dp" / f"{name}.json").open("w") as f:
            subprocess.run([bins / "examples/rubato_dp", audio], stdout=f, check=True)

    excerpts = excerpt_catalog(out, references)
    methods = {}
    for method in ("v1", "dp"):
        report = bench("--candidate-dir", out / method)
        (out / f"{method}.txt").write_text(report)
        methods[method] = score_rows(report, ids)
        names = ["hall", "skia"]
        excerpt = bench("--candidate-dir", out / method, "--catalog", excerpts, selected=names)
        (out / f"{method}-excerpts.txt").write_text(excerpt)
        for name, row in score_rows(excerpt, names).items():
            methods[method][name + " 片段"] = row
    print("| 曲目 | 方法 | 拍点 F1 | 命中拍 / 参考拍 | 未匹配输出拍 | BPM 正确时长占比 | 命中切点 / 参考切点 | 多报切点 |")
    print("|---|---|---:|---:|---:|---:|---:|---:|")
    for label, group in [("变速 10 首", VARIABLE), ("恒速 10 首", controls),
                         *((name, [name]) for name in ids + ["hall 片段", "skia 片段"])]:
        for method, scores in methods.items():
            print(f"| {label} | {method.upper()} | {summary([scores[k] for k in group])} |")


if __name__ == "__main__":
    main()
