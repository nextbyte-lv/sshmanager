import { useEffect, useState } from "react";
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";

import { CheckboxField } from "@/components/common/CheckboxField";
import { ColorSwatchPicker } from "@/components/connections/ColorSwatchPicker";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Field, FieldLabel } from "@/components/ui/field";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { hasCredential, saveConnection, saveCredential, testConnection } from "@/lib/tauri";
import type { AuthType, ConnectionInput, ConnectionProfile, SecretKind } from "@/types/connection";

interface FormState {
  name: string;
  host: string;
  port: string;
  username: string;
  authType: AuthType;
  keyPath: string;
  tags: string;
  secret: string;
  color: string;
  manageUpdates: boolean;
}

const EMPTY_FORM: FormState = {
  name: "",
  host: "",
  port: "22",
  username: "",
  authType: "password",
  keyPath: "",
  tags: "",
  secret: "",
  color: "",
  manageUpdates: false,
};

function profileToForm(profile: ConnectionProfile): FormState {
  return {
    name: profile.name,
    host: profile.host,
    port: String(profile.port),
    username: profile.username,
    authType: profile.auth_type,
    keyPath: profile.key_path ?? "",
    tags: profile.tags.join(", "),
    secret: "",
    color: profile.color ?? "",
    manageUpdates: profile.manage_updates ?? false,
  };
}

interface ConnectionEditorDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  connection: ConnectionProfile | null;
  onSaved: (profile: ConnectionProfile) => void;
}

