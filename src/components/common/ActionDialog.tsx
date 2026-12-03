import type { ReactNode } from "react";
import { useEffect, useState } from "react";

import { Button } from "@/components/ui/button";
import {
    Dialog,
    DialogContent,
    DialogDescription,
    DialogFooter,
    DialogHeader,
    DialogTitle,
} from "@/components/ui/dialog";
import { cn } from "@/lib/utils";

export interface ActionDialogProps {
    open: boolean;
    onOpenChange: (open: boolean) => void;
    title: ReactNode;
    description?: ReactNode;
    descriptionClassName?: string;
    /** The form or explanation between the header and the buttons. */
    children?: ReactNode;
    actionLabel: string;
    /** Shown on the action button while `onAction` is still running. */
    pendingLabel?: string;
    destructive?: boolean;
    /** Holds the action button back, e.g. while a field is invalid. */
    actionDisabled?: boolean;
    /**
     * Awaited with both buttons disabled. Resolving closes the dialog, unless it
     * resolves to `false` (the action was abandoned, say a file picker was
     * cancelled). Rejecting keeps the dialog open with the message under the
     * form, so whatever was refused can be corrected next to the error.
     */
    onAction: () => Promise<boolean | void> | boolean | void;
    /**
     * Wraps the body in a form so Enter in its text field runs the action.
     * Opt-in, and meant for a body with a single text field and no buttons: any
     * button in `children` left without `type="button"` would submit it too.
     */
    submitOnEnter?: boolean;
    className?: string;
}

// The shell every "do this one thing" dialog shares: a Cancel and one primary
// button, both locked while the action runs, and an error line that only the
// next attempt clears. Closing is refused mid-action, because that would hide an
// operation that is still running on the server and strand the busy state.
export function ActionDialog({
    open,
    onOpenChange,
    title,
    description,
    descriptionClassName,
    children,
    actionLabel,
    pendingLabel,
    destructive = false,
    actionDisabled = false,
    onAction,
    submitOnEnter = false,
    className,
}: ActionDialogProps) {
    const [busy, setBusy] = useState(false);
    const [error, setError] = useState<string | null>(null);

    // A message belongs to the attempt that produced it, not to the next opening.
    useEffect(() => {
        if (open) setError(null);
    }, [open]);

    async function handleAction() {
        if (busy || actionDisabled) return;
        setBusy(true);
        setError(null);
        try {
            const result = await onAction();
            if (result !== false) onOpenChange(false);
        } catch (err) {
            setError(String(err));
        } finally {
            setBusy(false);
        }
    }

    const hasBody = Boolean(children) || error !== null;
    const body = (
        <>
            {children}
            {error && <p className="text-sm text-destructive">{error}</p>}
        </>
    );

    return (
        <Dialog
            open={open}
            onOpenChange={(next) => {
                if (busy) return;
                onOpenChange(next);
            }}
        >
            <DialogContent className={cn("sm:max-w-md", className)}>
                <DialogHeader>
                    <DialogTitle>{title}</DialogTitle>
                    {description && (
                        <DialogDescription className={descriptionClassName}>
                            {description}
                        </DialogDescription>
                    )}
                </DialogHeader>

                {submitOnEnter ? (
                    // A form with one text field submits on Enter by itself,
                    // without needing a submit button of its own. The footer
                    // stays outside so its buttons can never submit twice.
                    <form
                        className="grid gap-3"
                        onSubmit={(e) => {
                            e.preventDefault();
                            void handleAction();
                        }}
                    >
                        {body}
                    </form>
                ) : (
                    hasBody && <div className="grid gap-3">{body}</div>
                )}

                <DialogFooter>
                    <Button
                        type="button"
                        variant="outline"
                        onClick={() => onOpenChange(false)}
                        disabled={busy}
                    >
                        Cancel
                    </Button>
                    <Button
                        type="button"
                        variant={destructive ? "destructive" : "default"}
                        onClick={() => void handleAction()}
                        disabled={busy || actionDisabled}
                    >
                        {busy ? (pendingLabel ?? actionLabel) : actionLabel}
                    </Button>
                </DialogFooter>
            </DialogContent>
        </Dialog>
    );
}
