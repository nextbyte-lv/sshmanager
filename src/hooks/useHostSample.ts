import { useCallback, useEffect, useState, type RefObject } from "react";

import { pushHistory } from "@/lib/monitor";
import { monitorSample } from "@/lib/tauri";
import type { Snapshot } from "@/types/monitor";

/** Samples kept behind each sparkline. At the 2s default, two minutes of history. */
const HISTORY_LENGTH = 60;

export interface StatHistory {
  cpu: number[];
  memory: number[];
  rx: number[];
  tx: number[];
}

const EMPTY_HISTORY: StatHistory = { cpu: [], memory: [], rx: [], tx: [] };

interface UseHostSampleOptions {
  sessionId: string;
  /** Milliseconds between samples; 0 pauses. */
  intervalMs: number;
  /** Re-runs the sampler (as an immediate sample) whenever it changes. */
  refreshKey: number;
  elevated: boolean;
  /** The panel element; a sample is skipped whenever it is not on screen. */
  panelRef: RefObject<HTMLElement | null>;
}

/**
 * Polls the host monitor for one session: the latest snapshot, a short history
 * of the headline figures for the sparklines, the poll's own error, and whether
 * sampling is paused because the panel is hidden.
 */
export function useHostSample({ sessionId, intervalMs, refreshKey, elevated, panelRef }: UseHostSampleOptions) {
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [history, setHistory] = useState<StatHistory>(EMPTY_HISTORY);
  const [error, setError] = useState<string | null>(null);
  const [paused, setPaused] = useState(false);

  const applySnapshot = useCallback((next: Snapshot) => {
    setSnapshot(next);
    setHistory((current) => ({
      // Rates are unknown on a first sample, not zero. Charting the zero would
      // draw a trough that never happened, so those series simply don't gain a
      // point until there is something real to plot.
      cpu: next.cpu ? pushHistory(current.cpu, next.cpu.busy, HISTORY_LENGTH) : current.cpu,
      memory: pushHistory(
        current.memory,
        next.memory.total_bytes ? (next.memory.used_bytes / next.memory.total_bytes) * 100 : 0,
        HISTORY_LENGTH,
      ),
      rx: next.measuring
        ? current.rx
        : pushHistory(
            current.rx,
            next.network.reduce((sum, nic) => sum + nic.rx_bytes_per_sec, 0),
            HISTORY_LENGTH,
          ),
      tx: next.measuring
        ? current.tx
        : pushHistory(
            current.tx,
            next.network.reduce((sum, nic) => sum + nic.tx_bytes_per_sec, 0),
            HISTORY_LENGTH,
          ),
    }));
  }, []);

  useEffect(() => {
    let cancelled = false;
    let timer: number | undefined;

    function schedule() {
      if (cancelled || intervalMs === 0) return;
      timer = window.setTimeout(() => void tick(), intervalMs);
    }

    async function tick() {
      // An inactive tab's panes are hidden with `display:none` and never
      // unmounted, so `offsetParent` is null exactly when this panel is
      // off-screen. Without this gate, every panel ever opened would keep
      // polling its host forever.
      if (panelRef.current && panelRef.current.offsetParent === null) {
        setPaused(true);
        schedule();
        return;
      }
      setPaused(false);
      try {
        const next = await monitorSample(sessionId, elevated);
        if (cancelled) return;
        applySnapshot(next);
        setError(null);
      } catch (err) {
        if (!cancelled) setError(String(err));
      }
      // Chained after the await rather than a bare `setInterval`: a slow host
      // slows the poll rate instead of queueing up samples behind itself.
      schedule();
    }

    void tick();
    return () => {
      cancelled = true;
      if (timer !== undefined) window.clearTimeout(timer);
    };
  }, [sessionId, intervalMs, refreshKey, elevated, applySnapshot, panelRef]);

  return { snapshot, history, error, paused };
}
