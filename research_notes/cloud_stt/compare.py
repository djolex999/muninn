#!/usr/bin/env python3
"""SPIKE (2026-11-25, throwaway): stream a Muninn recording through cloud speech-to-text at real
speed and measure delay, Serbian quality and junk. Not part of the app.

Keys come from the macOS Keychain (never from files or arguments):
  security add-generic-password -a muninn -s muninn-soniox -w
  security add-generic-password -a muninn -s muninn-deepgram -w
  security add-generic-password -a muninn -s muninn-speechmatics -w

Usage (Python stdlib + the already installed `websockets` package):
  python3 -I compare.py --me ~/Meetings/raw/X_me.wav --them ~/Meetings/raw/X_them.wav \
      --start 0 --minutes 5 --services soniox,deepgram,speechmatics --out /tmp/cloud_stt

Each service gets both tracks at once (two connections, like a live call), paced at real time
in 100 ms chunks. Outputs per service: <svc>.txt (final lines, Ja/Oni, mm:ss) and a summary row.
"""

import argparse
import asyncio
import json
import re
import statistics
import subprocess
import time
import wave
from pathlib import Path

import websockets

CHUNK_MS = 100
RATE = 16_000

# Ijekavian / Croatian forms that a Serbian (ekavian) transcript should not have.
IJEKAVIAN = re.compile(
    r"\b(\w*ije\w*|tko|tjedan\w*|tisuć\w*|uvijek|vrijeme|lijep\w*|dijel\w*|htio|htjel\w*|bio sam)\b",
    re.IGNORECASE,
)
IJE_OK = {"pije", "pijem", "pijete", "bije", "lije", "šije", "krije", "nije", "smije", "pije"}


def keychain(service: str) -> str:
    out = subprocess.run(
        ["/usr/bin/security", "find-generic-password", "-a", "muninn", "-s", f"muninn-{service}", "-w"],
        capture_output=True,
        text=True,
    )
    if out.returncode != 0 or not out.stdout.strip():
        raise SystemExit(f"no key in the Keychain for muninn-{service}")
    return out.stdout.strip()


def read_pcm(path: Path, start_s: float, seconds: float) -> bytes:
    with wave.open(str(path), "rb") as w:
        assert w.getnchannels() == 1 and w.getsampwidth() == 2 and w.getframerate() == RATE, path
        w.setpos(int(start_s * RATE))
        return w.readframes(int(seconds * RATE))


class Track:
    """Results for one track of one service."""

    def __init__(self, label: str):
        self.label = label
        self.t0 = 0.0  # wall clock when audio second 0 was sent
        self.finals: list[tuple[float, str]] = []  # (audio start s, text)
        self.final_lat: list[float] = []
        self.partial_lat: list[float] = []
        self.error = ""

    def final(self, start_s: float, end_s: float, text: str) -> None:
        if text.strip():
            self.finals.append((start_s, text.strip()))
            self.final_lat.append(time.monotonic() - (self.t0 + end_s))

    def partial(self, end_s: float) -> None:
        self.partial_lat.append(time.monotonic() - (self.t0 + end_s))


