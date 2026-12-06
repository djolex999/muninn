import { useCallback, useEffect, useRef, useState } from "react";
import { commands, events, type DownloadProgress, type ModelsStatus } from "../bindings";
import { describeError } from "./useRecorder";

export interface ModelsView {
  /** null until the first status arrives. */
  status: ModelsStatus | null;
  downloading: boolean;
  /** Progress of the file downloading now (the last one reported), 0..1. */
  fraction: number;
  downloadedBytes: number;
  totalBytes: number;
  error: string | null;
  download: () => Promise<void>;
  cancel: () => Promise<void>;
}

/** Model files live in Rust; this hook mirrors their state for the popover. */
export function useModels(): ModelsView {
  const [status, setStatus] = useState<ModelsStatus | null>(null);
  const [downloading, setDownloading] = useState(false);
  const [progress, setProgress] = useState<Record<string, DownloadProgress>>({});
  const [lastFile, setLastFile] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const busy = useRef(false);
  /** Files that streamed at least once; a lone `done` is a file that was already on disk. */
  const streamed = useRef(new Set<string>());

  const refresh = useCallback(async () => {
    const s = await commands.modelsStatus();
    setStatus(s);
    // The popover webview can be re-created mid-download: pick the running one back up.
    if (s.downloading) setDownloading(true);
  }, []);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let cancelled = false;
    void events.downloadProgress
      .listen((e) => {
        const { file, done } = e.payload;
        if (!done) streamed.current.add(file);
        else if (!streamed.current.has(file)) return;
        setProgress((prev) => ({ ...prev, [file]: e.payload }));
        setLastFile(file);
      })
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      });
    refresh().catch((e: unknown) => setError(describeError(e)));
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [refresh]);

  const download = useCallback(async () => {
    if (busy.current) return;
    busy.current = true;
    setError(null);
    setProgress({});
    setLastFile(null);
    streamed.current.clear();
    setDownloading(true);
    try {
      await commands.downloadModels();
    } catch (e) {
      const kind = (e as { kind?: string } | null)?.kind;
      if (kind !== "DownloadCancelled") setError(describeError(e));
    } finally {
      busy.current = false;
      setDownloading(false);
      await refresh().catch((e: unknown) => setError(describeError(e)));
    }
  }, [refresh]);

  const cancel = useCallback(async () => {
    await commands.cancelDownload();
  }, []);

  // The bar follows the file the download is on now: with Whisper already present it must not
  // jump to 100% while the smaller files still stream.
  const current = lastFile !== null ? progress[lastFile] : undefined;
  const downloadedBytes = current?.downloaded_bytes ?? 0;
  const totalBytes = current?.total_bytes ?? 0;

  return {
    status,
    downloading,
    fraction: totalBytes > 0 ? Math.min(1, downloadedBytes / totalBytes) : 0,
    downloadedBytes,
    totalBytes,
    error,
    download,
    cancel,
  };
}
