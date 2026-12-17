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
  reachedProjected: { label: 'Reached', color: '#22c55e' },
  failedHere: { label: 'Failed here', color: '#ef4444' },
  blockedAtGuard: { label: 'Blocked at guard', color: '#ef4444' },
  notReached: { label: 'Not reached', color: '#64748b' },
};

export function roleMeta(role) {
  return ROLE_META[role] || { label: role || 'node', color: '#94a3b8' };
}

export function nodeTiming(node, step, exec, entryId) {
  if (!exec) {
    return {
      text: '⏱ —',
      color: '#64748b',
      title: 'Run the request in "Try It Out" to measure response time',
    };
  }
  const total = formatMs(exec.durationMs);
  if (step && (step.status === 'failedHere' || step.status === 'blockedAtGuard')) {
    return {
      text: `✕ ${total}`,
      color: '#ef4444',
      title: `Request failed here after ${total} (HTTP ${exec.statusCode})`,
    };
  }
  if (step && step.status === 'notReached') {
    return {
      text: '⏱ skipped',
      color: '#64748b',
      title: 'Not reached in the last request',
    };
  }
  if (node.id === entryId) {
    return {
      text: `⏱ ${total}`,
      color: '#38bdf8',
      title: `Total response time of the last request: ${total}`,
    };
  }
  return {
    text: `⏱ ≤ ${total}`,
    color: '#22c55e',
    title: `Executed within the last request (total ${total}). Per-function timing is not instrumented, so this is an upper bound.`,
  };
}
