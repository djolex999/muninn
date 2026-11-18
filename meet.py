#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = [
#   "mlx-whisper>=0.4",
#   "anthropic>=0.40",
# ]
# ///
"""meet: local meeting recorder -> transcript -> notes in Obsidian.

Two tracks are recorded: your mic ("Ja") and system audio via BlackHole ("Oni").
Speaker labels come from the channel, so no diarization model is needed.

Usage:
  meet devices                                   list audio input devices
  meet record "Naslov" [--lang sr] [--local]     record until Ctrl+C, then process
  meet process FILE [FILE2] --title "Naslov"     process existing audio (FILE = you, FILE2 = them)
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import urllib.request
from dataclasses import dataclass
from datetime import datetime
from pathlib import Path
from zoneinfo import ZoneInfo

TZ = ZoneInfo("Europe/Belgrade")
OUT_DIR = Path(os.environ.get("MEET_OUT_DIR", "~/Obsidian/Meetings")).expanduser()
RAW_DIR = Path(os.environ.get("MEET_RAW_DIR", "~/Meetings/raw")).expanduser()
MIC_DEVICE = os.environ.get("MEET_MIC", "MacBook Pro Microphone")
SYS_DEVICE = os.environ.get("MEET_SYS", "BlackHole 2ch")
WHISPER_MODEL = os.environ.get("MEET_WHISPER", "mlx-community/whisper-large-v3-turbo")
CLAUDE_MODEL = os.environ.get("MEET_CLAUDE_MODEL", "claude-sonnet-5-5")
OLLAMA_MODEL = os.environ.get("MEET_OLLAMA_MODEL", "qwen3:14b")
OLLAMA_URL = os.environ.get("OLLAMA_URL", "http://localhost:11434/api/chat")

# Nudges Whisper toward Latin script and real punctuation for Serbian.
WHISPER_PROMPTS: dict[str, str] = {
    "sr": "Sastanak na srpskom, latinicom. Pominju se Next.js, Supabase, deploy, klijent, rok.",
    "en": "A work meeting about software, clients and deadlines.",
}

SYSTEM_PROMPT = """Ti praviš beleške sa sastanka za Djoleta.
Transkript je automatski i ima greške. Ispravi očigledne greške u imenima i terminima samo kad si siguran.
"Ja" je Djole. "Oni" su ostali učesnici (može biti više osoba na tom kanalu).
Piši na jeziku sastanka (srpski latinicom ili engleski).
Nikad ne koristi em dash (dugu crtu). Koristi zareze, tačke ili zagrade.
Ne izmišljaj ništa što nije rečeno. Ako sekcija nema sadržaj, napiši "Nema."
Vrati samo Markdown sa tačno ovim sekcijama:

## Sažetak
(3 do 5 rečenica)

## Odluke

## Akcije
(- [ ] Ko: šta (rok, ako je pomenut))

## Otvorena pitanja

