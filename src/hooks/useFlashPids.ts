import { useEffect, useRef, useState } from "react";

import { movedPids } from "@/lib/monitor";

const NO_FLASH: ReadonlySet<number> = new Set<number>();

/**
 * The pids whose row moved or appeared since the previous render of the table,
 * lit for one paint and then cleared so the row's colour transition fades them.
 *
 * `orderKey` names the sort and filter: when it changes, everything reorders at
 * once and flashing the whole table says nothing, so that tick is skipped.
 */
export function useFlashPids(pids: number[], orderKey: string, enabled: boolean): ReadonlySet<number> {
  const [flashPids, setFlashPids] = useState<ReadonlySet<number>>(NO_FLASH);
  const orderRef = useRef<{ key: string; pids: number[] }>({ key: "", pids: [] });

  useEffect(() => {
    const previous = orderRef.current;
    orderRef.current = { key: orderKey, pids };

    if (!enabled || previous.key !== orderKey || previous.pids.length === 0) {
      setFlashPids((current) => (current.size === 0 ? current : NO_FLASH));
      return;
    }

    const moved = movedPids(previous.pids, pids);
    setFlashPids((current) => (moved.size === 0 && current.size === 0 ? current : moved));
    if (moved.size === 0) return;

    // Cleared a beat later, so the browser paints the flash before the row's
    // colour transition fades it out. Doing both in one paint shows nothing.
    const handle = window.setTimeout(
      () => setFlashPids((current) => (current.size === 0 ? current : NO_FLASH)),
      90,
    );
    return () => window.clearTimeout(handle);
  }, [pids, orderKey, enabled]);

  return flashPids;
}
