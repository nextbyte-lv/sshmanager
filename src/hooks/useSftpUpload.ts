import { useState } from "react";

import { sftpScanLocal, sftpUpload } from "@/lib/tauri";
import {
  applyUploadEvent,
  joinPath,
  localBaseName,
  startUpload,
  withScan,
  type UploadProgress,
} from "@/lib/sftp";
import type { LocalScan } from "@/types/sftp";

/**
 * Uploads local files and folders into one remote directory, tracking progress
 * across the whole selection. `onFileError` hears each file-level failure as it
 * happens; `upload` resolves, once everything has been tried, with every failure
 * so the caller can sum the transfer up.
 */
export function useSftpUpload(sessionId: string, onFileError: (message: string) => void) {
  const [progress, setProgress] = useState<UploadProgress | null>(null);

  async function upload(localPaths: string[], remoteDir: string): Promise<string[]> {
    const failures: string[] = [];
    setProgress(startUpload());

    // Counted before a byte moves, and over every picked path at once: the
    // transfer below runs one command per path, so a total that arrived with
    // each of them would climb while the bar was already filling.
    let scan: LocalScan = { files: 0, bytes: 0 };
    try {
      scan = await sftpScanLocal(localPaths);
    } catch {
      // Nothing to report: the scan is only here to shape a progress bar, and
      // whatever stopped it will stop the upload too, with a real error.
    }
    setProgress((prev) => prev && withScan(prev, scan, Date.now()));

    for (const localPath of localPaths) {
      const fileName = localBaseName(localPath);
      try {
        await sftpUpload(sessionId, localPath, joinPath(remoteDir, fileName), (event) => {
          if (event.type === "file_error") {
            const message = `${event.path}: ${event.message}`;
            failures.push(message);
            onFileError(message);
          }
          const now = Date.now();
          setProgress((prev) => prev && applyUploadEvent(prev, event, now));
        });
      } catch (err) {
        // The command itself rejected, so no `file_error` event ever arrived
        // for this path — nothing else would mention it.
        failures.push(`${fileName}: ${String(err)}`);
      }
    }
    setProgress(null);
    return failures;
  }

  return { progress, upload };
}