## Follow-up mejl
(kratak draft, spreman za slanje, na jeziku sastanka)
"""


@dataclass(frozen=True)
class Segment:
    start: float
    end: float
    speaker: str
    text: str


class MeetError(Exception):
    pass


def require_binary(name: str, hint: str) -> None:
    if shutil.which(name) is None:
        raise MeetError(f"'{name}' not found. {hint}")


# ---------- capture ----------

def list_devices() -> None:
    require_binary("ffmpeg", "brew install ffmpeg")
    proc = subprocess.run(
        ["ffmpeg", "-hide_banner", "-f", "avfoundation", "-list_devices", "true", "-i", ""],
        capture_output=True,
        text=True,
    )
    # ffmpeg prints the list on stderr and exits non-zero by design here.
    in_audio = False
    for line in proc.stderr.splitlines():
        if "AVFoundation audio devices" in line:
            in_audio = True
            continue
        if in_audio:
            print(line.split("] ", 1)[-1])
    print(f"\nCurrent: MEET_MIC='{MIC_DEVICE}'  MEET_SYS='{SYS_DEVICE}'")


def record(stamp: str) -> tuple[Path, Path]:
    require_binary("ffmpeg", "brew install ffmpeg")
    RAW_DIR.mkdir(parents=True, exist_ok=True)
    me = RAW_DIR / f"{stamp}_me.wav"
    them = RAW_DIR / f"{stamp}_them.wav"
    cmd = [
        "ffmpeg", "-hide_banner", "-loglevel", "error",
        "-f", "avfoundation", "-i", f":{MIC_DEVICE}",
        "-f", "avfoundation", "-i", f":{SYS_DEVICE}",
        "-map", "0:a", "-ac", "1", "-ar", "16000", str(me),
        "-map", "1:a", "-ac", "1", "-ar", "16000", str(them),
    ]
    # New session so Ctrl+C reaches only Python; we stop ffmpeg cleanly with 'q'.
    proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, start_new_session=True)
    print(f"● Recording  mic='{MIC_DEVICE}'  system='{SYS_DEVICE}'  (Ctrl+C to stop)")
    try:
        proc.wait()
    except KeyboardInterrupt:
        if proc.stdin is not None:
            proc.stdin.write(b"q")
            proc.stdin.flush()
        try:
            proc.wait(timeout=15)
        except subprocess.TimeoutExpired:
            proc.kill()
            raise MeetError("ffmpeg did not stop cleanly, audio may be truncated.")
    if proc.returncode != 0 or not me.exists():
        raise MeetError(
            f"ffmpeg exited with {proc.returncode}. Check device names with `meet devices` "
            "and that your terminal has microphone permission."
        )
    print(f"■ Saved {me.name}, {them.name}")
    return me, them


# ---------- transcription ----------

def transcribe(path: Path, speaker: str, lang: str | None) -> list[Segment]:
    import mlx_whisper  # heavy import, keep it lazy

    result = mlx_whisper.transcribe(
        str(path),
        path_or_hf_repo=WHISPER_MODEL,
        language=lang,
        initial_prompt=WHISPER_PROMPTS.get(lang or ""),
        condition_on_previous_text=False,  # stops repetition loops on long calls
    )
    segments: list[Segment] = []
    for raw in result.get("segments", []):
        text = str(raw.get("text", "")).strip()
        # Whisper hallucinates on silence (e.g. empty 'them' track in person).
        if not text or float(raw.get("no_speech_prob", 0.0)) > 0.6:
            continue
        segments.append(Segment(float(raw["start"]), float(raw["end"]), speaker, text))
    return segments


def merge(tracks: list[list[Segment]]) -> list[Segment]:
    ordered = sorted((s for t in tracks for s in t), key=lambda s: s.start)
    merged: list[Segment] = []
    for seg in ordered:
        last = merged[-1] if merged else None
        if last and last.speaker == seg.speaker and seg.start - last.end < 2.0:
            merged[-1] = Segment(last.start, seg.end, last.speaker, f"{last.text} {seg.text}")
        else:
            merged.append(seg)
    return merged


def fmt_ts(seconds: float) -> str:
    m, s = divmod(int(seconds), 60)
    h, m = divmod(m, 60)
    return f"{h}:{m:02d}:{s:02d}" if h else f"{m:02d}:{s:02d}"


def render_transcript(segments: list[Segment]) -> str:
    return "\n".join(f"[{fmt_ts(s.start)}] {s.speaker}: {s.text}" for s in segments)


# ---------- summary ----------

def summarize_claude(title: str, transcript: str) -> str:
    import anthropic

    if not os.environ.get("ANTHROPIC_API_KEY"):
        raise MeetError("ANTHROPIC_API_KEY not set (or use --local).")
    client = anthropic.Anthropic()
    msg = client.messages.create(
        model=CLAUDE_MODEL,
        max_tokens=4000,
        system=SYSTEM_PROMPT,
        messages=[{"role": "user", "content": f"Naslov: {title}\n\nTranskript:\n{transcript}"}],
    )
    return "".join(b.text for b in msg.content if b.type == "text").strip()


def summarize_ollama(title: str, transcript: str) -> str:
    body = json.dumps({
        "model": OLLAMA_MODEL,
        "stream": False,
        "options": {"num_ctx": 32768},
        "messages": [
            {"role": "system", "content": SYSTEM_PROMPT},
            {"role": "user", "content": f"Naslov: {title}\n\nTranskript:\n{transcript}"},
        ],
    }).encode()
    req = urllib.request.Request(OLLAMA_URL, data=body, headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=900) as resp:
            data = json.load(resp)
    except OSError as exc:
        raise MeetError(f"Ollama unreachable at {OLLAMA_URL}: {exc}") from exc
    content = str(data.get("message", {}).get("content", ""))
    return re.sub(r"<think>.*?</think>", "", content, flags=re.DOTALL).strip()


# ---------- output ----------

def write_note(title: str, started: datetime, segments: list[Segment], summary: str, audio: list[Path]) -> Path:
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    safe_title = re.sub(r"[^\w\- ]", "", title).strip() or "Sastanak"
    path = OUT_DIR / f"{started:%Y-%m-%d %H%M} {safe_title}.md"
    duration_min = round(segments[-1].end / 60) if segments else 0
    transcript_block = "\n".join(f"> {line}" for line in render_transcript(segments).splitlines())
    audio_list = ", ".join(f'"{p}"' for p in audio)
    note = (
        "---\n"
        f"date: {started.isoformat(timespec='minutes')}\n"
        f'title: "{title}"\n'
        f"duration_min: {duration_min}\n"
        f"audio: [{audio_list}]\n"
        "tags: [meeting]\n"
        "---\n\n"
        f"# {title}\n\n"
        f"{summary}\n\n"
        "> [!note]- Transkript\n"
        f"{transcript_block}\n"
    )
    path.write_text(note, encoding="utf-8")
    return path


def process(title: str, started: datetime, me: Path, them: Path | None, lang: str | None, local: bool) -> Path:
    print("… Transcribing (first run downloads the model, ~1.6 GB)")
    tracks = [transcribe(me, "Ja" if them else "Snimak", lang)]
    if them is not None and them.exists() and them.stat().st_size > 1024:
        tracks.append(transcribe(them, "Oni", lang))
    segments = merge(tracks)
    if not segments:
        raise MeetError("No speech detected. Check that the right devices were recorded.")

    print(f"… Summarizing with {'Ollama ' + OLLAMA_MODEL if local else CLAUDE_MODEL}")
    transcript = render_transcript(segments)
    try:
        summary = summarize_ollama(title, transcript) if local else summarize_claude(title, transcript)
    except Exception as exc:  # never lose the transcript because the LLM step failed
        summary = f"## Sažetak\n\nSažetak nije uspeo: {exc}\nPokreni ponovo: meet process {me} {them or ''} --title \"{title}\""

    audio = [p for p in (me, them) if p is not None]
    return write_note(title, started, segments, summary, audio)


def main() -> None:
    parser = argparse.ArgumentParser(prog="meet", description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="cmd", required=True)
    sub.add_parser("devices")

    rec = sub.add_parser("record")
    rec.add_argument("title", nargs="?", default="Sastanak")

    proc = sub.add_parser("process")
    proc.add_argument("files", nargs="+", type=Path)
    proc.add_argument("--title", default="Sastanak")

    for p in (rec, proc):
        p.add_argument("--lang", default="sr", help="sr, en, or auto")
        p.add_argument("--local", action="store_true", help="summarize with Ollama instead of Claude")

    args = parser.parse_args()
    try:
        if args.cmd == "devices":
            list_devices()
            return
        lang = None if args.lang == "auto" else args.lang
        if args.cmd == "record":
            started = datetime.now(TZ)
            me, them = record(f"{started:%Y-%m-%d_%H%M}")
            note = process(args.title, started, me, them, lang, args.local)
        else:
            me = args.files[0]
            them = args.files[1] if len(args.files) > 1 else None
            started = datetime.fromtimestamp(me.stat().st_mtime, TZ)
            note = process(args.title, started, me, them, lang, args.local)
        print(f"✓ {note}")
    except MeetError as exc:
        sys.exit(f"✗ {exc}")


if __name__ == "__main__":
    main()
