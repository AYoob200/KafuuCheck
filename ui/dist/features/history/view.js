import { escHtml } from '../../core/dom.js';

export function mountHistoryFeature(store) {
  const countEl = document.getElementById('history-count');
  const container = document.getElementById('tab-history');

  store.subscribeSelector(
    (s) => s.history.items,
    (items) => {
      countEl.textContent = String(items.length);
      if (!items.length) {
        container.innerHTML = '<p class="muted">No requests executed in this session yet.</p>';
        return;
      }
      container.innerHTML = items
        .map(
          (h) => `
          <div class="card row-between">
            <div>
              <span class="method-badge m-${escHtml(h.requestEcho.method)}">${escHtml(h.requestEcho.method)}</span>
              <code>${escHtml(h.requestEcho.finalUrl)}</code>
            </div>
            <div class="row-gap">
              <span class="badge ${h.statusCode < 400 ? 'badge-ok' : 'badge-warn'}">${h.statusCode}</span>
              <span class="badge">${h.durationMs.toFixed(1)} ms</span>
            </div>
          </div>
        `,
        )
        .join('');
    },
    { immediate: true },
  );
}
