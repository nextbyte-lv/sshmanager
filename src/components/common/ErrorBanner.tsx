import { X } from "lucide-react";

import { Button } from "@/components/ui/button";

interface ErrorBannerProps {
    message: string;
    /** Given, the banner gets a dismiss button; left out, it stays until its owner clears it. */
    onDismiss?: () => void;
}

// A one-line failure strip across the top of a side or docked panel.
export function ErrorBanner({ message, onDismiss }: ErrorBannerProps) {
    return (
        <div className="flex shrink-0 items-start gap-1 border-b border-border px-2 py-1 text-xs text-destructive">
            <span className="min-w-0 flex-1 break-words">{message}</span>
            {onDismiss && (
                <Button size="icon-xs" variant="ghost" title="Dismiss" onClick={onDismiss}>
                    <X />
                </Button>
            )}
        </div>
    );
}
