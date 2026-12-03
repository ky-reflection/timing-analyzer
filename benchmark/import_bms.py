#!/usr/bin/env python3
"""Render a static BMS chart's keysounds and export its independent timing grid."""

import argparse
from collections import defaultdict
from fractions import Fraction
import hashlib
import json
import math
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import wave

RATE = 44100


def read_chart(path, *, include_bgm=True):
    raw = path.read_bytes()
    try:
        text = raw.decode("utf-8-sig")
    except UnicodeDecodeError:
        text = raw.decode("cp932", errors="replace")
    headers = {}
    data = []
    measures = defaultdict(lambda: Fraction(1))
    for line in text.splitlines():
        if match := re.fullmatch(r"#(\d{3})([0-9a-zA-Z]{2}):\s*(\S+)", line.strip()):
            measure, channel, values = match.groups()
            measure, channel = int(measure), channel.upper()
            if channel == "02":
                measures[measure] = Fraction(values)
            else:
                data.append((measure, channel, values.upper()))
        elif match := re.fullmatch(r"#(\w+)\s+(.+)", line.strip()):
            key, value = match.groups()
            key = key.upper()
            if key in {"RANDOM", "SETRANDOM", "SWITCH", "BPMCHANGE", "STP"}:
                raise ValueError(f"unsupported BMS directive #{key}")
            headers[key] = value
    if headers.get("LNTYPE", "1") != "1":
        raise ValueError("only LNTYPE 1 is supported")

    starts = [Fraction(0)]
    for measure in range(max(line[0] for line in data) + 1):
        starts.append(starts[-1] + 4 * measures[measure])
    notes, tempos, stops = defaultdict(list), {}, {}
    long_notes = defaultdict(list)
    for measure, channel, values in data:
        if channel not in {"01", "03", "08", "09"} and not (
            channel[0] in "1256" and channel[1] in "123456789"
        ):
            continue
        if len(values) % 2:
            raise ValueError(f"odd object sequence length at measure {measure}")
        for i in range(0, len(values), 2):
            token = values[i:i + 2]
            if token == "00":
                continue
            beat = starts[measure] + 4 * measures[measure] * Fraction(i, len(values))
            if channel == "03":
                tempos[beat] = Fraction(int(token, 16))
            elif channel == "08":
                tempos[beat] = Fraction(headers[f"BPM{token}"])
            elif channel == "09":
                stops[beat] = Fraction(headers[f"STOP{token}"]) / 48
            elif channel[0] in "56":
                long_notes[channel].append((beat, token))
            elif channel == "01":
                if include_bgm:
                    notes[beat].append(token)
            elif token != headers.get("LNOBJ", "").upper():
                notes[beat].append(token)
    for lane in long_notes.values():
        for beat, token in sorted(lane)[::2]:
            notes[beat].append(token)
    return headers, notes, tempos, stops, starts[-1], hashlib.sha256(raw).hexdigest()


def timing(headers, notes, tempos, stops, last_beat):
    bpm = Fraction(headers["BPM"])
    time = previous = Fraction(0)
    first_reference_beat = math.ceil(min(notes))
    grid = set(range(first_reference_beat, math.ceil(last_beat) + 1))
    scheduled, events, beats = [], [], []
    for beat in sorted(notes.keys() | tempos.keys() | stops.keys() | grid):
        time += (beat - previous) * 60 / bpm
        previous = beat
        if beat in tempos:
            bpm = tempos[beat]
        if beat == first_reference_beat or (beat in tempos and beat > first_reference_beat):
            events.append({"time": round(float(time), 9), "bpm": float(bpm)})
        if beat in grid:
            beats.append(round(float(time), 9))
        if beat in notes:
            scheduled.extend((round(time * RATE), token) for token in notes[beat])
        if beat in stops:
            time += stops[beat] * 60 / bpm
    return scheduled, events, beats


def screen_gimmicks(headers, notes, tempos, stops, last_beat):
    """Flag potential performance/scroll-gimmick BPM or STOP events in a BMS chart."""
    warnings = []
    if stops:
        warnings.append(f"{len(stops)} #09 STOP event(s) present (check if visual freeze)")
    if not tempos:
        return warnings
    note_beats = sorted(notes.keys())
    bpm = Fraction(headers["BPM"])
    points = sorted(tempos.items())
    for idx, (beat, val) in enumerate(points):
        next_beat = points[idx + 1][0] if idx + 1 < len(points) else last_beat
        span_beats = float(next_beat - beat)
        span_sec = float((next_beat - beat) * 60 / val) if val > 0 else 0.0
        n_notes = sum(1 for b in note_beats if beat < b < next_beat)
        reasons = []
        if span_beats < 0.25 or span_sec < 0.06:
            reasons.append(f"micro-window ({span_sec * 1000:.1f} ms, {span_beats:.2f} beats)")
        if n_notes == 0 and span_beats > 0:
            reasons.append("no audio/playable events inside window")
        if val <= 30 or val >= 500:
            reasons.append(f"extreme BPM ({float(val):.2f})")
        if reasons:
            warnings.append(
                f"beat {float(beat):.3f} -> {float(val):.2f} BPM: " + ", ".join(reasons)
            )
        bpm = val
    return warnings


