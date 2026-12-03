import { useEffect, useMemo, useState } from "react";

import { sftpOwnerNames } from "@/lib/tauri";
import type { OwnerNames } from "@/types/sftp";

/**
 * The host's users and groups, fetched once per session rather than per listing:
 * the account database barely changes and each lookup is an exec channel. The
 * backend never rejects this, so a host that won't name its accounts just keeps
 * showing numeric ids.
 */
export function useOwnerNames(sessionId: string) {
  const [owners, setOwners] = useState<OwnerNames | null>(null);

  useEffect(() => {
    setOwners(null);
    sftpOwnerNames(sessionId)
      .then(setOwners)
      .catch(() => {});
  }, [sessionId]);

  const users = useMemo(() => new Map(owners?.users.map((user) => [user.id, user.name])), [owners]);
  const groups = useMemo(() => new Map(owners?.groups.map((group) => [group.id, group.name])), [owners]);

  return {
    owners,
    /** The name for a uid, or the bare number when the host didn't name it. */
    userName: (id: number) => users.get(id) ?? String(id),
    groupName: (id: number) => groups.get(id) ?? String(id),
  };
}
