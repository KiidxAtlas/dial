import type { Layout } from './ui';

// Presets change visibility only. ui's layout preference already remembers those flags;
// neither a saved preset name nor a restore should override a newer panel selection.
type Panels = Pick<Layout, 'sidebarOpen' | 'inspectorOpen'>;
type WorkspaceView = Panels & { inspectorParked: boolean };

export const layouts = {
  Chat: { sidebarOpen: true, inspectorOpen: false },
  Development: { sidebarOpen: true, inspectorOpen: true },
  Focus: { sidebarOpen: false, inspectorOpen: false },
};

export function layoutName(view: Panels & { inspectorParked?: boolean }) {
  return view.inspectorOpen || view.inspectorParked ? 'Development' : view.sidebarOpen ? 'Chat' : 'Focus';
}

/** A parked inspector still intends to open when work starts. An explicit choice cancels
 * that pending reveal; restoring Development shows the inspector immediately. */
export function switchLayout(view: WorkspaceView, next: Panels): Panels {
  const previous = { sidebarOpen: view.sidebarOpen, inspectorOpen: view.inspectorOpen || view.inspectorParked };
  view.inspectorParked = false;
  view.sidebarOpen = next.sidebarOpen;
  view.inspectorOpen = next.inspectorOpen;
  return previous;
}
