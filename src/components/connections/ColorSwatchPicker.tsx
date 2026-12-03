import { cn } from "@/lib/utils";

// Dark, low-saturation tints close to the terminal's default background
// lightness so foreground text stays readable regardless of which is picked.
const PRESET_COLORS = [
  "#2a1216",
  "#2a1c0d",
  "#2a230a",
  "#0f2416",
  "#0a2422",
  "#0d1c2a",
  "#15132a",
  "#20122a",
  "#2a1220",
];

/** What the native picker opens on when no colour is set: the terminal default. */
const CUSTOM_FALLBACK = "#0b0f19";

const SELECTED = "ring-2 ring-ring ring-offset-2 ring-offset-background";

interface ColorSwatchPickerProps {
  /** A hex colour, or "" for the terminal's default. */
  value: string;
  onChange: (color: string) => void;
}

// A row of round swatches: "default", the presets, then the system colour picker
// for anything else.
export function ColorSwatchPicker({ value, onChange }: ColorSwatchPickerProps) {
  return (
    <div className="flex items-center gap-1.5">
      <button
        type="button"
        title="Default"
        onClick={() => onChange("")}
        className={cn(
          "flex h-6 w-6 shrink-0 items-center justify-center rounded-full border border-border",
          value === "" && SELECTED,
        )}
      >
        <span className="h-3 w-3 rounded-full bg-muted-foreground/40" />
      </button>
      {PRESET_COLORS.map((color) => (
        <button
          key={color}
          type="button"
          title={color}
          onClick={() => onChange(color)}
          style={{ backgroundColor: color }}
          className={cn("h-6 w-6 shrink-0 rounded-full border border-border", value === color && SELECTED)}
        />
      ))}
      {/* A native colour input: its look is the OS swatch, so there is no shared
          control to replace it with. */}
      <input
        type="color"
        value={value || CUSTOM_FALLBACK}
        onChange={(e) => onChange(e.target.value)}
        title="Custom color"
        className="h-6 w-6 shrink-0 cursor-pointer rounded-full border border-border p-0"
      />
    </div>
  );
}
