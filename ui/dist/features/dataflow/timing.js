import { formatMs } from '../../core/dom.js';

export const ROLE_META = {
  entry: { label: 'Entry', color: '#38bdf8' },
  handler: { label: 'Handler', color: '#a855f7' },
  service: { label: 'Service', color: '#22c55e' },
  dataAccess: { label: 'Data Access', color: '#f59e0b' },
  middleware: { label: 'Middleware', color: '#f472b6' },
  utility: { label: 'Utility', color: '#94a3b8' },
  external: { label: 'External', color: '#64748b' },
};

export const STATUS_META = {
  executedExact: { label: 'Executed', color: '#22c55e' },
  reachedProjected: { label: 'Reached', color: '#38bdf8' },
  failedHere: { label: 'Failed here', color: '#ef4444' },
  blockedAtGuard: { label: 'Blocked at guard', color: '#ef4444' },
  notReached: { label: 'Not reached', color: '#64748b' },
};

export function roleMeta(role) {
  return ROLE_META[role] || { label: role || 'node', color: '#94a3b8' };
}

export function pctColor(pct) {
  if (typeof pct !== 'number' || !Number.isFinite(pct)) return '#22c55e';
  if (pct >= 70) return '#ef4444';
  if (pct >= 30) return '#f59e0b';
  return '#22c55e';
}

export function traceModeMeta(trace) {
  const mode = trace && trace.traceMode ? trace.traceMode : 'projected';
  switch (mode) {
    case 'exactTelemetry':
      return {
        label: 'Exact Telemetry (OTLP)',
        badgeClass: 'badge-ok',
        title: 'Exact per-function execution path and timings received via OTLP/telemetry spans.',
      };
    case 'serverTiming':
      return {
        label: 'Server-Timing',
        badgeClass: 'badge-v2',
        title: 'Per-function timings parsed from HTTP Server-Timing response header.',
      };
    default:
      return {
        label: 'Projected Path',
        badgeClass: '',
        title: 'Zero-injection projected execution path & branch pruning. Click "Exact Timing Setup" to enable per-function ms.',
      };
  }
}

export function nodeTiming(node, step, exec, entryId) {
  if (!exec) {
    return {
      text: '⏱ —',
      color: '#64748b',
      pct: null,
      exact: false,
      title: 'Run the request in "Try It Out" to measure response time',
    };
  }

  if (step && typeof step.inclusiveDurationMs === 'number' && Number.isFinite(step.inclusiveDurationMs)) {
    const inc = formatMs(step.inclusiveDurationMs);
    const pct =
      typeof step.pctOfTotal === 'number' && Number.isFinite(step.pctOfTotal)
        ? Math.max(0, Math.min(100, step.pctOfTotal))
        : null;
    const pctStr = pct !== null ? ` (${Math.round(pct)}%)` : '';
    const isErr = step.status === 'failedHere' || step.status === 'blockedAtGuard';
    const color = isErr ? '#ef4444' : pctColor(pct);
    const selfPart =
      typeof step.selfDurationMs === 'number' ? ` · self ${formatMs(step.selfDurationMs)}` : '';
    return {
      text: `${isErr ? '✕' : '⏱'} ${inc}${pctStr}`,
      color,
      pct,
      exact: true,
      title: `Exact ${step.timingSource || 'telemetry'} timing: inclusive ${inc}${selfPart}${pctStr}`,
    };
  }

  const total = formatMs(exec.durationMs);
  if (step && (step.status === 'failedHere' || step.status === 'blockedAtGuard')) {
    return {
      text: `✕ ${total}`,
      color: '#ef4444',
      pct: null,
      exact: false,
      title: `Request failed here after ${total} (HTTP ${exec.statusCode})`,
    };
  }
  if (step && step.status === 'notReached') {
    return {
      text: '⏱ skipped',
      color: '#64748b',
      pct: null,
      exact: false,
      title: 'Not reached in the last request',
    };
  }
  if (node.id === entryId) {
    return {
      text: `⏱ ${total}`,
      color: '#38bdf8',
      pct: 100,
      exact: false,
      title: `Total response time of the last request: ${total}`,
    };
  }
  return {
    text: `⏱ ≤ ${total}`,
    color: '#22c55e',
    pct: null,
    exact: false,
    title: `Executed within the last request (total ${total}). Enable OTLP or Server-Timing for exact per-function duration.`,
  };
}