export function ConnectionEditorDialog({
  open,
  onOpenChange,
  connection,
  onSaved,
}: ConnectionEditorDialogProps) {
  const [form, setForm] = useState<FormState>(EMPTY_FORM);
  const [credentialSaved, setCredentialSaved] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [testStatus, setTestStatus] = useState<"idle" | "testing" | "success" | "error">("idle");
  const [testMessage, setTestMessage] = useState<string | null>(null);

  function setField<K extends keyof FormState>(key: K, value: FormState[K]) {
    setForm((f) => ({ ...f, [key]: value }));
  }

  useEffect(() => {
    if (!open) return;
    setError(null);
    setTestStatus("idle");
    setTestMessage(null);
    setForm(connection ? profileToForm(connection) : EMPTY_FORM);

    if (connection) {
      const kind: SecretKind = connection.auth_type === "password" ? "password" : "passphrase";
      hasCredential(connection.id, connection.username, kind)
        .then(setCredentialSaved)
        .catch(() => setCredentialSaved(false));
    } else {
      setCredentialSaved(false);
    }
  }, [open, connection]);

  async function handleBrowseKey() {
    // A picker that fails to open rejects; uncaught, the click would just do nothing.
    try {
      const path = await openFileDialog({ multiple: false, title: "Select private key file" });
      if (typeof path === "string") setField("keyPath", path);
    } catch (err) {
      setError(`Could not open the file picker: ${String(err)}`);
    }
  }

  function toInput(): ConnectionInput {
    return {
      name: form.name.trim(),
      host: form.host.trim(),
      port: Number(form.port) || 22,
      username: form.username.trim(),
      auth_type: form.authType,
      key_path: form.authType === "key" ? form.keyPath.trim() || null : null,
      tags: form.tags
        .split(",")
        .map((t) => t.trim())
        .filter(Boolean),
      color: form.color || null,
      manage_updates: form.manageUpdates,
    };
  }

  async function persist(): Promise<ConnectionProfile> {
    const saved = await saveConnection(connection?.id ?? null, toInput());
    if (form.secret.trim()) {
      const kind: SecretKind = form.authType === "password" ? "password" : "passphrase";
      await saveCredential(saved.id, saved.username, kind, form.secret.trim());
    }
    return saved;
  }

  async function handleSave() {
    setSaving(true);
    setError(null);
    try {
      const saved = await persist();
      onSaved(saved);
      onOpenChange(false);
    } catch (err) {
      setError(String(err));
    } finally {
      setSaving(false);
    }
  }

  async function handleTestConnect() {
    setTestStatus("testing");
    setTestMessage(null);
    setError(null);
    try {
      await testConnection(connection?.id ?? null, toInput(), form.secret.trim() || null);
      setTestStatus("success");
    } catch (err) {
      setTestStatus("error");
      setTestMessage(String(err));
    }
  }

  const secretLabel = form.authType === "password" ? "Password" : "Key passphrase";
  const secretPlaceholder = credentialSaved ? "•••••••• (saved — leave blank to keep)" : "";

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{connection ? "Edit connection" : "New connection"}</DialogTitle>
        </DialogHeader>

        <div className="grid gap-3">
          <Field>
            <FieldLabel htmlFor="name">Name</FieldLabel>
            <Input
              id="name"
              value={form.name}
              onChange={(e) => setField("name", e.target.value)}
              placeholder="My server"
            />
          </Field>

          <div className="grid grid-cols-3 gap-3">
            <Field className="col-span-2">
              <FieldLabel htmlFor="host">Host</FieldLabel>
              <Input
                id="host"
                value={form.host}
                onChange={(e) => setField("host", e.target.value)}
                placeholder="192.168.1.10"
              />
            </Field>
            <Field>
              <FieldLabel htmlFor="port">Port</FieldLabel>
              <Input
                id="port"
                inputMode="numeric"
                value={form.port}
                onChange={(e) => setField("port", e.target.value)}
              />
            </Field>
          </div>

          <Field>
            <FieldLabel htmlFor="username">Username</FieldLabel>
            <Input
              id="username"
              value={form.username}
              onChange={(e) => setField("username", e.target.value)}
              placeholder="root"
            />
          </Field>

          <Field>
            <FieldLabel>Auth type</FieldLabel>
            <Select
              value={form.authType}
              // A secret typed for one kind is never right for the other.
              onValueChange={(value) => setForm((f) => ({ ...f, authType: value as AuthType, secret: "" }))}
            >
              <SelectTrigger className="w-full">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="password">Password</SelectItem>
                <SelectItem value="key">Private key</SelectItem>
              </SelectContent>
            </Select>
          </Field>

          {form.authType === "key" && (
            <Field>
              <FieldLabel htmlFor="keyPath">Private key file</FieldLabel>
              <div className="flex gap-2">
                <Input
                  id="keyPath"
                  value={form.keyPath}
                  onChange={(e) => setField("keyPath", e.target.value)}
                  placeholder="C:\Users\you\.ssh\id_ed25519"
                />
                <Button type="button" variant="outline" onClick={handleBrowseKey}>
                  Browse
                </Button>
              </div>
            </Field>
          )}

          <Field>
            <FieldLabel htmlFor="secret">{secretLabel}</FieldLabel>
            <Input
              id="secret"
              type="password"
              value={form.secret}
              onChange={(e) => setField("secret", e.target.value)}
              placeholder={secretPlaceholder}
            />
          </Field>

          <Field>
            <FieldLabel htmlFor="tags">Tags</FieldLabel>
            <Input
              id="tags"
              value={form.tags}
              onChange={(e) => setField("tags", e.target.value)}
              placeholder="prod, web (comma separated)"
            />
          </Field>

          <Field>
            <FieldLabel>Terminal color</FieldLabel>
            <ColorSwatchPicker value={form.color} onChange={(color) => setField("color", color)} />
          </Field>

          <CheckboxField
            checked={form.manageUpdates}
            onCheckedChange={(checked) => setField("manageUpdates", checked)}
            label="I manage this server"
            description="Offer to run package upgrades from the pane toolbar"
          />

          {error && <p className="text-sm text-destructive">{error}</p>}
          {testStatus === "success" && <p className="text-sm text-emerald-500">Connected successfully.</p>}
          {testStatus === "error" && <p className="text-sm text-destructive">{testMessage}</p>}
        </div>

        <DialogFooter>
          <Button
            type="button"
            variant="outline"
            onClick={handleTestConnect}
            disabled={testStatus === "testing" || saving}
          >
            {testStatus === "testing" ? "Testing…" : "Test connect"}
          </Button>
          <Button type="button" onClick={handleSave} disabled={saving}>
            {saving ? "Saving…" : "Save"}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
