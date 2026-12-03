import type { ReactNode } from "react";

import { ActionDialog } from "@/components/common/ActionDialog";

interface ConfirmDialogProps {
    open: boolean;
    onOpenChange: (open: boolean) => void;
    title: string;
    description?: ReactNode;
    confirmLabel?: string;
    /** Shown on the confirm button while `onConfirm` is still running. */
    pendingLabel?: string;
    destructive?: boolean;
    /**
     * Awaited before the dialog closes, so the confirm button stays disabled for
     * the whole operation. A rejection is shown in the dialog, which stays open;
     * callers that report failures elsewhere (the SFTP panel's banner, say)
     * simply catch them and resolve.
     */
    onConfirm: () => Promise<void> | void;
}

// An in-app replacement for `window.confirm`: it can name the exact target and
// spell out consequences, which matters for actions that recurse into a whole
// directory tree and cannot be undone.
export function ConfirmDialog({
    open,
    onOpenChange,
    title,
    description,
    confirmLabel = "Confirm",
    pendingLabel,
    destructive = false,
    onConfirm,
}: ConfirmDialogProps) {
    return (
        <ActionDialog
            open={open}
            onOpenChange={onOpenChange}
            title={title}
            description={description}
            actionLabel={confirmLabel}
            pendingLabel={pendingLabel}
            destructive={destructive}
            onAction={onConfirm}
        />
    );
}
