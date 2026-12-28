import type { CliLink, DoctorReport } from './bridge';
import type { EngineUpdateView, Snapshot } from './types';
import { classifyFailure, needsModelSetup, type FailureKind, type RequestObservation } from './setupState';

function terminalState(link: CliLink | null) {
  if (!link) return 'unknown';
  if (link.linked) {
    if (link.other) return 'shadowed';
    if (link.onPath) return 'ready';
    return link.shell?.present ? 'new-terminal' : 'off-path';
  }
  if (link.managed) return 'outdated';
  if (link.blocked) return 'blocked';
  return link.other ? 'separate' : 'optional';
}

/** Clipboard boundary: only fixed status codes and counts. Never serialize a bridge object,
 * even for typed enums (an older or custom engine can return unexpected strings). */
export function healthDiagnostics(input: {
  session: Snapshot | null; engine: EngineUpdateView | null; link: CliLink | null;
  report: DoctorReport | null; terminalFailed: boolean; doctorFailed: boolean;
  lastRequest?: RequestObservation | null;
}) {
  const { session, engine, link, report, terminalFailed, doctorFailed, lastRequest } = input;
  const connection = session?.workspace ? session.connection.state : 'no-project';
  const capabilities = !doctorFailed && report ? report.capabilities : null;
  const localFailure = session?.localLoadFailure;
  const matchingLocalFailure = localFailure && session?.model
    && localFailure.sessionId === session.sessionId
    && localFailure.provider === session.model.provider
    && localFailure.modelId === session.model.modelId;
  const failureKind: FailureKind | 'none' = matchingLocalFailure
    ? classifyFailure(localFailure.error, true).kind
    : 'none';
  const requestStatus = lastRequest && session?.model
    && lastRequest.provider === session.model.provider
    && lastRequest.model === session.model.modelId
    ? (lastRequest.succeeded ? 'succeeded' : 'failed')
    : 'none';
  return {
    engineCheck: engine && ['checked', 'missing', 'unsupported', 'unlaunchable', 'failed'].includes(engine.state)
      ? engine.state : 'unknown',
    session: ['no-project', 'live', 'failed', 'ended', 'starting'].includes(connection) ? connection : 'unknown',
    model: session && connection === 'live' && !session.historyLoading
      ? needsModelSetup(true, session.model, session.models) ? 'review-setup' : 'selected'
      : 'unknown',
    lastRequest: requestStatus,
    failureKind,
    terminal: terminalFailed ? 'check-failed' : terminalState(link),
    capabilities: capabilities ? {
      total: capabilities.length,
      installed: capabilities.filter(c => c.installed).length,
      manual: capabilities.filter(c => !c.installed && c.supported !== false && c.setupBlocker).length,
      unavailable: capabilities.filter(c => !c.installed && c.supported === false).length,
    } : doctorFailed ? 'check-failed' : 'unknown',
  };
}
