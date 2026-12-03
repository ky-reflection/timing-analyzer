#!/usr/bin/env python3
"""Extract an osu! timing template with its matching audio from a public OSZ."""

import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import zipfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("chart", help="case-sensitive chart path inside the archive")
    parser.add_argument("output", type=Path)
    parser.add_argument("--release", required=True)
    parser.add_argument("--url", required=True)
    parser.add_argument("--original-bms")
    parser.add_argument("--style", required=True)
    parser.add_argument("--shift-ms", type=float, default=0.0, help="verified offset for the decoder's audio time origin")
    parser.add_argument("--end", type=float, required=True, help="end of the scored interval, in decoded audio seconds")
    args = parser.parse_args()

    with zipfile.ZipFile(args.archive) as archive:
        raw = archive.read(args.chart)
        lines = raw.decode("utf-8-sig").splitlines()
        section = None
        headers, events = {}, {}
        for line in lines:
            line = line.strip()
            if line.startswith("[") and line.endswith("]"):
                section = line[1:-1]
            elif section in {"General", "Metadata"} and ":" in line:
                key, value = map(str.strip, line.split(":", 1))
                headers[key] = value
            elif section == "TimingPoints" and line and not line.startswith("//"):
                fields = line.split(",")
                if fields[6] == "1":
                    time = round((float(fields[0]) + args.shift_ms) / 1000, 9)
                    if time < args.end:
                        events[time] = round(60000 / float(fields[1]), 8)
        audio_member = PurePosixPath(args.chart).parent / headers["AudioFilename"].replace("\\", "/")
        audio = archive.read(str(audio_member))

    args.output.mkdir(parents=True, exist_ok=True)
    name = "audio" + audio_member.suffix.lower()
    (args.output / name).write_bytes(audio)
    reference = {
        "id": args.output.name,
        "title": headers.get("TitleUnicode") or headers["Title"],
        "artist": headers.get("ArtistUnicode") or headers["Artist"],
        "style": args.style,
        "source": {
            "release": args.release,
            "archive": args.url,
            "chart": args.chart,
            "chart_sha256": hashlib.sha256(raw).hexdigest(),
            "audio_sha256": hashlib.sha256(audio).hexdigest(),
            "method": "uninherited timing points in the matching osu! template",
            "template_time_shift_ms": args.shift_ms,
        },
        "files": {"audio": name},
        "comparison_end": args.end,
        "tempo": [{"time": time, "bpm": bpm} for time, bpm in sorted(events.items())],
    }
    if args.original_bms:
        reference["source"]["original_bms"] = args.original_bms
    (args.output / "expected.json").write_text(json.dumps(reference, ensure_ascii=False, indent=2) + "\n")
    print(args.output, len(events), "timing points")


if __name__ == "__main__":
    main()
