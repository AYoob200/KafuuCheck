import { escHtml } from '../../core/dom.js';
import { closeModal, openModal } from '../modal/slice.js';
import { clearAuth, setAuth } from './slice.js';

export function mountAuthFeature(store) {
  const btn = document.getElementById('btn-authorize');

  store.subscribeSelector(
    (s) => s.auth.type,
    (authType) => {
      btn.textContent = authType === 'none' ? 'Authorize 🔒' : 'Authorized 🔒';
    },
    { immediate: true },
  );

  btn.addEventListener('click', () => {
    const a = store.getState().auth;
    store.dispatch(
      openModal({
        title: 'Authorize Requests',
        contentHtml: `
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
        `,
        onMount: (bodyEl) => {
          const typeSelect = bodyEl.querySelector('#auth-type');
          const box = bodyEl.querySelector('#auth-fields');

          const renderFields = () => {
            const t = typeSelect.value;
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
          typeSelect.addEventListener('change', renderFields);

          bodyEl.querySelector('#auth-save').addEventListener('click', () => {
            const t = typeSelect.value;
            if (t === 'bearer') {
              store.dispatch(setAuth({ type: 'bearer', token: bodyEl.querySelector('#auth-token').value }));
            } else if (t === 'apiKey') {
              store.dispatch(
                setAuth({
                  type: 'apiKey',
                  name: bodyEl.querySelector('#auth-key-name').value,
                  value: bodyEl.querySelector('#auth-key-val').value,
                  inQuery: false,
                }),
              );
            } else if (t === 'basic') {
              store.dispatch(
                setAuth({
                  type: 'basic',
                  username: bodyEl.querySelector('#auth-user').value,
                  password: bodyEl.querySelector('#auth-pass').value,
                }),
              );
            } else {
              store.dispatch(clearAuth());
            }
            store.dispatch(closeModal());
          });

          bodyEl.querySelector('#auth-clear').addEventListener('click', () => {
            store.dispatch(clearAuth());
            store.dispatch(closeModal());
          });
        },
      }),
    );
  });
}
