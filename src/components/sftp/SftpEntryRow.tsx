import { ArrowUp, ExternalLink, File, Folder, Loader2, Pencil, Trash2 } from "lucide-react";

import { Button } from "@/components/ui/button";
import { formatDateTime, formatSize } from "@/lib/format";
import { formatOctal, formatSymbolic } from "@/lib/permissions";
import type { DirSize, FileSyncEvent, SftpEntry } from "@/types/sftp";

interface SftpEntryRowProps {
    entry: SftpEntry;
    /** The state of this file's open-and-sync, if it has been opened locally. */
    sync: FileSyncEvent | undefined;
    size: DirSize | undefined;
    sizing: boolean;
    userName: (uid: number) => string;
    groupName: (gid: number) => string;
    /** Double-click: a folder is entered, a file opened. */
    onActivate: () => void;
    onOpen: () => void;
    onDownload: () => void;
    onRename: () => void;
    onDelete: () => void;
    onEditAttributes: () => void;
    onCalculateSize: () => void;
}

export function SftpEntryRow({
    entry,
    sync,
    size,
    sizing,
    userName,
    groupName,
    onActivate,
    onOpen,
    onDownload,
    onRename,
    onDelete,
    onEditAttributes,
    onCalculateSize,
}: SftpEntryRowProps) {
    const Icon = entry.is_dir ? Folder : File;

    return (
        <div className="group flex items-center gap-1.5 px-2 py-1 hover:bg-muted">
            <Icon className="size-3.5 shrink-0 text-muted-foreground" />
            <button
                type="button"
                className="min-w-0 flex-1 truncate text-left text-xs"
                onDoubleClick={onActivate}
                title={`${entry.name}${entry.modified ? ` — ${formatDateTime(entry.modified, true)}` : ""}`}
            >
                {entry.name}
            </button>
            {!entry.is_dir && <SyncBadge sync={sync} />}
            {entry.mode !== null && (
                <button
                    type="button"
                    className="shrink-0 cursor-pointer font-mono text-[10px] text-muted-foreground hover:text-foreground"
                    title={`${formatSymbolic(entry.mode, entry.is_dir, entry.is_symlink)} — click to change permissions`}
                    onClick={onEditAttributes}
                >
                    {formatOctal(entry.mode)}
                </button>
            )}
            {entry.uid !== null && (
                <button
                    type="button"
                    className="max-w-16 shrink-0 cursor-pointer truncate text-[10px] text-muted-foreground hover:text-foreground"
                    title={`Owner ${userName(entry.uid)}, group ${
                        entry.gid === null ? "?" : groupName(entry.gid)
                    } — click to change`}
                    onClick={onEditAttributes}
                >
                    {userName(entry.uid)}
                </button>
            )}
            <EntrySize entry={entry} size={size} sizing={sizing} onCalculate={onCalculateSize} />
            <div className="flex shrink-0 opacity-0 group-hover:opacity-100">
                {!entry.is_dir && (
                    <Button size="icon-xs" variant="ghost" title="Open" onClick={onOpen}>
                        <ExternalLink />
                    </Button>
                )}
                {!entry.is_dir && (
                    <Button size="icon-xs" variant="ghost" title="Download" onClick={onDownload}>
                        <ArrowUp className="rotate-180" />
                    </Button>
                )}
                <Button size="icon-xs" variant="ghost" title="Rename" onClick={onRename}>
                    <Pencil />
                </Button>
                <Button size="icon-xs" variant="ghost" title="Delete" onClick={onDelete}>
                    <Trash2 />
                </Button>
            </div>
        </div>
    );
}

// What happened to the last local save of an opened file: still going up, or
// written with sudo because the login user can't write it.
function SyncBadge({ sync }: { sync: FileSyncEvent | undefined }) {
    if (sync?.type === "uploading")
        return <Loader2 className="size-3.5 shrink-0 animate-spin text-muted-foreground" />;
    if (sync?.type === "uploaded" && sync.elevated)
        return (
            <span
                className="shrink-0 text-[10px] uppercase text-muted-foreground"
                title="Saved with sudo — this file is not writable by your login user"
            >
                sudo
            </span>
        );
    return null;
}

// The size column. A file size comes straight from the listing; a folder has no
// size in SFTP at all, so it stays a button until someone asks for it to be
// measured.
function EntrySize({
    entry,
    size,
    sizing,
    onCalculate,
}: {
    entry: SftpEntry;
    size: DirSize | undefined;
    sizing: boolean;
    onCalculate: () => void;
}) {
    if (!entry.is_dir) return <span className="shrink-0 text-xs text-muted-foreground">{formatSize(entry.size)}</span>;
    if (sizing) return <Loader2 className="size-3.5 shrink-0 animate-spin text-muted-foreground" />;
    if (size)
        return (
            <span
                className="shrink-0 text-xs text-muted-foreground"
                title={
                    size.partial
                        ? `at least ${formatSize(size.bytes)} — part of this folder could not be read`
                        : undefined
                }
            >
                {size.partial ? "~" : ""}
                {formatSize(size.bytes)}
            </span>
        );
    return (
        <button
            type="button"
            className="shrink-0 cursor-pointer text-xs text-muted-foreground hover:text-foreground"
            title="Calculate folder size"
            onClick={onCalculate}
        >
            –
        </button>
    );
}
