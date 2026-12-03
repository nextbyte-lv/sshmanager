import { useState } from "react";
import { save as saveFileDialog } from "@tauri-apps/plugin-dialog";
import { toast } from "sonner";

import { ActionDialog } from "@/components/common/ActionDialog";
import { CheckboxField } from "@/components/common/CheckboxField";
import { exportConnections } from "@/lib/tauri";

interface ExportConnectionsDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  ids: string[] | null;
  count: number;
}

export function ExportConnectionsDialog({ open, onOpenChange, ids, count }: ExportConnectionsDialogProps) {
  const [includeSecrets, setIncludeSecrets] = useState(false);

  const scopeLabel =
    ids === null
      ? `Export all ${count} connection${count === 1 ? "" : "s"}`
      : `Export ${count} selected connection${count === 1 ? "" : "s"}`;

  async function handleExport() {
    const path = await saveFileDialog({
      defaultPath: "connections-export.json",
      filters: [{ name: "JSON", extensions: ["json"] }],
    });
    // A cancelled save dialog leaves this one open, still showing the choice.
    if (!path) return false;
    await exportConnections(path, ids, includeSecrets);
    toast.success(`Exported ${count} connection${count === 1 ? "" : "s"}`, { description: path });
  }

  return (
    <ActionDialog
      open={open}
      onOpenChange={(next) => {
        if (!next) setIncludeSecrets(false);
        onOpenChange(next);
      }}
      title={scopeLabel}
      actionLabel="Export"
      pendingLabel="Exporting…"
      onAction={handleExport}
    >
      <CheckboxField
        checked={includeSecrets}
        onCheckedChange={setIncludeSecrets}
        label="Include saved passwords/passphrases (plaintext)"
      />

      {includeSecrets && (
        <p className="text-sm text-destructive">
          The exported file will contain plaintext credentials — store and share it carefully.
        </p>
      )}
    </ActionDialog>
  );
}
