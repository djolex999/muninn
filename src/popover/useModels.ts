import { useCallback, useEffect, useRef, useState } from "react";
import { commands, events, type DownloadProgress, type ModelsStatus } from "../bindings";
import { describeError } from "./useRecorder";

const TURBO_FILE = "ggml-large-v3-turbo.bin";

export interface ModelsView {
  /** null until the first status arrives. */
  status: ModelsStatus | null;
  downloading: boolean;
  /** Overall progress across both files, 0..1. */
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
  const [error, setError] = useState<string | null>(null);
  const busy = useRef(false);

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
      .listen((e) => setProgress((prev) => ({ ...prev, [e.payload.file]: e.payload })))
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

  // The bar follows the Whisper model (1.6 GB); the 885 KB VAD file goes first and is not worth a bar.
  const turbo = progress[TURBO_FILE];
  const downloadedBytes = turbo?.downloaded_bytes ?? 0;
  const totalBytes = turbo?.total_bytes ?? 0;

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
