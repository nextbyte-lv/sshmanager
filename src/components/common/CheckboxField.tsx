import type { ReactNode } from "react";

import { Checkbox } from "@/components/ui/checkbox";

interface CheckboxFieldProps {
    checked: boolean;
    onCheckedChange: (checked: boolean) => void;
    label: ReactNode;
    /** A muted second line under the label. */
    description?: ReactNode;
}

// A checkbox with a label and an optional explanation under it. The whole block is
// one <label>, so clicking the text toggles the box as well.
export function CheckboxField({ checked, onCheckedChange, label, description }: CheckboxFieldProps) {
    return (
        <label className="flex items-start gap-2 text-sm">
            <Checkbox checked={checked} onCheckedChange={onCheckedChange} className="mt-0.5" />
            <span>
                {label}
                {description && <span className="block text-xs text-muted-foreground">{description}</span>}
            </span>
        </label>
    );
}
