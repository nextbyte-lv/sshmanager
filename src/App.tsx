import { useEffect, useMemo, useState } from "react";
import { PanelLeftOpen } from "lucide-react";

import { ConfirmDialog } from "@/components/common/ConfirmDialog";
import { ResizeHandle } from "@/components/common/ResizeHandle";
import { ConnectionEditorDialog } from "@/components/connections/ConnectionEditorDialog";
import { ConnectionList } from "@/components/connections/ConnectionList";
import { ConnectionsSettingsDialog } from "@/components/connections/ConnectionsSettingsDialog";
import { Workspace } from "@/components/workspace/Workspace";
import { Button } from "@/components/ui/button";
import { Toaster } from "@/components/ui/sonner";
import { useResizablePanel } from "@/hooks/useResizablePanel";
import { deleteConnection, duplicateConnection, listConnections } from "@/lib/tauri";
import { createTab } from "@/lib/workspace";
import type { ConnectionProfile } from "@/types/connection";
import type { Tab } from "@/types/workspace";

function App() {
  const [connections, setConnections] = useState<ConnectionProfile[]>([]);
  const [tabs, setTabs] = useState<Tab[]>([]);
  const [activeTabId, setActiveTabId] = useState<string | null>(null);
  const [editorOpen, setEditorOpen] = useState(false);
  const [editingConnection, setEditingConnection] = useState<ConnectionProfile | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [pendingDelete, setPendingDelete] = useState<ConnectionProfile | null>(null);
  const sidebar = useResizablePanel({
    defaultSize: 288,
    minSize: 200,
    maxSize: 600,
    collapseThreshold: 120,
    direction: "grow-right",
  });

  async function refresh() {
    setConnections(await listConnections());
  }

  useEffect(() => {
    void refresh();
  }, []);

  function handleAdd() {
    setEditingConnection(null);
    setEditorOpen(true);
  }

  function handleEdit(profile: ConnectionProfile) {
    setEditingConnection(profile);
    setEditorOpen(true);
  }

  async function handleDuplicate(profile: ConnectionProfile) {
    await duplicateConnection(profile.id);
    await refresh();
  }

  async function deletePendingConnection() {
    if (!pendingDelete) return;
    await deleteConnection(pendingDelete.id);
    await refresh();
  }

  function handleSaved() {
    void refresh();
  }

  const activeConnectionCounts = useMemo(() => {
    const counts: Record<string, number> = {};
    for (const tab of tabs) {
      for (const pane of Object.values(tab.panes)) {
        counts[pane.connectionId] = (counts[pane.connectionId] ?? 0) + 1;
      }
    }
    return counts;
  }, [tabs]);

  function openNewTab(connection: ConnectionProfile) {
    const tab = createTab(connection);
    setTabs((prev) => [...prev, tab]);
    setActiveTabId(tab.id);
  }

  function closeTab(tabId: string) {
    const next = tabs.filter((t) => t.id !== tabId);
    setTabs(next);
    if (activeTabId === tabId) {
      setActiveTabId(next.length ? next[next.length - 1].id : null);
    }
  }

  function updateTab(tabId: string, updater: (tab: Tab) => Tab | null) {
    const next = tabs.flatMap((t) => {
      if (t.id !== tabId) return [t];
      const updated = updater(t);
      return updated ? [updated] : [];
    });
    setTabs(next);
    if (next.length !== tabs.length && activeTabId === tabId) {
      setActiveTabId(next.length ? next[next.length - 1].id : null);
    }
  }

  return (
    <main className="flex h-screen w-screen overflow-hidden bg-background text-foreground">
      {sidebar.open ? (
        <>
          <ConnectionList
            connections={connections}
            activeId={null}
            activeCounts={activeConnectionCounts}
            width={sidebar.size}
            onConnect={openNewTab}
            onEdit={handleEdit}
            onDuplicate={handleDuplicate}
            onDelete={setPendingDelete}
            onAdd={handleAdd}
            onOpenSettings={() => setSettingsOpen(true)}
          />
          <ResizeHandle orientation="vertical" onMouseDown={sidebar.handleMouseDown} />
        </>
      ) : (
        <div className="flex w-6 shrink-0 flex-col items-center border-r border-border bg-card pt-2">
          <Button
            size="icon-xs"
            variant="ghost"
            title="Show connections"
            onClick={() => sidebar.setOpen(true)}
          >
            <PanelLeftOpen />
          </Button>
        </div>
      )}

      <Workspace
        tabs={tabs}
        activeTabId={activeTabId}
        connections={connections}
        onActivateTab={setActiveTabId}
        onCloseTab={closeTab}
        onUpdateTab={updateTab}
        onConnectionsChanged={refresh}
      />

      <ConnectionEditorDialog
        open={editorOpen}
        onOpenChange={setEditorOpen}
        connection={editingConnection}
        onSaved={handleSaved}
      />

      <ConnectionsSettingsDialog
        open={settingsOpen}
        onOpenChange={setSettingsOpen}
        connections={connections}
        onImported={refresh}
      />

      <ConfirmDialog
        open={pendingDelete !== null}
        onOpenChange={(open) => {
          if (!open) setPendingDelete(null);
        }}
        title={`Delete "${pendingDelete?.name ?? ""}"?`}
        description="This also removes its saved credential."
        confirmLabel="Delete"
        pendingLabel="Deleting…"
        destructive
        onConfirm={deletePendingConnection}
      />

      <Toaster position="bottom-right" />
    </main>
  );
}

export default App;
