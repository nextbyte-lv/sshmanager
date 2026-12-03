import { useEffect, useId, useRef, useState } from "react";

import { ActionDialog } from "@/components/common/ActionDialog";
import { Field, FieldError, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";

export interface PromptRequest {
    title: string;
    label: string;
    initialValue?: string;
    placeholder?: string;
    actionLabel: string;
    pendingLabel?: string;
    /** A reason the value can't be used, or null when it can. An empty value is always refused. */
    validate?: (value: string) => string | null;
    /** Rejections are shown in the dialog, which stays open for another try. */
    onSubmit: (value: string) => Promise<void> | void;
}

interface PromptDialogProps {
    /** What to ask; null closes the dialog. */
    request: PromptRequest | null;
    onClose: () => void;
}

// An in-app replacement for `window.prompt`: it takes the app's theme, refuses an
// unusable value before it reaches the server, and keeps a server-side refusal on
// screen next to the value that caused it instead of in a banner behind it.
export function PromptDialog({ request, onClose }: PromptDialogProps) {
    const inputId = useId();
    // The request is cleared the moment the dialog starts to close; the last one
    // stays on screen so the fade-out does not flash an empty title.
    const lastRequest = useRef(request);
    if (request) lastRequest.current = request;
    const shown = request ?? lastRequest.current;
    const [value, setValue] = useState("");

    useEffect(() => {
        if (request) setValue(request.initialValue ?? "");
    }, [request]);

    const empty = value === "";
    const problem = empty ? null : (shown?.validate?.(value) ?? null);

    return (
        <ActionDialog
            open={request !== null}
            onOpenChange={(open) => {
                if (!open) onClose();
            }}
            title={shown?.title ?? ""}
            actionLabel={shown?.actionLabel ?? "OK"}
            pendingLabel={shown?.pendingLabel}
            actionDisabled={empty || problem !== null}
            submitOnEnter
            onAction={() => request?.onSubmit(value)}
        >
            <Field>
                <FieldLabel htmlFor={inputId}>{shown?.label}</FieldLabel>
                <Input
                    id={inputId}
                    value={value}
                    placeholder={shown?.placeholder}
                    autoComplete="off"
                    spellCheck={false}
                    aria-invalid={problem !== null}
                    onChange={(e) => setValue(e.target.value)}
                    onFocus={(e) => e.currentTarget.select()}
                />
                {problem && <FieldError>{problem}</FieldError>}
            </Field>
        </ActionDialog>
    );
}
