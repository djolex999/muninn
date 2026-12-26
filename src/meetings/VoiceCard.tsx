import { keepPreviousData, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useId, useRef, useState } from "react";
import { commands, type NoteView_Serialize, type VoiceCard as Voice } from "../bindings";
import { useRecordingNow } from "../notepad/hooks";
import { describeError } from "../popover/useRecorder";

export const VOICE_CARDS_KEY = "voice-cards";
const VOICE_LABEL = /^(?:Osoba|Person) \d+$/;
const NAME_MAX_CHARS = 40;

/** "about 12 min": from the number of words, so no more exact than that. */
function talkTime(seconds: number): string {
  return seconds < 60 ? "under a minute" : `about ${Math.round(seconds / 60)} min`;
}

/** Plays one clip at a time; the sound stops when the voice changes or the note is closed. */
function useClip(path: string, label: string) {
  const context = useRef<AudioContext | null>(null);
  const source = useRef<AudioBufferSourceNode | null>(null);
  // Counts the clips asked for: one that arrives after a stop, or after the next, is not played.
  const turn = useRef(0);
  const [playing, setPlaying] = useState(false);
  // An open context holds the speaker, and that keeps the Mac awake: only while a clip plays.
  const rest = () => {
    source.current = null;
    setPlaying(false);
    void context.current?.suspend();
  };
  const stop = () => {
    turn.current += 1;
    source.current?.stop();
    rest();
  };
  const play = useMutation({
    mutationFn: async (n: number) => {
      stop();
      const mine = turn.current;
      // Made in the click, before any wait: WebKit keeps a later one silent.
      const ctx = (context.current ??= new AudioContext());
      void ctx.resume();
      const wav = await commands.voiceClip(path, label, n);
      const audio = await ctx.decodeAudioData(Uint8Array.from(atob(wav), (c) => c.charCodeAt(0)).buffer);
      if (turn.current !== mine) return;
      const node = ctx.createBufferSource();
      node.buffer = audio;
      node.connect(ctx.destination);
      node.onended = () => {
        if (source.current === node) rest();
      };
      source.current = node;
      node.start();
      setPlaying(true);
    },
    onError: stop,
  });
  useEffect(
    () => () => {
      turn.current += 1;
      source.current?.stop();
      source.current = null;
      void context.current?.close();
      context.current = null;
    },
    [],
  );
  return { play, playing, stop };
}

function Ask({
  path,
  voice,
  people,
  known,
  noAudio,
  focus,
  onDone,
  onFailed,
  onSkip,
  skipping,
}: {
  path: string;
  voice: Voice;
  people: string[];
  known: string[];
  noAudio: string | null;
  /** After the first name the field is ready for the next; on opening a note it takes no focus. */
  focus: boolean;
  onDone: () => Promise<void>;
  onFailed: (error: unknown) => void;
  onSkip: () => void;
  skipping: boolean;
}) {
  const listId = useId();
  const recording = useRecordingNow()?.active ?? false;
  const [name, setName] = useState("");
  const [remember, setRemember] = useState(true);
  const [clip, setClip] = useState(0);
  /** A name another voice of this note has: asked about before the two become one. */
  const [merging, setMerging] = useState<string | null>(null);
  const { play, playing, stop } = useClip(path, voice.label);
  const save = useMutation({
    mutationFn: ({ to, merge }: { to: string; merge: boolean }) => commands.renameVoice(path, voice.label, to, remember, merge),
    onSuccess: onDone,
    onError: onFailed,
  });
  const submit = (typed: string) => {
    const to = typed.trim();
    if (to === "" || save.isPending) return;
    const other = people.find((p) => p.toLowerCase() === to.toLowerCase() && !VOICE_LABEL.test(p));
    if (other !== undefined) setMerging(other);
    else save.mutate({ to, merge: false });
  };
  // Watch mode has no event; it listens to the system audio like a recording does.
  const watch = useQuery({ queryKey: ["watch-status"], queryFn: () => commands.watchStatus(), refetchInterval: 2000 });
  const listening = recording
    ? "no sound while recording, it would end up in the call"
    : watch.data?.on === true
      ? "no sound while Watch mode is on, it would end up in a saved moment"
      : null;
  const silent = noAudio ?? listening;
  const stopNow = useRef(stop);
  stopNow.current = stop;
  useEffect(() => {
    if (listening !== null) stopNow.current();
  }, [listening]);
  const busy = save.isPending || skipping;
  const quote = voice.clips[clip];

  return (
    <>
      <div className="mt-voice__row">
        {voice.clips.length > 0 && (
          <button
            type="button"
            className="mt-btn mt-btn--small"
            disabled={silent !== null || play.isPending}
            onClick={() => (playing ? stop() : play.mutate(clip))}
          >
            <span aria-hidden="true">{playing ? "■" : "▶"}</span> {playing ? "Stop" : "Play"}
          </button>
        )}
        {voice.clips.length > 1 && (
          <button
            type="button"
            className="mt-btn mt-btn--small"
            disabled={silent !== null || play.isPending}
            onClick={() => {
              const next = (clip + 1) % voice.clips.length;
              setClip(next);
              play.mutate(next);
            }}
          >
            Another clip
          </button>
        )}
        <span className="mt-voice__who">
          {voice.label} · {talkTime(voice.seconds)}
        </span>
      </div>
      {silent !== null && <p className="mt-voice__hint">Nothing to play: {silent}.</p>}
      {quote !== undefined && <p className="mt-voice__quote">“{quote}”</p>}
      {merging !== null ? (
        <div className="mt-voice__row" role="alertdialog" aria-label={`Merge into ${merging}?`}>
          <span>
            {merging} is already in this note. Are both voices {merging}?
          </span>
          <button
            type="button"
            className="mt-btn mt-btn--small mt-btn--primary"
            autoFocus
            disabled={busy}
            onClick={() => save.mutate({ to: merging, merge: true })}
          >
            Merge
          </button>
          <button type="button" className="mt-btn mt-btn--small" disabled={busy} onClick={() => setMerging(null)}>
            Cancel
          </button>
        </div>
      ) : (
        <div className="mt-voice__row">
          <input
            className="mt-people__input"
            type="text"
            value={name}
            autoFocus={focus}
            maxLength={NAME_MAX_CHARS}
            placeholder="First and last name"
            list={listId}
            aria-label={`Name for ${voice.label}`}
            disabled={busy}
            onChange={(e) => setName(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                // Else the same key press also lands on the Merge button that takes the focus.
                e.preventDefault();
                submit(name);
              }
              if (e.key === "Escape") e.currentTarget.blur();
            }}
          />
          <datalist id={listId}>
            {known.map((k) => (
              <option key={k} value={k} />
            ))}
          </datalist>
          {voice.suggestions.map((s) => (
            <button
              key={s}
              type="button"
              className="mt-chip__suggest"
              title={`Name this voice ${s}`}
              disabled={busy}
              onClick={() => submit(s)}
            >
              {s}?
            </button>
          ))}
        </div>
      )}
      <div className="mt-voice__row">
        <label className="mt-chip-edit__remember">
          <input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} />
          Remember this voice
        </label>
        <span className="mt-voice__grow" />
        <button type="button" className="mt-btn mt-btn--small" disabled={busy} onClick={onSkip}>
          Skip
        </button>
        <button
          type="button"
          className="mt-btn mt-btn--small mt-btn--primary"
          disabled={busy || merging !== null || name.trim() === ""}
          onClick={() => submit(name)}
        >
          Save
        </button>
      </div>
      {play.error && <p className="mt-error">{describeError(play.error)}</p>}
    </>
  );
}

