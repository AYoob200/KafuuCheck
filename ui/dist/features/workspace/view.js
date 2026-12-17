import { exportOpenApi } from './actions.js';
import { setActiveTab, setBaseUrl } from './slice.js';

export function mountWorkspaceFeature(store) {
  const versionBadge = document.getElementById('studio-version-badge');
  const statusEl = document.getElementById('workspace-info');
  const baseUrlInput = document.getElementById('base-url-input');
  const exportBtn = document.getElementById('btn-export-openapi');
  const tabBtns = document.querySelectorAll('.tab-btn');
  const tabPanels = document.querySelectorAll('.tab-panel');

  tabBtns.forEach((btn) => {
    btn.addEventListener('click', () => {
      store.dispatch(setActiveTab(btn.dataset.tab));
    });
  });

  baseUrlInput.addEventListener('input', (e) => {
    store.dispatch(setBaseUrl(e.target.value));
  });

  exportBtn.addEventListener('click', () => {
    store.dispatch(exportOpenApi());
  });

  store.subscribeSelector(
    (s) => s.workspace.version,
    (version) => {
      if (version && versionBadge) {
        versionBadge.textContent = `v${version} Studio`;
      }
    },
  );

  store.subscribeSelector(
    (s) => s.workspace.statusText,
    (text) => {
      statusEl.textContent = text;
    },
    { immediate: true },
  );

  store.subscribeSelector(
    (s) => s.workspace.activeTab,
    (activeTab) => {
      tabBtns.forEach((b) => b.classList.toggle('active', b.dataset.tab === activeTab));
      tabPanels.forEach((p) => p.classList.toggle('active', p.id === `tab-${activeTab}`));
    },
    { immediate: true },
  );
}
