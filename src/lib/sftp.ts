// Pure helpers for the SFTP panel: remote path arithmetic, and the bookkeeping
// that turns a stream of per-file upload events into progress for the whole
// selection. Kept out of the component so the upload rules read as one piece.

import type { LocalScan, UploadEvent } from "@/types/sftp";

// Paths are always absolute (resolved once via sftp_canonicalize on mount) so
// navigation isn't artificially capped at the login directory.
export function joinPath(dir: string, name: string): string {
  return dir === "/" ? `/${name}` : `${dir}/${name}`;
}

export function parentPath(dir: string): string {
  if (dir === "/") return "/";
  const idx = dir.lastIndexOf("/");
  return idx <= 0 ? "/" : dir.slice(0, idx);
}

/** The directory names below `/`, for a breadcrumb. */
export function pathSegments(path: string): string[] {
  return path === "/" ? [] : path.split("/").filter(Boolean);
}

/** The last component of a remote path; `/` for the root. */
export function remoteBaseName(path: string): string {
  return path === "/" ? "/" : (path.split("/").pop() ?? path);
}

/** The last component of a local Windows or POSIX path. */
export function localBaseName(path: string): string {
  return path.split(/[/\\]/).pop() ?? path;
}

export function shellQuote(path: string): string {
  return `'${path.replace(/'/g, "'\\''")}'`;
}

/**
 * Why `name` can't be used for a new or renamed entry, or null when it can. A
 * `/` is allowed on purpose: SFTP rename to `archive/x` or `../x` moves the
 * entry, and mkdir of `existing/new` creates inside a subfolder.
 */
export function invalidEntryName(name: string): string | null {
  if (name === "." || name === "..") return `"${name}" is reserved`;
  return null;
}

// Progress across the *whole* selection, not the file in flight. The totals come
// from one `sftpScanLocal` before anything is sent; everything else is summed as
// the events arrive, because the walk on the other side only ever reports the
// file it is on.
export interface UploadProgress {
  currentPath: string;
  /** True until the pre-scan answers — totals are not yet meaningful. */
  scanning: boolean;
  /** Bytes of every file the walk has finished with: sent, skipped or failed. */
  baseBytes: number;
  /** Bytes transferred so far within the file in flight. */
  fileBytes: number;
  /**
   * Size of the file in flight, or null when none is — held so that ending a
   * file can move exactly its own size into `baseBytes`. A `file_error` can
   * name a *directory*, which never had a `started`, and the null is what stops
   * that from banking the previous file's size a second time.
   */
  inFlightBytes: number | null;
  totalFiles: number;
  totalBytes: number;
  uploaded: number;
  skipped: number;
  failed: number;
  speedBps: number | null;
  etaSeconds: number | null;
  /** The point the rate was last measured from; null until the pre-scan answers. */
  sample: { time: number; bytes: number } | null;
}

export function startUpload(): UploadProgress {
  return {
    currentPath: "",
    scanning: true,
    baseBytes: 0,
    fileBytes: 0,
    inFlightBytes: null,
    totalFiles: 0,
    totalBytes: 0,
    uploaded: 0,
    skipped: 0,
    failed: 0,
    speedBps: null,
    etaSeconds: null,
    sample: null,
  };
}

/**
 * The pre-scan has answered. A scan that failed arrives as zeros, which the UI
 * reads as "no denominator" and falls back to counting files. The rate sample
 * starts here rather than on the first file, so it is measured over the whole
 * transfer instead of restarting at every file boundary.
 */
export function withScan(progress: UploadProgress, scan: LocalScan, now: number): UploadProgress {
  return {
    ...progress,
    scanning: false,
    totalFiles: scan.files,
    totalBytes: scan.bytes,
    sample: { time: now, bytes: 0 },
  };
}

/** Bytes moved across the whole selection so far. */
export function overallBytes(p: UploadProgress): number {
  return p.baseBytes + p.fileBytes;
}

/** Files the walk has finished with, however each one ended. */
export function filesDone(p: UploadProgress): number {
  return p.uploaded + p.skipped + p.failed;
}

export function applyUploadEvent(prev: UploadProgress, event: UploadEvent, now: number): UploadProgress {
  switch (event.type) {
    case "started":
      return {
        ...prev,
        currentPath: event.path,
        fileBytes: 0,
        inFlightBytes: event.total_bytes,
      };
    case "progress": {
      const next = { ...prev, currentPath: event.path, fileBytes: event.bytes_done };
      const done = overallBytes(next);
      let { speedBps, sample } = prev;
      if (sample) {
        const dtSeconds = (now - sample.time) / 1000;
        const dBytes = done - sample.bytes;
        // Throttle sampling so speed isn't recalculated from near-zero time
        // deltas between rapid chunk events.
        if (dtSeconds > 0.15 && dBytes >= 0) {
          const instantSpeed = dBytes / dtSeconds;
          speedBps = speedBps === null ? instantSpeed : speedBps * 0.7 + instantSpeed * 0.3;
          sample = { time: now, bytes: done };
        }
      }
      // Measured against the whole selection, so a folder gets one estimate that
      // settles rather than one per file that never outlives the file it was
      // computed for.
      const remaining = Math.max(0, next.totalBytes - done);
      const etaSeconds = speedBps && speedBps > 0 ? remaining / speedBps : null;
      return { ...next, speedBps, etaSeconds, sample };
    }
    case "skipped":
      // No `started` precedes a skip, so its size is on the event itself —
      // without it an unchanged file would freeze the bar while the count moved on.
      return {
        ...prev,
        currentPath: event.path,
        baseBytes: prev.baseBytes + event.total_bytes,
        skipped: prev.skipped + 1,
      };
    case "file_done":
      return {
        ...prev,
        baseBytes: prev.baseBytes + (prev.inFlightBytes ?? 0),
        fileBytes: 0,
        inFlightBytes: null,
        uploaded: prev.uploaded + 1,
      };
    case "file_error":
      return {
        ...prev,
        baseBytes: prev.baseBytes + (prev.inFlightBytes ?? 0),
        fileBytes: 0,
        inFlightBytes: null,
        failed: prev.failed + 1,
      };
    case "done":
      return prev;
  }
}

// Bytes are the honest measure — a thousand tiny files and one huge one are not
// the same job — but a selection that is all empty files has none to count, so
// the file tally stands in rather than a bar stuck at zero.
export function uploadPercent(p: UploadProgress): number {
  if (p.totalBytes > 0) return Math.min(100, Math.round((overallBytes(p) / p.totalBytes) * 100));
  if (p.totalFiles > 0) return Math.round((filesDone(p) / p.totalFiles) * 100);
  return 0;
}

// Only the outcomes worth naming. "0 skipped" was noise on every transfer that
// went fine, and the file tally already says how far along it is.
export function uploadSummary(p: UploadProgress): string {
  return [p.skipped > 0 ? `${p.skipped} skipped` : "", p.failed > 0 ? `${p.failed} failed` : ""]
    .filter(Boolean)
    .join(", ");
}

/** The last word on a finished transfer, or null when every file made it. */
export function describeUploadFailures(failures: string[]): string | null {
  if (failures.length === 0) return null;
  if (failures.length === 1) return `Upload failed — ${failures[0]}`;
  return `${failures.length} uploads failed — ${failures[0]} (and ${failures.length - 1} more)`;
}
