import { Fragment } from "react";

import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
    formatOctal,
    hasBit,
    hasSpecial,
    MODE_PRESETS,
    SET_GID,
    SET_UID,
    STICKY,
    withBit,
    withSpecial,
    type What,
    type Who,
} from "@/lib/permissions";

// Each control here edits the same number, so the octal field, the grid and the
// presets can never disagree: they all read `mode` and hand back a new one.
interface ModeControlProps {
    mode: number;
    onChange: (mode: number) => void;
}

const WHO_ROWS: { who: Who; label: string }[] = [
    { who: "owner", label: "Owner" },
    { who: "group", label: "Group" },
    { who: "other", label: "Others" },
];

const WHAT_COLUMNS: { what: What; label: string }[] = [
    { what: "read", label: "Read" },
    { what: "write", label: "Write" },
    { what: "exec", label: "Execute" },
];

const SPECIAL_BITS: { bit: number; label: string; title: string }[] = [
    { bit: SET_UID, label: "setuid", title: "Runs as the file's owner rather than whoever started it" },
    {
        bit: SET_GID,
        label: "setgid",
        title: "Runs as the file's group; on a folder, new entries inherit that group",
    },
    { bit: STICKY, label: "sticky", title: "On a folder, only an entry's owner may delete it" },
];

/** Read / write / execute for owner, group and others, as a 3×3 checkbox grid. */
export function PermissionGrid({ mode, onChange }: ModeControlProps) {
    return (
        <div className="grid grid-cols-[auto_repeat(3,minmax(0,1fr))] items-center gap-x-3 gap-y-2">
            <span />
            {WHAT_COLUMNS.map(({ what, label }) => (
                <span key={what} className="text-center text-xs text-muted-foreground">
                    {label}
                </span>
            ))}
            {WHO_ROWS.map(({ who, label }) => (
                <Fragment key={who}>
                    <span className="text-xs text-muted-foreground">{label}</span>
                    {WHAT_COLUMNS.map(({ what }) => (
                        <div key={what} className="flex justify-center">
                            <Checkbox
                                aria-label={`${label} ${what}`}
                                checked={hasBit(mode, who, what)}
                                onCheckedChange={(checked) => onChange(withBit(mode, who, what, checked))}
                            />
                        </div>
                    ))}
                </Fragment>
            ))}
        </div>
    );
}

/** setuid, setgid and sticky — the leading octal digit. */
export function SpecialBitToggles({ mode, onChange }: ModeControlProps) {
    return (
        <div className="flex flex-wrap items-center gap-3">
            {SPECIAL_BITS.map(({ bit, label, title }) => (
                <label key={label} className="flex items-center gap-1.5 text-xs text-muted-foreground" title={title}>
                    <Checkbox
                        checked={hasSpecial(mode, bit)}
                        onCheckedChange={(checked) => onChange(withSpecial(mode, bit, checked))}
                    />
                    <span>{label}</span>
                </label>
            ))}
        </div>
    );
}

/** One-click common modes; the one matching `mode` is highlighted. */
export function ModePresets({ mode, onChange }: ModeControlProps) {
    return (
        <div className="flex flex-wrap items-center gap-1.5">
            {MODE_PRESETS.map(({ mode: preset, hint }) => (
                <Button
                    key={preset}
                    type="button"
                    size="xs"
                    variant={mode === preset ? "default" : "outline"}
                    className="font-mono"
                    title={hint}
                    onClick={() => onChange(preset)}
                >
                    {formatOctal(preset)}
                </Button>
            ))}
        </div>
    );
}
