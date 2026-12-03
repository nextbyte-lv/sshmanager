import { Maximize2, Minimize2, RefreshCw, Shield, Sparkles, X } from "lucide-react";

import type { CpuScale } from "@/components/monitor/ProcessTable";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";

export type MonitorTab = "processes" | "connections" | "ports";

const TABS: { tab: MonitorTab; label: string }[] = [
    { tab: "processes", label: "Processes" },
    { tab: "connections", label: "Connections" },
    { tab: "ports", label: "Ports" },
];

const INTERVALS = [
    { value: "1000", label: "1s" },
    { value: "2000", label: "2s" },
    { value: "5000", label: "5s" },
    { value: "0", label: "Paused" },
];

interface MonitorToolbarProps {
    tab: MonitorTab;
    onTabChange: (tab: MonitorTab) => void;
    /** Shown beside the Connections tab once there are any. */
    connectionCount: number;

    // Process tab only.
    filter: string;
    onFilterChange: (filter: string) => void;
    cpuScale: CpuScale;
    onToggleCpuScale: () => void;
    flashEnabled: boolean;
    onToggleFlash: () => void;

    // Sampling state.
    measuring: boolean;
    pollPaused: boolean;
    elevated: boolean;
    onToggleElevated: () => void;
    intervalMs: number;
    onIntervalChange: (ms: number) => void;
    onRefresh: () => void;

    // The dock itself.
    maximized: boolean;
    onToggleMaximized: () => void;
    onClose: () => void;
}

export function MonitorToolbar({
    tab,
    onTabChange,
    connectionCount,
    filter,
    onFilterChange,
    cpuScale,
    onToggleCpuScale,
    flashEnabled,
    onToggleFlash,
    measuring,
    pollPaused,
    elevated,
    onToggleElevated,
    intervalMs,
    onIntervalChange,
    onRefresh,
    maximized,
    onToggleMaximized,
    onClose,
}: MonitorToolbarProps) {
    const processes = tab === "processes";

    return (
        <div className="flex shrink-0 flex-wrap items-center gap-1 border-b border-border p-1.5">
            {TABS.map(({ tab: value, label }) => (
                <Button
                    key={value}
                    size="xs"
                    variant={tab === value ? "secondary" : "ghost"}
                    onClick={() => onTabChange(value)}
                >
                    {label}
                    {value === "connections" && connectionCount > 0 && (
                        <span className="ml-1 text-muted-foreground">{connectionCount}</span>
                    )}
                </Button>
            ))}

            {processes && (
                <Input
                    value={filter}
                    onChange={(e) => onFilterChange(e.target.value)}
                    placeholder="Filter by name, user or PID"
                    className="h-6 w-52 text-xs"
                />
            )}

            <div className="ml-auto flex items-center gap-1">
                {measuring && <span className="text-[10px] text-muted-foreground">measuring…</span>}
                {pollPaused && (
                    <span
                        className="text-[10px] text-muted-foreground"
                        title="This tab is in the background, so sampling is paused"
                    >
                        paused
                    </span>
                )}

                {processes && (
                    <Button
                        size="xs"
                        variant="ghost"
                        title={
                            cpuScale === "core"
                                ? "CPU is shown per core, as htop does: 100% is one core saturated. Click for the whole-machine scale."
                                : "CPU is shown across the whole machine, as Windows Task Manager does. Click for the per-core scale."
                        }
                        onClick={onToggleCpuScale}
                    >
                        {cpuScale === "core" ? "per core" : "per machine"}
                    </Button>
                )}

                {processes && (
                    <Button
                        size="icon-xs"
                        variant={flashEnabled ? "secondary" : "ghost"}
                        title="Flash rows that moved or appeared since the last refresh"
                        onClick={onToggleFlash}
                    >
                        <Sparkles />
                    </Button>
                )}

                <Button
                    size="icon-xs"
                    variant={elevated ? "secondary" : "ghost"}
                    title={
                        elevated
                            ? "Naming other users' processes through sudo. Click to stop."
                            : "Name the processes behind other users' connections, and read their executable paths. Needs sudo, and runs one extra command per refresh while it is on."
                    }
                    onClick={onToggleElevated}
                >
                    <Shield />
                </Button>

                <Select value={String(intervalMs)} onValueChange={(value) => onIntervalChange(Number(value))}>
                    <SelectTrigger className="h-6 w-24 text-xs">
                        <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                        {INTERVALS.map((option) => (
                            <SelectItem key={option.value} value={option.value}>
                                {option.label}
                            </SelectItem>
                        ))}
                    </SelectContent>
                </Select>

                <Button size="icon-xs" variant="ghost" title="Refresh now" onClick={onRefresh}>
                    <RefreshCw />
                </Button>
                <Button
                    size="icon-xs"
                    variant="ghost"
                    title={maximized ? "Restore the terminal" : "Fill the pane"}
                    onClick={onToggleMaximized}
                >
                    {maximized ? <Minimize2 /> : <Maximize2 />}
                </Button>
                <Button size="icon-xs" variant="ghost" title="Close the monitor" onClick={onClose}>
                    <X />
                </Button>
            </div>
        </div>
    );
}
