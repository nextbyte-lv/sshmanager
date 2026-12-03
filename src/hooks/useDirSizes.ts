import { useCallback, useState } from "react";

import { sftpDirSizes } from "@/lib/tauri";
import type { DirSize } from "@/types/sftp";

/**
 * Folder sizes, keyed by absolute path and only ever measured on request: each
 * one costs a full walk of the tree on the remote, so nothing is computed just
 * because a directory was listed.
 */
export function useDirSizes(sessionId: string, onError: (message: string) => void) {
  const [sizes, setSizes] = useState<Record<string, DirSize>>({});
  const [sizing, setSizing] = useState<string[]>([]);

  // One request for however many folders were asked for: the backend turns the
  // whole list into a single `du`, so sizing a directory full of folders costs
  // the same round trip as sizing one of them.
  async function calculate(paths: string[]) {
    if (paths.length === 0) return;
    setSizing((prev) => prev.concat(paths.filter((p) => !prev.includes(p))));
    try {
      const measured = await sftpDirSizes(sessionId, paths);
      setSizes((prev) => {
        const next = { ...prev };
        for (const size of measured) next[size.path] = size;
        return next;
      });
    } catch (err) {
      onError(String(err));
    } finally {
      setSizing((prev) => prev.filter((p) => !paths.includes(p)));
    }
  }

  /** A size measured against one listing must not outlive it. */
  const reset = useCallback(() => setSizes({}), []);

  return { sizes, sizing, calculate, reset };
}
