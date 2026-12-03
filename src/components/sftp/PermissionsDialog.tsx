import { useEffect, useState } from "react";

import { ActionDialog } from "@/components/common/ActionDialog";
import { CheckboxField } from "@/components/common/CheckboxField";
import { AccountSelect } from "@/components/sftp/AccountSelect";
import { ModePresets, PermissionGrid, SpecialBitToggles } from "@/components/sftp/ModeControls";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { formatOctal, formatSymbolic, parseOctal } from "@/lib/permissions";
import type { OwnerNames, SftpEntry } from "@/types/sftp";

export interface AttributeChange {
    mode: number;
    /** The chosen owner and group — the entry's own ids when left alone, null if the server sent none. */
    uid: number | null;
    gid: number | null;
    recursive: boolean;
}

interface PermissionsDialogProps {
    open: boolean;
    onOpenChange: (open: boolean) => void;
    /** The entry being edited — null whenever the dialog is closed. */
    entry: SftpEntry | null;
    /** Absolute remote path of `entry`, shown so there's no doubt what is changing. */
    path: string;
    /** The host's users and groups for the owner pickers; null until fetched. */
    owners: OwnerNames | null;
    /**
     * Applies the owner and mode. Rejections are caught and shown in the dialog, which stays
     * open so the value can be corrected — a refused chmod usually means the mode
     * was fine and the *file* was the problem, and the message says which.
     */
    onApply: (change: AttributeChange) => Promise<void>;
}

// Editing a remote mode by hand means either remembering what 2775 does or
// reasoning it out from `ls -l`. This shows both at once: the octal field, the
// checkbox grid and the symbolic string are all the same number.
export function PermissionsDialog({ open, onOpenChange, entry, path, owners, onApply }: PermissionsDialogProps) {
    const [mode, setMode] = useState(0);
    const [uid, setUid] = useState<number | null>(null);
    const [gid, setGid] = useState<number | null>(null);
    // Holds what's being typed in the octal field, including values too short to
    // parse. Null means "show the mode" — which is what the grid sets it back to,
    // so the field can never sit there disagreeing with the checkboxes.
    const [octalDraft, setOctalDraft] = useState<string | null>(null);
    const [recursive, setRecursive] = useState(false);

    useEffect(() => {
        if (!open) return;
        setMode(entry?.mode ?? 0);
        setUid(entry?.uid ?? null);
        setGid(entry?.gid ?? null);
        setOctalDraft(null);
        setRecursive(false);
    }, [open, entry]);

    function updateMode(next: number) {
        setOctalDraft(null);
        setMode(next);
    }

    function handleOctalChange(text: string) {
        setOctalDraft(text);
        const parsed = parseOctal(text);
        if (parsed !== null) setMode(parsed);
    }

    const octalText = octalDraft ?? formatOctal(mode);
    const octalInvalid = octalDraft !== null && parseOctal(octalDraft) === null;

    return (
        <ActionDialog
            open={open}
            onOpenChange={onOpenChange}
            title="Permissions"
            description={path}
            descriptionClassName="font-mono break-all text-foreground"
            actionLabel="Apply"
            pendingLabel="Applying…"
            actionDisabled={octalInvalid || entry === null}
            onAction={() => onApply({ mode, uid, gid, recursive })}
        >
            {uid !== null && gid !== null && (
                <div className="flex gap-2">
                    <AccountSelect
                        id="owner-user"
                        label="Owner"
                        value={uid}
                        accounts={owners?.users ?? []}
                        onChange={setUid}
                    />
                    <AccountSelect
                        id="owner-group"
                        label="Group"
                        value={gid}
                        accounts={owners?.groups ?? []}
                        onChange={setGid}
                    />
                </div>
            )}

            <div className="flex items-end gap-2">
                <div className="grid gap-1.5">
                    <Label htmlFor="mode-octal">Octal</Label>
                    <Input
                        id="mode-octal"
                        className="w-20 font-mono"
                        inputMode="numeric"
                        autoComplete="off"
                        spellCheck={false}
                        value={octalText}
                        aria-invalid={octalInvalid}
                        onChange={(e) => handleOctalChange(e.target.value.trim())}
                        onBlur={() => setOctalDraft(null)}
                    />
                </div>
                <span className="pb-1.5 font-mono text-muted-foreground">
                    {formatSymbolic(mode, entry?.is_dir ?? false, entry?.is_symlink ?? false)}
                </span>
            </div>

            <PermissionGrid mode={mode} onChange={updateMode} />
            <SpecialBitToggles mode={mode} onChange={updateMode} />
            <ModePresets mode={mode} onChange={updateMode} />

            {entry?.is_dir && (
                <CheckboxField
                    checked={recursive}
                    onCheckedChange={setRecursive}
                    label="Apply to everything inside this folder"
                    description={
                        <>
                            The same owner and mode for every file and subfolder, as{" "}
                            <span className="font-mono">chown -R</span> and{" "}
                            <span className="font-mono">chmod -R</span> would. Symlinks are left alone.
                        </>
                    }
                />
            )}

            {entry?.is_symlink && (
                <p className="text-xs text-muted-foreground">
                    This is a symlink, and a mode change follows it — the file it points at is what
                    changes, not the link.
                </p>
            )}

            {entry !== null && entry.uid !== null && (
                <p className="text-xs text-muted-foreground">
                    Changing the owner, or the mode of something this login doesn't own, is retried with
                    sudo when the server refuses it.
                </p>
            )}
        </ActionDialog>
    );
}
