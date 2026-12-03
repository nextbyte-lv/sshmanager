import type { MouseEvent, ReactNode } from "react";

import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

interface ResizeHandleProps {
    /** `vertical` is a column divider dragged sideways; `horizontal` a row divider dragged up and down. */
    orientation: "vertical" | "horizontal";
    onMouseDown: (e: MouseEvent) => void;
    /** With a hide action, a button to collapse the panel appears on hover. */
    hide?: { title: string; icon: ReactNode; onHide: () => void };
}

// The 1px divider beside a resizable panel, from `useResizablePanel`'s mouse handler.
export function ResizeHandle({ orientation, onMouseDown, hide }: ResizeHandleProps) {
    return (
        <div
            className={cn(
                "group relative shrink-0 bg-border hover:bg-accent",
                orientation === "vertical" ? "w-1 cursor-col-resize" : "h-1 cursor-row-resize",
            )}
            onMouseDown={onMouseDown}
        >
            {hide && (
                <Button
                    size="icon-xs"
                    variant="secondary"
                    title={hide.title}
                    className="absolute top-1/2 left-1/2 -translate-x-1/2 -translate-y-1/2 opacity-0 group-hover:opacity-100"
                    onClick={hide.onHide}
                >
                    {hide.icon}
                </Button>
            )}
        </div>
    );
}
