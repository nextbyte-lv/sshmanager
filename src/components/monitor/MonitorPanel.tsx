import { AlertTriangle } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { ConfirmDialog } from "@/components/common/ConfirmDialog";
import { ErrorBanner } from "@/components/common/ErrorBanner";
import { ConnectionsTable } from "@/components/monitor/ConnectionsTable";
import { MonitorStats } from "@/components/monitor/MonitorStats";
import { MonitorToolbar, type MonitorTab } from "@/components/monitor/MonitorToolbar";
import { PortsTable } from "@/components/monitor/PortsTable";
import { ProcessTable, type CpuScale } from "@/components/monitor/ProcessTable";
import { useFlashPids } from "@/hooks/useFlashPids";
import { useHostSample } from "@/hooks/useHostSample";
import {
    DEFAULT_DIRECTION,
    filterProcesses,
    sortProcesses,
    type SortColumn,
    type SortDirection,
} from "@/lib/monitor";
import { monitorKill, monitorMemoryModules, monitorPorts } from "@/lib/tauri";
import { cn } from "@/lib/utils";
import type { KillSignal, ListeningSocket, MemoryInventory, Process } from "@/types/monitor";

/**
 * The table renders this many rows of the current sort. A busy host has thousands
 * of processes and no dock is tall enough to show them; capping the DOM is what
 * actually keeps the panel responsive.
 */
const ROW_CAP = 300;

const SIGNAL_LABEL: Record<KillSignal, string> = {
    term: "End process",
    kill: "Force kill",
    int: "Interrupt",
    hup: "Reload",
};

interface MonitorPanelProps {
    sessionId: string;
    /** Height of the dock in pixels, driven by the divider above it. */
    height: number;
    maximized: boolean;
    onToggleMaximized: () => void;
    onClose: () => void;
}

