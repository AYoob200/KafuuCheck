window.KafuuState = {
  endpoints: [],
  schemas: [],
  selectedEndpointId: null,
  currentSpec: null,
  currentFlowMap: null,
  lastExecution: null,
  auth: { type: 'none' },
  shareStatus: { active: false },
  rpcId: 1,
};

async function rpcCall(method, params = {}) {
  const id = window.KafuuState.rpcId++;
  const resp = await fetch('/rpc', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ jsonrpc: '2.0', id, method, params }),
  });
  const data = await resp.json();
  if (data.error) {
    throw new Error(`${data.error.message} (code ${data.error.code})`);
  }
  return data.result;
}
window.rpcCall = rpcCall;

function escHtml(str) {
  return String(str ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}
window.escHtml = escHtml;

async function initStudio() {
  try {
    const [ping, endpoints, shareStatus] = await Promise.all([
      rpcCall('engine/ping', {}).catch(() => null),
      rpcCall('map/listEndpoints', {}),
      rpcCall('share/status', {}).catch(() => ({ active: false })),
    ]);
    if (ping && ping.version) {
      const badge = document.getElementById('studio-version-badge');
      if (badge) badge.textContent = `v${ping.version} Studio`;
    }
    window.KafuuState.endpoints = endpoints || [];
    window.KafuuState.shareStatus = shareStatus || { active: false };
    syncShareUi();
    document.getElementById('workspace-info').textContent =
      `${window.KafuuState.endpoints.length} endpoints indexed`;
    renderSidebar();
  } catch (err) {
    document.getElementById('workspace-info').textContent = `Not indexed: ${err.message}`;
  }
}

function syncShareUi() {
  const st = window.KafuuState.shareStatus || { active: false };
  const dot = document.getElementById('share-dot');
  const banner = document.getElementById('share-live-banner');
  const urlEl = document.getElementById('share-banner-url');
  const metaEl = document.getElementById('share-banner-meta');
  if (!dot || !banner) return;

  dot.classList.toggle('hidden', !st.active);
  banner.classList.toggle('hidden', !st.active);
  if (st.active) {
    urlEl.textContent = st.publicUrl || '';
    const flags = [];
    if (st.authEnabled) flags.push('Token Auth');
    if (st.readOnly) flags.push('Read-Only');
    metaEl.textContent = flags.length ? `(${flags.join(' | ')})` : '(Open Access)';
  }
}

async function copyText(text, btn) {
  try {
    await navigator.clipboard.writeText(text);
    if (btn) {
      const prev = btn.textContent;
      btn.textContent = 'Copied!';
      setTimeout(() => { btn.textContent = prev; }, 1400);
    }
  } catch (_) {}
}

function openShareModal() {
  const st = window.KafuuState.shareStatus || { active: false };
  if (st.active) {
    const canStop = Boolean(st.shareUrlWithToken) || !st.authEnabled;
    const tokenRow = st.shareUrlWithToken
      ? `<label class="muted">One-Click Share Link (includes access token)</label>
         <div class="share-url-box">
           <input id="share-token-url" class="input" type="text" readonly value="${escHtml(st.shareUrlWithToken)}" />
           <button id="btn-copy-token-url" class="btn btn-sm" type="button">Copy Link</button>
         </div>`
      : '';
    openModal('Live Team Sharing (Cloudflare Quick Tunnel)', `
      <div class="share-warning-box">
        &#x26A0; Your local session is temporarily reachable online via Cloudflare Quick Tunnel until stopped.
      </div>
      <div class="card">
        <div class="row-between" style="margin-bottom:8px;">
          <strong>Public URL</strong>
          <span class="badge badge-ok">${escHtml(st.target || 'studio')} &bull; ${st.authEnabled ? 'Token Protected' : 'No Auth'} &bull; ${st.readOnly ? 'Read-Only' : 'Interactive'}</span>
        </div>
        <div class="share-url-box">
          <input id="share-public-url" class="input" type="text" readonly value="${escHtml(st.publicUrl || '')}" />
          <button id="btn-copy-public-url" class="btn btn-sm btn-secondary" type="button">Copy URL</button>
        </div>
        ${tokenRow}
        ${canStop ? `<div style="margin-top:14px;"><button id="btn-stop-share" class="btn btn-danger" type="button">Stop Tunnel</button></div>` : '<p class="muted" style="margin-top:10px;">Only the local host can stop this tunnel.</p>'}
        <div id="share-error-box" class="share-error-box hidden"></div>
      </div>
    `);
    document.getElementById('btn-copy-public-url').addEventListener('click', (e) => {
      copyText(st.publicUrl || '', e.target);
    });
    const tokBtn = document.getElementById('btn-copy-token-url');
    if (tokBtn) {
      tokBtn.addEventListener('click', (e) => copyText(st.shareUrlWithToken || '', e.target));
    }
    const stopBtn = document.getElementById('btn-stop-share');
    if (stopBtn) {
      stopBtn.addEventListener('click', async () => {
        stopBtn.disabled = true;
        stopBtn.textContent = 'Stopping...';
        try {
          await rpcCall('share/stop', {});
          window.KafuuState.shareStatus = { active: false };
          syncShareUi();
          closeModal();
        } catch (err) {
          const box = document.getElementById('share-error-box');
          box.textContent = err.message;
          box.classList.remove('hidden');
          stopBtn.disabled = false;
          stopBtn.textContent = 'Stop Tunnel';
        }
      });
    }
    return;
  }

  openModal('Share Session via Cloudflare Quick Tunnel', `
    <div class="share-warning-box">
      &#x26A0; Starting a Quick Tunnel exposes your local KafuuCheck session (and server-side API calls) over a temporary <code>*.trycloudflare.com</code> HTTPS URL.
    </div>
    <div class="card">
      <label class="muted">Tunnel Target</label>
      <select id="share-target-select" class="input" style="margin-bottom:10px;">
        <option value="studio" selected>KafuuCheck Studio (UI + API Proxy — Recommended)</option>
        <option value="api">Target Local API Directly (server.base_url)</option>
      </select>
      <label class="checkbox-row">
        <input id="share-require-token" type="checkbox" checked />
        <span>Require temporary access token / PIN (Recommended)</span>
      </label>
      <label class="checkbox-row">
        <input id="share-read-only" type="checkbox" />
        <span>Read-only mode (hide source snippets &amp; block mutating HTTP requests)</span>
      </label>
      <div style="margin-top:14px;">
        <button id="btn-start-share" class="btn btn-share" type="button">Start Cloudflare Quick Tunnel</button>
      </div>
      <div id="share-error-box" class="share-error-box hidden"></div>
    </div>
  `);

  document.getElementById('btn-start-share').addEventListener('click', async () => {
    const startBtn = document.getElementById('btn-start-share');
    const errBox = document.getElementById('share-error-box');
    errBox.classList.add('hidden');
    startBtn.disabled = true;
    startBtn.textContent = 'Starting tunnel...';
    try {
      const status = await rpcCall('share/start', {
        target: document.getElementById('share-target-select').value,
        requireToken: document.getElementById('share-require-token').checked,
        readOnly: document.getElementById('share-read-only').checked,
      });
      window.KafuuState.shareStatus = status;
      syncShareUi();
      openShareModal();
    } catch (err) {
      errBox.textContent = err.message;
      errBox.classList.remove('hidden');
      startBtn.disabled = false;
      startBtn.textContent = 'Start Cloudflare Quick Tunnel';
    }
  });
}

function renderSidebar() {
  const listEl = document.getElementById('endpoint-list');
  const query = document.getElementById('endpoint-search').value.trim().toLowerCase();
  const methodFilter = document.getElementById('method-filter').value;

  const filtered = window.KafuuState.endpoints.filter((ep) => {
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
      const active = ep.endpointId === window.KafuuState.selectedEndpointId ? 'active' : '';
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
    el.addEventListener('click', () => selectEndpoint(el.dataset.eid));
  });
}

async function selectEndpoint(endpointId) {
  window.KafuuState.selectedEndpointId = endpointId;
  renderSidebar();
  document.getElementById('empty-state').classList.add('hidden');
  document.getElementById('endpoint-detail').classList.remove('hidden');

  const [spec, flowMap] = await Promise.all([
    rpcCall('api/getEndpointSpec', { endpointId }),
    rpcCall('flow/getDataFlow', { endpointId }),
  ]);
  window.KafuuState.currentSpec = spec;
  window.KafuuState.currentFlowMap = flowMap;

  const ep = spec.endpoint;
  const mb = document.getElementById('ep-method-badge');
  mb.textContent = ep.httpMethod;
  mb.className = `method-badge m-${ep.httpMethod}`;
  document.getElementById('ep-route').textContent = ep.routeTemplate;
  document.getElementById('ep-summary').textContent = ep.summary || '';
  document.getElementById('ep-source-loc').textContent = `${ep.filePath}:${ep.line} (${ep.framework})`;
  document.getElementById('ep-auth-badge').classList.toggle('hidden', !ep.requiresAuth);
  document.getElementById('ep-deprecated-badge').classList.toggle('hidden', !ep.deprecated);

  if (window.renderConsoleTab) window.renderConsoleTab(spec);
  if (window.renderDataFlowTab) window.renderDataFlowTab(flowMap, window.KafuuState.lastExecution);
  refreshHistory();
}
window.selectEndpoint = selectEndpoint;

async function refreshHistory() {
  try {
    const items = await rpcCall('http/history', {});
    document.getElementById('history-count').textContent = String(items.length);
    if (window.renderHistoryTab) window.renderHistoryTab(items);
  } catch (_) {}
}
window.refreshHistory = refreshHistory;

function openModal(title, html) {
  document.getElementById('modal-title').textContent = title;
  document.getElementById('modal-body').innerHTML = html;
  document.getElementById('modal-backdrop').classList.remove('hidden');
}
window.openModal = openModal;

function closeModal() {
  document.getElementById('modal-backdrop').classList.add('hidden');
}

document.addEventListener('DOMContentLoaded', () => {
  document.getElementById('endpoint-search').addEventListener('input', renderSidebar);
  document.getElementById('method-filter').addEventListener('change', renderSidebar);
  document.getElementById('modal-close').addEventListener('click', closeModal);

  document.querySelectorAll('.tab-btn').forEach((btn) => {
    btn.addEventListener('click', () => {
      document.querySelectorAll('.tab-btn').forEach((b) => b.classList.remove('active'));
      document.querySelectorAll('.tab-panel').forEach((p) => p.classList.remove('active'));
      btn.classList.add('active');
      document.getElementById(`tab-${btn.dataset.tab}`).classList.add('active');
    });
  });

  document.getElementById('btn-authorize').addEventListener('click', () => {
    const a = window.KafuuState.auth;
    openModal('Authorize Requests', `
      <div class="card">
        <label class="muted">Auth Type</label>
        <select id="auth-type" class="input">
          <option value="none" ${a.type === 'none' ? 'selected' : ''}>None</option>
          <option value="bearer" ${a.type === 'bearer' ? 'selected' : ''}>Bearer JWT</option>
          <option value="apiKey" ${a.type === 'apiKey' ? 'selected' : ''}>API Key</option>
          <option value="basic" ${a.type === 'basic' ? 'selected' : ''}>Basic Auth</option>
        </select>
        <div id="auth-fields" style="margin-top:10px;"></div>
        <div style="margin-top:12px;" class="row-gap">
          <button id="auth-save" class="btn" type="button">Apply</button>
          <button id="auth-clear" class="btn btn-secondary" type="button">Logout</button>
        </div>
      </div>
    `);
    const renderFields = () => {
      const t = document.getElementById('auth-type').value;
      const box = document.getElementById('auth-fields');
      if (t === 'bearer') {
        box.innerHTML = `<input id="auth-token" class="input" placeholder="Bearer JWT token" value="${escHtml(a.token || '')}" />`;
      } else if (t === 'apiKey') {
        box.innerHTML = `<input id="auth-key-name" class="input" placeholder="Header or Query name (e.g. X-API-Key)" value="${escHtml(a.name || 'X-API-Key')}" style="margin-bottom:6px;" />
          <input id="auth-key-val" class="input" placeholder="Key value" value="${escHtml(a.value || '')}" />`;
      } else if (t === 'basic') {
        box.innerHTML = `<input id="auth-user" class="input" placeholder="Username" value="${escHtml(a.username || '')}" style="margin-bottom:6px;" />
          <input id="auth-pass" class="input" type="password" placeholder="Password" value="${escHtml(a.password || '')}" />`;
      } else {
        box.innerHTML = '<p class="muted">No interactive auth override will be sent.</p>';
      }
    };
    renderFields();
    document.getElementById('auth-type').addEventListener('change', renderFields);
    document.getElementById('auth-save').addEventListener('click', () => {
      const t = document.getElementById('auth-type').value;
      if (t === 'bearer') window.KafuuState.auth = { type: 'bearer', token: document.getElementById('auth-token').value };
      else if (t === 'apiKey') window.KafuuState.auth = { type: 'apiKey', name: document.getElementById('auth-key-name').value, value: document.getElementById('auth-key-val').value, inQuery: false };
      else if (t === 'basic') window.KafuuState.auth = { type: 'basic', username: document.getElementById('auth-user').value, password: document.getElementById('auth-pass').value };
      else window.KafuuState.auth = { type: 'none' };
      document.getElementById('btn-authorize').textContent = t === 'none' ? 'Authorize 🔒' : 'Authorized 🔒';
      closeModal();
    });
    document.getElementById('auth-clear').addEventListener('click', () => {
      window.KafuuState.auth = { type: 'none' };
      document.getElementById('btn-authorize').textContent = 'Authorize 🔒';
      closeModal();
    });
  });

  document.getElementById('btn-schemas').addEventListener('click', async () => {
    const schemas = await rpcCall('api/listSchemas', {});
    const html = schemas.map((s) => `
      <div class="card">
        <div class="row-between"><strong>${escHtml(s.name)}</strong><span class="badge">${escHtml(s.kind)}</span></div>
        <div class="muted">${escHtml(s.filePath)}:${s.line}</div>
        <pre class="pre-code">${escHtml(JSON.stringify(s.fields.length ? s.fields : s.enumValues, null, 2))}</pre>
      </div>
    `).join('');
    openModal(`DTO & Enum Schemas (${schemas.length})`, html || '<p class="muted">No DTO schemas extracted.</p>');
  });

  document.getElementById('btn-export-openapi').addEventListener('click', async () => {
    const spec = await rpcCall('contract/exportOpenApi', {});
    const blob = new Blob([JSON.stringify(spec, null, 2)], { type: 'application/json' });
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = 'openapi.json';
    a.click();
  });

  document.getElementById('btn-share').addEventListener('click', openShareModal);
  document.getElementById('btn-banner-manage').addEventListener('click', openShareModal);
  document.getElementById('btn-banner-copy').addEventListener('click', (e) => {
    const st = window.KafuuState.shareStatus || {};
    copyText(st.shareUrlWithToken || st.publicUrl || '', e.target);
  });

  initStudio();
});
