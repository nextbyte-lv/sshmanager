import { formatEta, formatSpeed } from "@/lib/format";
import { filesDone, remoteBaseName, uploadPercent, uploadSummary, type UploadProgress } from "@/lib/sftp";

export function UploadProgressBar({ progress }: { progress: UploadProgress }) {
    const summary = uploadSummary(progress);

    return (
        <div className="border-b border-border px-2 py-1 text-xs text-muted-foreground">
            <div className="flex items-center justify-between gap-2">
                <span className="min-w-0 flex-1 truncate">
                    {progress.scanning
                        ? "Scanning…"
                        : progress.currentPath
                          ? remoteBaseName(progress.currentPath)
                          : "Uploading…"}
                </span>
                {progress.totalFiles > 0 && (
                    <span className="shrink-0 tabular-nums">
                        {filesDone(progress)} / {progress.totalFiles} files
                    </span>
                )}
            </div>
            <div className="mt-1 h-1 w-full overflow-hidden rounded bg-muted">
                <div
                    className="h-full bg-primary transition-[width]"
                    style={{ width: `${uploadPercent(progress)}%` }}
                />
            </div>
            {/*
                Only rendered once it has something to say — both formatters return
                "" until a rate has been sampled, and an empty row would leave a gap
                in a panel this narrow.
            */}
            {(progress.speedBps !== null || progress.etaSeconds !== null || summary !== "") && (
                <div className="mt-1 flex items-center justify-between gap-2">
                    <span>{formatSpeed(progress.speedBps)}</span>
                    <span className="min-w-0 truncate">{summary}</span>
                    <span>{formatEta(progress.etaSeconds)}</span>
                </div>
            )}
        </div>
    );
}
