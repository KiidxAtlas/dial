// Deterministic translation of tracked session state into a concise live or "while you were away" summary.
// Never fabricates percentages or ETAs, and never reports a disconnected session as still running.

export type ActivityState = 'needs-attention' | 'working' | 'paused' | 'failed' | 'completed' | 'idle';

export interface ActivityInput {
  connectionState: 'live' | 'starting' | 'ended' | 'failed' | 'preview';
  turnRunning: boolean;
  waitingForBackground?: boolean;
  approvals: number;
  hasQuestion: boolean;
  planCompleted: number;
  planTotal: number;
  toolRunning: number;
  toolSucceeded: number;
  toolFailed: number;
}

export interface ActivitySummary {
  state: ActivityState;
  headline: string;
  detail: string;
  needsAttention: boolean;
}

export function summarizeActivity(input: ActivityInput): ActivitySummary {
  const {
    connectionState,
    turnRunning,
    waitingForBackground = false,
    approvals,
    hasQuestion,
    planCompleted,
    planTotal,
    toolRunning,
    toolSucceeded,
    toolFailed,
  } = input;

  const stepText = planTotal > 0 ? `${planCompleted} of ${planTotal} steps complete` : '';
  const toolParts: string[] = [];
  if (toolSucceeded > 0) toolParts.push(`${toolSucceeded} succeeded`);
  if (toolFailed > 0) toolParts.push(`${toolFailed} failed`);
  if (connectionState === 'live' && toolRunning > 0) toolParts.push(`${toolRunning} running`);
  const detail = [stepText, toolParts.join(' · ')].filter(Boolean).join(' · ') || 'No recorded actions yet.';

  if (connectionState === 'failed' || connectionState === 'ended') {
    return {
      state: 'paused',
      headline: connectionState === 'failed' ? 'Engine stopped with an error' : 'Engine disconnected',
      detail,
      needsAttention: true,
    };
  }
  if (approvals > 0) {
    return {
      state: 'needs-attention',
      headline: `Waiting for ${approvals} approval${approvals === 1 ? '' : 's'}`,
      detail,
      needsAttention: true,
    };
  }
  if (hasQuestion) {
    return {
      state: 'needs-attention',
      headline: 'Waiting for your answer',
      detail,
      needsAttention: true,
    };
  }
  if (connectionState === 'live' && turnRunning) {
    return {
      state: 'working',
      headline: waitingForBackground ? 'Waiting for background work' : 'Working on your request',
      detail,
      needsAttention: false,
    };
  }
  if (toolFailed > 0 && (planTotal === 0 || planCompleted < planTotal)) {
    return {
      state: 'failed',
      headline: 'Finished with tool failures to review',
      detail,
      needsAttention: true,
    };
  }
  if ((planTotal > 0 && planCompleted === planTotal) || toolSucceeded > 0) {
    return {
      state: 'completed',
      headline: planTotal > 0 && planCompleted === planTotal ? 'All planned steps completed' : 'Recent work completed',
      detail,
      needsAttention: false,
    };
  }
  return {
    state: 'idle',
    headline: 'Ready',
    detail,
    needsAttention: false,
  };
}
