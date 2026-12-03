import { open as openFileDialog, save as saveFileDialog } from "@tauri-apps/plugin-dialog";
import { openPath } from "@tauri-apps/plugin-opener";
import { useCallback, useEffect, useState } from "react";

import { ConfirmDialog } from "@/components/common/ConfirmDialog";
import { ErrorBanner } from "@/components/common/ErrorBanner";
import { PromptDialog, type PromptRequest } from "@/components/common/PromptDialog";
import { PathBreadcrumbs } from "@/components/sftp/PathBreadcrumbs";
import { PermissionsDialog, type AttributeChange } from "@/components/sftp/PermissionsDialog";
import { SftpEntryRow } from "@/components/sftp/SftpEntryRow";
import { SftpToolbar } from "@/components/sftp/SftpToolbar";
import { UploadProgressBar } from "@/components/sftp/UploadProgressBar";
import { useDirSizes } from "@/hooks/useDirSizes";
import { useOwnerNames } from "@/hooks/useOwnerNames";
import { useSftpUpload } from "@/hooks/useSftpUpload";
import {
    describeUploadFailures,
    invalidEntryName,
    joinPath,
    parentPath,
    remoteBaseName,
    shellQuote,
} from "@/lib/sftp";
import {
    addFavoritePath,
    removeFavoritePath,
    sendInput,
    sftpCanonicalize,
    sftpDelete,
    sftpDownload,
    sftpListDir,
    sftpMkdir,
    sftpOpenFile,
    sftpRename,
    sftpSetMode,
    sftpSetOwner,
} from "@/lib/tauri";
import type { ConnectionProfile } from "@/types/connection";
import type { FileSyncEvent, SftpEntry } from "@/types/sftp";

interface SftpPanelProps {
    sessionId: string;
    width: number;
    connection: ConnectionProfile;
    onConnectionsChanged: () => void;
}

