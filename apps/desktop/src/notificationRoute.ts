interface Destination { workspaceRoot: string; sessionId: string }

/** Don't race project switches, or lose the latest notification click during a slow resume. */
export function notificationRoute(open: (destination: Destination) => Promise<void>) {
  let active: Destination | null = null;
  let pending: Destination | null = null;
  return async (destination: Destination) => {
    if (active) {
      pending = active.workspaceRoot === destination.workspaceRoot && active.sessionId === destination.sessionId
        ? null : destination;
      return;
    }
    active = destination;
    try {
      while (active) {
        await open(active);
        active = pending;
        pending = null;
      }
    } finally {
      active = pending = null;
    }
  };
}