async def pace(ws_send, pcm: bytes, track: Track) -> int:
    """Sends `pcm` at real speed; returns the number of chunks sent."""
    step = RATE * 2 * CHUNK_MS // 1000
    track.t0 = time.monotonic()
    n = 0
    for i in range(0, len(pcm), step):
        target = track.t0 + (i // 2) / RATE
        delay = target - time.monotonic()
        if delay > 0:
            await asyncio.sleep(delay)
        await ws_send(pcm[i : i + step])
        n += 1
    return n


# ---------- Soniox ----------
async def soniox(key: str, pcm: bytes, track: Track) -> None:
    url = "wss://stt-rt.soniox.com/transcribe-websocket"
    async with websockets.connect(url, additional_headers={"Authorization": f"Bearer {key}"}, max_size=None) as ws:
        await ws.send(json.dumps({
            "model": "stt-rt-v6",
            "audio_format": "pcm_s16le",
            "sample_rate": RATE,
            "num_channels": 1,
            "language_hints": ["sr", "en"],
            "enable_endpoint_detection": True,
        }))
        line: list[dict] = []

        async def reader() -> None:
            async for raw in ws:
                msg = json.loads(raw)
                if msg.get("error_code"):
                    track.error = f"{msg.get('error_code')} {msg.get('error_message')}"
                    return
                toks = msg.get("tokens", [])
                nonfinal = [t for t in toks if not t.get("is_final") and "end_ms" in t]
                if nonfinal:
                    track.partial(nonfinal[-1]["end_ms"] / 1000)
                for t in toks:
                    if not t.get("is_final") or "start_ms" not in t:
                        continue
                    if t["text"] == "<end>":
                        flush()
                        continue
                    line.append(t)
                    if t["text"].rstrip().endswith((".", "?", "!")):
                        flush()
                if msg.get("finished"):
                    flush()
                    return

        def flush() -> None:
            if line:
                text = "".join(t["text"] for t in line)
                track.final(line[0]["start_ms"] / 1000, line[-1]["end_ms"] / 1000, text)
                line.clear()

        task = asyncio.create_task(reader())
        await pace(ws.send, pcm, track)
        await ws.send("")
        await task


# ---------- Deepgram ----------
async def deepgram(key: str, pcm: bytes, track: Track) -> None:
    url = (
        "wss://api.deepgram.com/v1/listen?model=nova-3&language=sr&encoding=linear16"
        f"&sample_rate={RATE}&channels=1&interim_results=true&punctuate=true&smart_format=true&endpointing=300"
    )
    async with websockets.connect(url, additional_headers={"Authorization": f"Token {key}"}, max_size=None) as ws:

        async def reader() -> None:
            async for raw in ws:
                msg = json.loads(raw)
                if msg.get("type") == "Error":
                    track.error = str(msg)
                    return
                if msg.get("type") != "Results":
                    continue
                alt = msg["channel"]["alternatives"][0]
                end = msg["start"] + msg["duration"]
                if msg.get("is_final"):
                    track.final(msg["start"], end, alt.get("transcript", ""))
                elif alt.get("transcript"):
                    track.partial(alt["words"][-1]["end"] if alt.get("words") else end)

        task = asyncio.create_task(reader())
        await pace(ws.send, pcm, track)
        await ws.send(json.dumps({"type": "CloseStream"}))
        await task


# ---------- Speechmatics ----------
async def speechmatics(key: str, pcm: bytes, track: Track) -> None:
    url = "wss://eu.rt.speechmatics.com/v2"
    async with websockets.connect(url, additional_headers={"Authorization": f"Bearer {key}"}, max_size=None) as ws:
        await ws.send(json.dumps({
            "message": "StartRecognition",
            "audio_format": {"type": "raw", "encoding": "pcm_s16le", "sample_rate": RATE},
            "transcription_config": {"language": "hr", "model": "enhanced", "enable_partials": True, "max_delay": 1.0},
        }))
        started = asyncio.Event()

        async def reader() -> None:
            async for raw in ws:
                msg = json.loads(raw)
                kind = msg.get("message")
                if kind == "RecognitionStarted":
                    started.set()
                elif kind == "Error":
                    track.error = f"{msg.get('type')} {msg.get('reason')}"
                    started.set()
                    return
                elif kind == "AddPartialTranscript" and msg["metadata"].get("transcript"):
                    track.partial(msg["metadata"]["end_time"])
                elif kind == "AddTranscript":
                    md = msg["metadata"]
                    track.final(md["start_time"], md["end_time"], md.get("transcript", ""))
                elif kind == "EndOfTranscript":
                    return

        task = asyncio.create_task(reader())
        await started.wait()
        if track.error:
            await task
            return
        n = await pace(ws.send, pcm, track)
        await ws.send(json.dumps({"message": "EndOfStream", "last_seq_no": n}))
        await task


RUNNERS = {"soniox": soniox, "deepgram": deepgram, "speechmatics": speechmatics}


def pct(v: list[float], p: int) -> float:
    if not v:
        return float("nan")
    s = sorted(v)
    return s[(len(s) - 1) * p // 100]


def ijekavian_hits(lines: list[str]) -> list[str]:
    hits = []
    for text in lines:
        for m in IJEKAVIAN.finditer(text):
            w = m.group(0).lower()
            if w not in IJE_OK:
                hits.append(w)
    return hits


async def run_service(name: str, me: bytes, them: bytes, out: Path) -> str:
    key = keychain(name)
    tracks = [Track("Ja"), Track("Oni")]
    results = await asyncio.gather(
        RUNNERS[name](key, me, tracks[0]), RUNNERS[name](key, them, tracks[1]), return_exceptions=True
    )
    for t, r in zip(tracks, results):
        if isinstance(r, Exception):
            t.error = t.error or repr(r)
    lines = sorted((s, t.label, text) for t in tracks for s, text in t.finals)
    (out / f"{name}.txt").write_text(
        "\n".join(f"[{int(s // 60):02d}:{int(s % 60):02d}] {who}: {text}" for s, who, text in lines),
        encoding="utf-8",
    )
    fl = [x for t in tracks for x in t.final_lat]
    pl = [x for t in tracks for x in t.partial_lat]
    texts = [text for _, _, text in lines]
    ije = ijekavian_hits(texts)
    words = sum(len(t.split()) for t in texts)
    norm = [re.sub(r"\W+", " ", t.lower()).strip() for t in texts]
    loops = sum(c for c in (norm.count(x) for x in set(norm) if len(x) >= 6) if c >= 4)
    errors = "; ".join(f"{t.label}: {t.error}" for t in tracks if t.error) or "-"
    return (
        f"{name} | words {words} | partial p50 {pct(pl, 50):.2f}s p95 {pct(pl, 95):.2f}s"
        f" | final p50 {pct(fl, 50):.2f}s p95 {pct(fl, 95):.2f}s | ijekavian {len(ije)}"
        f" ({', '.join(sorted(set(ije))[:8])}) | loop lines {loops} | errors {errors}"
    )


async def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--me", type=Path, required=True)
    ap.add_argument("--them", type=Path, required=True)
    ap.add_argument("--start", type=float, default=0)
    ap.add_argument("--minutes", type=float, default=5)
    ap.add_argument("--services", default="soniox,deepgram,speechmatics")
    ap.add_argument("--out", type=Path, required=True)
    a = ap.parse_args()
    a.out.mkdir(parents=True, exist_ok=True)
    secs = a.minutes * 60
    me = read_pcm(a.me.expanduser(), a.start, secs)
    them = read_pcm(a.them.expanduser(), a.start, secs)
    names = [s.strip() for s in a.services.split(",") if s.strip()]
    rows = await asyncio.gather(*(run_service(n, me, them, a.out) for n in names), return_exceptions=True)
    for n, r in zip(names, rows):
        print(r if isinstance(r, str) else f"{n} | failed: {r!r}")


if __name__ == "__main__":
    asyncio.run(main())