def decode(path, decoder):
    import numpy as np

    if decoder is None:
        raw = subprocess.check_output([
            "ffmpeg", "-v", "error", "-i", str(path), "-f", "f32le",
            "-ac", "1", "-ar", str(RATE), "-",
        ])
        return np.frombuffer(raw, dtype="<f4")
    with tempfile.TemporaryDirectory() as tmp:
        output = Path(tmp) / "mono.f32"
        result = subprocess.run([decoder, str(path), str(output)], check=True, capture_output=True)
        rate = int(result.stderr.strip())
        samples = np.fromfile(output, dtype="<f4")
    if rate != RATE:
        return np.interp(np.arange(len(samples) * RATE // rate) * (rate / RATE), np.arange(len(samples)), samples)
    return samples


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("chart", type=Path)
    parser.add_argument("output", type=Path, nargs="?")
    parser.add_argument("--release")
    parser.add_argument("--archive")
    parser.add_argument("--style")
    parser.add_argument("--decoder", help="alternative mono f32le decoder, receiving INPUT OUTPUT and reporting Hz on stderr")
    parser.add_argument("--silent-token", action="append", default=[], help="explicitly allow an unassigned sample ID")
    parser.add_argument("--check-only", action="store_true", help="screen BPM/STOP events for performance gimmicks without rendering audio")
    args = parser.parse_args()
    headers, notes, tempos, stops, last, sha256 = read_chart(args.chart)
    warnings = screen_gimmicks(headers, notes, tempos, stops, last)
    if warnings:
        print(f"gimmick screening warnings ({len(warnings)}):", file=sys.stderr)
        for item in warnings:
            print(f"  - {item}", file=sys.stderr)
    if args.check_only:
        print(
            f"{args.chart.name}: base BPM={headers.get('BPM')} | "
            f"{len(tempos)} tempo changes | {len(stops)} stops | {len(warnings)} warnings"
        )
        return
    if not (args.output and args.release and args.archive and args.style):
        parser.error("output, --release, --archive, and --style are required unless --check-only is set")

    import numpy as np

    scheduled, events, beats = timing(headers, notes, tempos, stops, last)
    paths = {p.name.lower(): p for p in args.chart.parent.iterdir() if p.is_file()}
    samples = {}
    silent = {token.upper() for token in args.silent_token}
    for token in sorted({token for _, token in scheduled}):
        if token in silent and f"WAV{token}" not in headers:
            samples[token] = np.empty(0, dtype=np.float32)
            continue
        name = headers[f"WAV{token}"].lower()
        path = paths.get(name) or paths.get(str(Path(name).with_suffix(".ogg")))
        if path is None:
            raise FileNotFoundError(f"#{token}: {name}")
        samples[token] = decode(path, args.decoder)
    mix = np.zeros(max(start + len(samples[token]) for start, token in scheduled), dtype=np.float32)
    for start, token in scheduled:
        sample = samples[token]
        mix[start:start + len(sample)] += sample
    mix *= 0.95 / np.max(np.abs(mix))

    args.output.mkdir(parents=True, exist_ok=True)
    audio = args.output / "audio.wav"
    with wave.open(str(audio), "wb") as writer:
        writer.setparams((1, 2, RATE, 0, "NONE", "not compressed"))
        writer.writeframes((mix * 32767).astype("<i2").tobytes())
    end = min(len(mix) / RATE, beats[-1])
    reference = {
        "id": args.output.name,
        "title": headers["TITLE"],
        "artist": headers["ARTIST"],
        "style": args.style,
        "source": {
            "release": args.release,
            "archive": args.archive,
            "chart": args.chart.name,
            "chart_sha256": sha256,
            "method": "BMS keysound and BGM render, with #02/#03/#08/#09 timing",
        },
        "files": {"audio": audio.name},
        "comparison_end": round(end, 9),
        "tempo": [event for event in events if event["time"] < end],
    }
    if silent:
        reference["source"]["unassigned_silent_objects"] = sorted(silent)
    if len(events) > 1 or stops:
        reference["beats"] = [beat for beat in beats if beat < end]
    (args.output / "expected.json").write_text(json.dumps(reference, ensure_ascii=False, indent=2) + "\n")
    print(audio, f"{len(mix) / RATE:.3f}s; {len(events)} timing events; {len(stops)} stops")


if __name__ == "__main__":
    main()
