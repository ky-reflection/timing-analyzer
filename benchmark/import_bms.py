#!/usr/bin/env python3
"""Render a static BMS chart's keysounds and export its independent timing grid."""

import argparse
from collections import defaultdict
from fractions import Fraction
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tempfile
import wave

import numpy as np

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
    first_reference_beat = int(np.ceil(min(notes)))
    grid = set(range(first_reference_beat, int(np.ceil(last_beat)) + 1))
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


def decode(path, decoder):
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
    parser.add_argument("output", type=Path)
    parser.add_argument("--release", required=True)
    parser.add_argument("--archive", required=True)
    parser.add_argument("--style", required=True)
    parser.add_argument("--decoder", help="alternative mono f32le decoder, receiving INPUT OUTPUT and reporting Hz on stderr")
    parser.add_argument("--silent-token", action="append", default=[], help="explicitly allow an unassigned sample ID")
    args = parser.parse_args()
    headers, notes, tempos, stops, last, sha256 = read_chart(args.chart)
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