export function MonitorPanel({ sessionId, height, maximized, onToggleMaximized, onClose }: MonitorPanelProps) {
    const panelRef = useRef<HTMLDivElement>(null);

    const [intervalMs, setIntervalMs] = useState(2000);
    const [refreshKey, setRefreshKey] = useState(0);
    // Off by default: attributing other users' sockets and reading their
    // /proc/<pid>/exe both need root, and nobody wants a sudo entry in the
    // server's auth log every two seconds unless they asked for one.
    const [elevated, setElevated] = useState(false);
    // Two error slots, never one: the poll's error belongs to the poll and is
    // cleared by it, `actionError` belongs to whatever the user last asked for.
    // Sharing a slot means the poll -- which always runs last -- wipes the message
    // the user needs.
    const {
        snapshot,
        history,
        error: listError,
        paused: pollPaused,
    } = useHostSample({ sessionId, intervalMs, refreshKey, elevated, panelRef });
    const [actionError, setActionError] = useState<string | null>(null);

    const [tab, setTab] = useState<MonitorTab>("processes");
    const [filter, setFilter] = useState("");
    const [sortColumn, setSortColumn] = useState<SortColumn>("cpu");
    const [sortDirection, setSortDirection] = useState<SortDirection>("desc");
    const [cpuScale, setCpuScale] = useState<CpuScale>("core");
    const [flashEnabled, setFlashEnabled] = useState(true);

    const [ports, setPorts] = useState<ListeningSocket[] | null>(null);
    const [portsError, setPortsError] = useState<string | null>(null);
    const [killTarget, setKillTarget] = useState<{ process: Process; signal: KillSignal } | null>(null);

    // Physical memory modules, read on demand rather than sampled.
    const [modules, setModules] = useState<MemoryInventory | null>(null);
    const [modulesLoading, setModulesLoading] = useState(false);
    const [modulesError, setModulesError] = useState<string | null>(null);

    const loadPorts = useCallback(async () => {
        setPortsError(null);
        try {
            setPorts(await monitorPorts(sessionId));
        } catch (error) {
            setPortsError(String(error));
        }
    }, [sessionId]);

    // Listening sockets change rarely, so they are fetched when the tab opens and
    // on an explicit refresh rather than on the sample timer.
    useEffect(() => {
        if (tab === "ports") void loadPorts();
    }, [tab, refreshKey, loadPorts]);

    // Physical memory modules never change while the host is up, so unlike ports
    // this is read once, on an explicit click, and kept — not refetched on the
    // refresh button. The read escalates to sudo on hosts where SMBIOS is the only
    // source, and repeating that on a timer would be indefensible.
    const loadModules = useCallback(async () => {
        setModulesError(null);
        setModulesLoading(true);
        try {
            setModules(await monitorMemoryModules(sessionId));
        } catch (error) {
            setModulesError(String(error));
        } finally {
            setModulesLoading(false);
        }
    }, [sessionId]);

    // A reconnect hands the pane a new session id, and it may well be a different
    // host — the old machine's DIMMs must not stay on screen.
    useEffect(() => {
        setModules(null);
        setModulesError(null);
    }, [sessionId]);

    const rows = useMemo(() => {
        if (!snapshot) return [];
        return sortProcesses(filterProcesses(snapshot.processes, filter), sortColumn, sortDirection);
    }, [snapshot, filter, sortColumn, sortDirection]);

    const visible = useMemo(() => rows.slice(0, ROW_CAP), [rows]);
    const visiblePids = useMemo(() => visible.map((process) => process.pid), [visible]);
    const flashPids = useFlashPids(visiblePids, `${sortColumn}:${sortDirection}:${filter}`, flashEnabled);

    function handleSort(column: SortColumn) {
        if (column === sortColumn) {
            setSortDirection((direction) => (direction === "asc" ? "desc" : "asc"));
            return;
        }
        setSortColumn(column);
        setSortDirection(DEFAULT_DIRECTION[column]);
    }

    // Every await in a click handler needs a catch that reaches the screen: in a
    // desktop webview there is no console anyone is watching.
    async function copyToClipboard(text: string) {
        setActionError(null);
        try {
            await navigator.clipboard.writeText(text);
        } catch (error) {
            setActionError(`could not copy to the clipboard: ${error}`);
        }
    }

    async function signalTarget() {
        if (!killTarget) return;
        setActionError(null);
        try {
            // `start_ticks` is the process identity the row was drawn from; the
            // backend refuses the signal if the pid has since been recycled.
            await monitorKill(sessionId, killTarget.process.pid, killTarget.process.start_ticks, killTarget.signal);
            setRefreshKey((key) => key + 1);
        } catch (error) {
            setActionError(String(error));
        }
    }

    return (
        <div
            ref={panelRef}
            className="flex min-h-0 shrink-0 flex-col border-t border-border bg-card"
            style={maximized ? { flex: "1 1 0%" } : { height }}
        >
            <MonitorToolbar
                tab={tab}
                onTabChange={setTab}
                connectionCount={snapshot?.connections.length ?? 0}
                filter={filter}
                onFilterChange={setFilter}
                cpuScale={cpuScale}
                onToggleCpuScale={() => setCpuScale((scale) => (scale === "core" ? "machine" : "core"))}
                flashEnabled={flashEnabled}
                onToggleFlash={() => setFlashEnabled((enabled) => !enabled)}
                measuring={snapshot?.measuring ?? false}
                pollPaused={pollPaused}
                elevated={elevated}
                onToggleElevated={() => setElevated((on) => !on)}
                intervalMs={intervalMs}
                onIntervalChange={setIntervalMs}
                onRefresh={() => setRefreshKey((key) => key + 1)}
                maximized={maximized}
                onToggleMaximized={onToggleMaximized}
                onClose={onClose}
            />

            {listError && <ErrorBanner message={listError} />}
            {actionError && <ErrorBanner message={actionError} onDismiss={() => setActionError(null)} />}

            {snapshot && snapshot.warnings.length > 0 && (
                <div className="shrink-0 space-y-0.5 border-b border-border px-2 py-1">
                    {snapshot.warnings.map((warning) => (
                        <p key={warning} className="flex items-start gap-1.5 text-[11px] text-warn">
                            <AlertTriangle className="mt-0.5 size-3 shrink-0" />
                            <span>{warning}</span>
                        </p>
                    ))}
                </div>
            )}

            {!snapshot && !listError && <p className="p-2 text-xs text-muted-foreground">Reading the host…</p>}

            {snapshot && (
                <>
                    <div className={cn("shrink-0 overflow-y-auto", maximized ? "max-h-72" : "max-h-52")}>
                        <MonitorStats
                            snapshot={snapshot}
                            history={history}
                            modules={modules}
                            modulesLoading={modulesLoading}
                            modulesError={modulesError}
                            onReadModules={loadModules}
                        />
                    </div>
                    <div className="min-h-0 flex-1">
                        {tab === "connections" ? (
                            <ConnectionsTable
                                connections={snapshot.connections}
                                unattributed={snapshot.unattributed_connections}
                                elevated={elevated}
                                measuring={snapshot.measuring}
                            />
                        ) : tab === "processes" ? (
                            <ProcessTable
                                rows={visible}
                                total={snapshot.process_count}
                                shown={visible.length}
                                sampledAt={snapshot.sampled_at}
                                cores={snapshot.host.cores}
                                cpuScale={cpuScale}
                                sortColumn={sortColumn}
                                sortDirection={sortDirection}
                                onSort={handleSort}
                                flashPids={flashPids}
                                onSignal={(process, signal) => setKillTarget({ process, signal })}
                                onCopy={(text) => void copyToClipboard(text)}
                            />
                        ) : (
                            <PortsTable sockets={ports} loading={ports === null && !portsError} error={portsError} />
                        )}
                    </div>
                </>
            )}

            <ConfirmDialog
                open={killTarget !== null}
                onOpenChange={(open) => !open && setKillTarget(null)}
                title={killTarget ? `${SIGNAL_LABEL[killTarget.signal]} ${killTarget.process.name}?` : ""}
                description={
                    killTarget && (
                        <>
                            PID {killTarget.process.pid} owned by {killTarget.process.user || "an unknown user"}.
                            {killTarget.signal === "kill"
                                ? " SIGKILL cannot be caught, so the process gets no chance to save anything or clean up."
                                : " The process is asked to stop and may refuse."}{" "}
                            If it is not yours, this is retried with sudo.
                        </>
                    )
                }
                confirmLabel={killTarget ? SIGNAL_LABEL[killTarget.signal] : "Confirm"}
                pendingLabel="Signalling…"
                destructive
                onConfirm={signalTarget}
            />
        </div>
    );
}