export function SftpPanel({ sessionId, width, connection, onConnectionsChanged }: SftpPanelProps) {
    const [path, setPath] = useState<string | null>(null);
    const [entries, setEntries] = useState<SftpEntry[]>([]);
    const [loading, setLoading] = useState(false);
    // Two error slots, deliberately separate. `listError` belongs to the current
    // listing and every refresh clears it; `actionError` belongs to the last thing
    // the user asked for, and only their next action clears it. They shared one
    // slot before, and the `refresh()` at the end of an upload wiped the very
    // message the upload had just produced — a transfer that failed outright
    // looked like the button doing nothing at all.
    const [listError, setListError] = useState<string | null>(null);
    const [actionError, setActionError] = useState<string | null>(null);
    const [syncStatus, setSyncStatus] = useState<Record<string, FileSyncEvent>>({});
    const [pendingDelete, setPendingDelete] = useState<SftpEntry | null>(null);
    const [permissionsTarget, setPermissionsTarget] = useState<SftpEntry | null>(null);
    const [prompt, setPrompt] = useState<PromptRequest | null>(null);

    const { owners, userName, groupName } = useOwnerNames(sessionId);
    const dirSizes = useDirSizes(sessionId, setActionError);
    const { progress: uploadProgress, upload } = useSftpUpload(sessionId, setActionError);
    const resetDirSizes = dirSizes.reset;

    useEffect(() => {
        sftpCanonicalize(sessionId, ".")
            .then(setPath)
            .catch((err) => setListError(String(err)));
    }, [sessionId]);

    const refresh = useCallback(() => {
        if (path === null) return;
        setLoading(true);
        setListError(null);
        resetDirSizes();
        sftpListDir(sessionId, path)
            .then(setEntries)
            .catch((err) => setListError(String(err)))
            .finally(() => setLoading(false));
    }, [sessionId, path, resetDirSizes]);

    useEffect(() => {
        refresh();
    }, [refresh]);

    // A failure belongs to the directory it happened in: leaving it on screen
    // while the user browses elsewhere would pin it to the wrong listing.
    useEffect(() => {
        setActionError(null);
    }, [path]);

    /** Runs a user action, turning a rejection into the panel's action error. */
    async function attempt(action: () => Promise<unknown>) {
        try {
            await action();
        } catch (err) {
            setActionError(String(err));
        }
    }

    function handleCdHere() {
        if (path === null) return;
        void sendInput(sessionId, `cd ${shellQuote(path)}\n`);
    }

    async function uploadPaths(localPaths: string[]) {
        if (path === null || localPaths.length === 0) return;
        setActionError(null);
        const failures = await upload(localPaths, path);
        refresh();
        // After the refresh on purpose: `refresh()` only clears its own error, and
        // this summary is the last word on the transfer either way.
        const summary = describeUploadFailures(failures);
        if (summary) setActionError(summary);
    }

    // Files and folders differ only in the dialog flag, so both menu items land
    // here. The picker call sits inside the try because a dialog that fails to
    // open rejects, and an unhandled rejection in a click handler is precisely
    // the silent "nothing happened" this panel must never show.
    async function pickAndUpload(directory: boolean) {
        if (path === null) return;
        let localPaths: string[];
        try {
            const selected = await openFileDialog({
                directory,
                multiple: true,
                title: (directory ? "Upload folder to " : "Upload to ") + path,
            });
            localPaths = Array.isArray(selected) ? selected : selected ? [selected] : [];
        } catch (err) {
            setActionError(`Could not open the file picker: ${String(err)}`);
            return;
        }
        await uploadPaths(localPaths);
    }

    async function handleDownload(entry: SftpEntry) {
        if (path === null) return;
        let savePath: string | null;
        try {
            savePath = await saveFileDialog({ defaultPath: entry.name });
        } catch (err) {
            setActionError(`Could not open the save dialog: ${String(err)}`);
            return;
        }
        if (!savePath) return;
        await attempt(() => sftpDownload(sessionId, joinPath(path, entry.name), savePath));
    }

    async function handleOpen(entry: SftpEntry) {
        if (path === null) return;
        const remotePath = joinPath(path, entry.name);
        await attempt(async () => {
            const localPath = await sftpOpenFile(sessionId, remotePath, (event) => {
                setSyncStatus((prev) => ({ ...prev, [remotePath]: event }));
                if (event.type === "error") setActionError(event.message);
            });
            await openPath(localPath);
        });
    }

    // The three name prompts reject to the dialog rather than the banner: it stays
    // open on a refusal, so the name can be fixed right where it was typed.
    function askNewFolder() {
        if (path === null) return;
        setPrompt({
            title: "New folder",
            label: "Name",
            actionLabel: "Create",
            pendingLabel: "Creating…",
            validate: invalidEntryName,
            onSubmit: async (name) => {
                await sftpMkdir(sessionId, joinPath(path, name));
                refresh();
            },
        });
    }

    function askRename(entry: SftpEntry) {
        if (path === null) return;
        setPrompt({
            title: `Rename ${entry.is_dir ? "folder" : "file"}`,
            label: "New name",
            initialValue: entry.name,
            actionLabel: "Rename",
            pendingLabel: "Renaming…",
            validate: invalidEntryName,
            onSubmit: async (name) => {
                if (name === entry.name) return;
                await sftpRename(sessionId, joinPath(path, entry.name), joinPath(path, name));
                refresh();
            },
        });
    }

    function askAddFavorite() {
        if (path === null) return;
        setPrompt({
            title: "Add to favorites",
            label: "Favorite name",
            initialValue: remoteBaseName(path),
            actionLabel: "Add",
            onSubmit: async (label) => {
                await addFavoritePath(connection.id, label, path);
                onConnectionsChanged();
            },
        });
    }

    async function handleDelete(entry: SftpEntry) {
        if (path === null) return;
        await attempt(async () => {
            await sftpDelete(sessionId, joinPath(path, entry.name), entry.is_dir);
            refresh();
        });
    }

    // Left to throw: the dialog shows the failure itself and stays open, so a
    // refusal the sudo retry couldn't get past can be read next to the mode that
    // caused it.
    async function handleApplyAttributes(entry: SftpEntry, { mode, uid, gid, recursive }: AttributeChange) {
        if (path === null) return;
        const target = joinPath(path, entry.name);
        try {
            // Owner first: chown(2) clears setuid/setgid on a regular file, so a
            // mode applied before it could lose the very bits it just set. Only
            // when it actually changed — a recursive chmod must not also flatten
            // every child's ownership to the folder's.
            if (uid !== null && gid !== null && (uid !== entry.uid || gid !== entry.gid))
                await sftpSetOwner(sessionId, target, uid, gid, recursive);
            await sftpSetMode(sessionId, target, mode, recursive);
        } finally {
            // Either step may have landed before the other failed.
            refresh();
        }
    }

    async function handleRemoveFavorite(favoriteId: string) {
        await attempt(async () => {
            await removeFavoritePath(connection.id, favoriteId);
            onConnectionsChanged();
        });
    }

    // Folders in this listing with no size yet: what the toolbar button measures,
    // and what tells it whether there is anything left to measure.
    const unsizedFolders =
        path === null
            ? []
            : entries
                  .filter((entry) => entry.is_dir && entry.name !== "." && entry.name !== "..")
                  .map((entry) => joinPath(path, entry.name))
                  .filter((folder) => !(folder in dirSizes.sizes) && !dirSizes.sizing.includes(folder));

    return (
        <div className="flex h-full shrink-0 flex-col border-l border-border bg-card" style={{ width }}>
            <SftpToolbar
                ready={path !== null}
                onUp={() => path !== null && setPath(parentPath(path))}
                onRefresh={refresh}
                unsizedCount={unsizedFolders.length}
                onCalculateSizes={() => void dirSizes.calculate(unsizedFolders)}
                onNewFolder={askNewFolder}
                uploading={uploadProgress !== null}
                onUpload={(directory) => void pickAndUpload(directory)}
                onCdHere={handleCdHere}
                favorites={connection.favorite_paths}
                onAddFavorite={askAddFavorite}
                onOpenFavorite={setPath}
                onRemoveFavorite={(id) => void handleRemoveFavorite(id)}
            />

            <PathBreadcrumbs path={path} onNavigate={setPath} />

            {uploadProgress && <UploadProgressBar progress={uploadProgress} />}
            {actionError && <ErrorBanner message={actionError} onDismiss={() => setActionError(null)} />}
            {listError && <ErrorBanner message={listError} />}

            <div className="flex-1 overflow-y-auto">
                {(loading || path === null) && <p className="p-2 text-xs text-muted-foreground">Loading…</p>}
                {!loading && path !== null && entries.length === 0 && (
                    <p className="p-2 text-xs text-muted-foreground">Empty directory</p>
                )}
                {!loading &&
                    path !== null &&
                    entries.map((entry) => {
                        const entryPath = joinPath(path, entry.name);
                        return (
                            <SftpEntryRow
                                key={entry.name}
                                entry={entry}
                                sync={syncStatus[entryPath]}
                                size={dirSizes.sizes[entryPath]}
                                sizing={dirSizes.sizing.includes(entryPath)}
                                userName={userName}
                                groupName={groupName}
                                onActivate={() => (entry.is_dir ? setPath(entryPath) : void handleOpen(entry))}
                                onOpen={() => void handleOpen(entry)}
                                onDownload={() => void handleDownload(entry)}
                                onRename={() => askRename(entry)}
                                onDelete={() => setPendingDelete(entry)}
                                onEditAttributes={() => setPermissionsTarget(entry)}
                                onCalculateSize={() => void dirSizes.calculate([entryPath])}
                            />
                        );
                    })}
            </div>

            <PromptDialog request={prompt} onClose={() => setPrompt(null)} />

            <PermissionsDialog
                open={permissionsTarget !== null}
                onOpenChange={(open) => {
                    if (!open) setPermissionsTarget(null);
                }}
                entry={permissionsTarget}
                path={joinPath(path ?? "", permissionsTarget?.name ?? "")}
                owners={owners}
                onApply={async (change) => {
                    if (permissionsTarget) await handleApplyAttributes(permissionsTarget, change);
                }}
            />

            <ConfirmDialog
                open={pendingDelete !== null}
                onOpenChange={(open) => {
                    if (!open) setPendingDelete(null);
                }}
                title={`Delete this ${pendingDelete?.is_dir ? "folder" : "file"}?`}
                description={
                    pendingDelete && (
                        <>
                            <span className="block font-mono break-all text-foreground">
                                {joinPath(path ?? "", pendingDelete.name)}
                            </span>
                            <span className="mt-2 block">
                                {pendingDelete.is_dir
                                    ? "Everything inside it is deleted too. This cannot be undone."
                                    : "This cannot be undone."}
                            </span>
                        </>
                    )
                }
                confirmLabel="Delete"
                pendingLabel="Deleting…"
                destructive
                onConfirm={async () => {
                    if (pendingDelete) await handleDelete(pendingDelete);
                }}
            />
        </div>
    );
}