/**
 * "Who was that?" (spec 2026-12-26): the voices of a call that have no name yet, one at a time,
 * with a few seconds of each to recognize them by. Nothing shows when everyone has a name.
 */
export function VoiceCard({ note, onChanged }: { note: NoteView_Serialize; onChanged: () => Promise<void> }) {
  const client = useQueryClient();
  const path = note.raw_path;
  const asked = useQuery({
    // By the people too: a name given on the chips under the title takes its voice off the card.
    queryKey: [VOICE_CARDS_KEY, path, note.people.join("|")],
    queryFn: () => commands.voiceCards(path),
    enabled: note.mode !== "in_person" && note.people.some((p) => VOICE_LABEL.test(p)),
    placeholderData: keepPreviousData,
  });
  const cards = asked.data?.cards ?? [];
  const [answered, setAnswered] = useState(0);
  // Kept here: after a rename that only half worked the card moves on, and must still say so.
  const [problem, setProblem] = useState<string | null>(null);
  const skip = useMutation({
    mutationFn: (labels: string[]) => commands.skipVoices(path, labels),
    onSuccess: async () => {
      setAnswered((n) => n + 1);
      await client.invalidateQueries({ queryKey: [VOICE_CARDS_KEY, path] });
    },
  });
  const voice = cards[0];
  if (voice === undefined || asked.data === undefined || !note.people.includes(voice.label)) {
    return problem === null ? null : <p className="mt-voice mt-error">{problem}</p>;
  }
  return (
    <section className="mt-voice" aria-label="Who was that?">
      <div className="mt-voice__row">
        <h2 className="mt-voice__title">Who was that?</h2>
        <span className="mt-voice__grow" />
        <span className="mt-voice__who">
          {answered + 1} of {answered + cards.length}
        </span>
        <button
          type="button"
          className="mt-chip__page"
          title="Skip the rest of this note"
          aria-label="Skip the rest of this note"
          disabled={skip.isPending}
          onClick={() => skip.mutate(cards.map((c) => c.label))}
        >
          ×
        </button>
      </div>
      <Ask
        // Not the label alone: after a Reprocess "Osoba 1" can be someone else, and a name typed
        // for the one before must not stay in the field.
        key={`${voice.label}|${voice.clips.join("|")}`}
        path={path}
        voice={voice}
        people={note.people}
        known={asked.data.known}
        noAudio={asked.data.no_audio}
        focus={answered > 0}
        onDone={async () => {
          setProblem(null);
          setAnswered((n) => n + 1);
          await onChanged();
        }}
        onFailed={(e) => {
          setProblem(describeError(e));
          void onChanged();
        }}
        onSkip={() => skip.mutate([voice.label])}
        skipping={skip.isPending}
      />
      {problem !== null && <p className="mt-error">{problem}</p>}
      {skip.error && <p className="mt-error">{describeError(skip.error)}</p>}
    </section>
  );
}
