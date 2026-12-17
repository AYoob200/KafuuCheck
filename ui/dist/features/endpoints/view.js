import { escHtml } from '../../core/dom.js';
import { selectEndpoint } from './actions.js';
import { setMethodFilter, setSearchQuery } from './slice.js';

export function mountEndpointsFeature(store) {
  const searchInput = document.getElementById('endpoint-search');
  const methodSelect = document.getElementById('method-filter');
  const listEl = document.getElementById('endpoint-list');

  const emptyState = document.getElementById('empty-state');
  const detailEl = document.getElementById('endpoint-detail');
  const methodBadge = document.getElementById('ep-method-badge');
  const routeEl = document.getElementById('ep-route');
  const summaryEl = document.getElementById('ep-summary');
  const locEl = document.getElementById('ep-source-loc');
  const authBadge = document.getElementById('ep-auth-badge');
  const depBadge = document.getElementById('ep-deprecated-badge');

  searchInput.addEventListener('input', (e) => {
    store.dispatch(setSearchQuery(e.target.value));
  });

  methodSelect.addEventListener('change', (e) => {
    store.dispatch(setMethodFilter(e.target.value));
  });

  store.subscribeSelector(
    (s) => ({
      items: s.endpoints.items,
      searchQuery: s.endpoints.searchQuery,
      methodFilter: s.endpoints.methodFilter,
      selectedId: s.endpoints.selectedId,
    }),
    ({ items, searchQuery, methodFilter, selectedId }) => {
      const query = searchQuery.trim().toLowerCase();
      const filtered = items.filter((ep) => {
        if (methodFilter && ep.httpMethod !== methodFilter) return false;
        if (!query) return true;
        const hay = `${ep.httpMethod} ${ep.routeTemplate} ${ep.tag} ${ep.summary || ''}`.toLowerCase();
        return hay.includes(query);
      });

      const groups = new Map();
      for (const ep of filtered) {
        const tag = ep.tag || 'Default';
        if (!groups.has(tag)) groups.set(tag, []);
        groups.get(tag).push(ep);
      }

      let html = '';
      for (const [tag, eps] of groups.entries()) {
        html += `<div class="tag-group"><div class="tag-header"><span>${escHtml(tag)}</span><span class="badge">${eps.length}</span></div>`;
        for (const ep of eps) {
          const active = ep.endpointId === selectedId ? 'active' : '';
          const lock = ep.requiresAuth ? ' &#x1F512;' : '';
          html += `<div class="ep-item ${active}" data-eid="${escHtml(ep.endpointId)}">
            <span class="method-badge m-${escHtml(ep.httpMethod)}">${escHtml(ep.httpMethod)}</span>
            <span class="ep-item-route" title="${escHtml(ep.routeTemplate)}">${escHtml(ep.routeTemplate)}${lock}</span>
          </div>`;
        }
        html += '</div>';
      }
      listEl.innerHTML = html || '<p class="muted">No matching endpoints.</p>';

      listEl.querySelectorAll('.ep-item').forEach((el) => {
        el.addEventListener('click', () => store.dispatch(selectEndpoint(el.dataset.eid)));
      });
    },
    { immediate: true },
  );

  store.subscribeSelector(
    (s) => s.endpoints.currentSpec,
    (spec) => {
      if (!spec) {
        emptyState.classList.remove('hidden');
        detailEl.classList.add('hidden');
        return;
      }
      emptyState.classList.add('hidden');
      detailEl.classList.remove('hidden');

      const ep = spec.endpoint;
      methodBadge.textContent = ep.httpMethod;
      methodBadge.className = `method-badge m-${ep.httpMethod}`;
      routeEl.textContent = ep.routeTemplate;
      summaryEl.textContent = ep.summary || '';
      locEl.textContent = `${ep.filePath}:${ep.line} (${ep.framework})`;
      authBadge.classList.toggle('hidden', !ep.requiresAuth);
      depBadge.classList.toggle('hidden', !ep.deprecated);
    },
  );
}
