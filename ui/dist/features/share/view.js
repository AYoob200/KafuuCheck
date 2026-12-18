import { copyText, escHtml } from '../../core/dom.js';
import { closeModal, openModal } from '../modal/slice.js';
import { startShare, stopShare } from './actions.js';

export function mountShareFeature(store) {
  const shareBtn = document.getElementById('btn-share');
  const dot = document.getElementById('share-dot');
  const banner = document.getElementById('share-live-banner');
  const bannerUrl = document.getElementById('share-banner-url');
  const bannerMeta = document.getElementById('share-banner-meta');
  const bannerCopy = document.getElementById('btn-banner-copy');
  const bannerManage = document.getElementById('btn-banner-manage');

  store.subscribeSelector(
    (s) => s.share.status,
    (st) => {
      dot.classList.toggle('hidden', !st.active);
      banner.classList.toggle('hidden', !st.active);
      if (st.active) {
        bannerUrl.textContent = st.publicUrl || '';
        const flags = [];
        if (st.protocol) flags.push(st.protocol.toUpperCase());
        if (st.authEnabled) flags.push('Token Auth');
        if (st.readOnly) flags.push('Read-Only');
        if (st.lastError) flags.push('Connection Warning');
        bannerMeta.textContent = flags.length ? `(${flags.join(' | ')})` : '(Open Access)';
      }
    },
    { immediate: true },
  );

  function showShareModal() {
    const st = store.getState().share.status || { active: false };
    if (st.active) {
      const canStop = Boolean(st.shareUrlWithToken) || !st.authEnabled;
      const tokenRow = st.shareUrlWithToken
        ? `<label class="muted">One-Click Share Link (includes access token)</label>
           <div class="share-url-box">
             <input id="share-token-url" class="input" type="text" readonly value="${escHtml(st.shareUrlWithToken)}" />
             <button id="btn-copy-token-url" class="btn btn-sm" type="button">Copy Link</button>
           </div>`
        : '';

      const warningRow = st.lastError
        ? `<div class="share-error-box" style="margin-top:10px;">
             <strong>Tunnel warning:</strong> ${escHtml(st.lastError)}
           </div>`
        : '';

      store.dispatch(
        openModal({
          title: 'Live Team Sharing (Cloudflare Quick Tunnel)',
          contentHtml: `
            <div class="share-warning-box">
              &#x26A0; Your local session is temporarily reachable online via Cloudflare Quick Tunnel until stopped.
            </div>
            <div class="card">
              <div class="row-between" style="margin-bottom:8px;">
                <strong>Public URL</strong>
                <span class="badge badge-ok">${escHtml(st.target || 'studio')} &bull; ${escHtml(st.protocol || 'http2')} &bull; ${st.authEnabled ? 'Token Protected' : 'No Auth'} &bull; ${st.readOnly ? 'Read-Only' : 'Interactive'}</span>
              </div>
              <div class="share-url-box">
                <input id="share-public-url" class="input" type="text" readonly value="${escHtml(st.publicUrl || '')}" />
                <button id="btn-copy-public-url" class="btn btn-sm btn-secondary" type="button">Copy URL</button>
              </div>
              ${tokenRow}
              ${warningRow}
              ${
                canStop
                  ? '<div style="margin-top:14px;"><button id="btn-stop-share" class="btn btn-danger" type="button">Stop Tunnel</button></div>'
                  : '<p class="muted" style="margin-top:10px;">Only the local host can stop this tunnel.</p>'
              }
              <div id="share-error-box" class="share-error-box hidden"></div>
            </div>
          `,
          onMount: (bodyEl) => {
            bodyEl.querySelector('#btn-copy-public-url').addEventListener('click', (e) => {
              copyText(st.publicUrl || '', e.target);
            });
            const tokBtn = bodyEl.querySelector('#btn-copy-token-url');
            if (tokBtn) {
              tokBtn.addEventListener('click', (e) => copyText(st.shareUrlWithToken || '', e.target));
            }
            const stopBtn = bodyEl.querySelector('#btn-stop-share');
            if (stopBtn) {
              stopBtn.addEventListener('click', async () => {
                stopBtn.disabled = true;
                stopBtn.textContent = 'Stopping...';
                const ok = await store.dispatch(stopShare());
                if (ok) {
                  store.dispatch(closeModal());
                } else {
                  const errBox = bodyEl.querySelector('#share-error-box');
                  errBox.textContent = store.getState().share.error || 'Failed to stop tunnel';
                  errBox.classList.remove('hidden');
                  stopBtn.disabled = false;
                  stopBtn.textContent = 'Stop Tunnel';
                }
              });
            }
          },
        }),
      );
      return;
    }

    store.dispatch(
      openModal({
        title: 'Share Session via Cloudflare Quick Tunnel',
        contentHtml: `
          <div class="share-warning-box">
            &#x26A0; Starting a Quick Tunnel exposes your local KafuuCheck session (and server-side API calls) over a temporary <code>*.trycloudflare.com</code> HTTPS URL.
          </div>
          <div class="card">
            <label class="muted">Tunnel Target</label>
            <select id="share-target-select" class="input" style="margin-bottom:10px;">
              <option value="studio" selected>KafuuCheck Studio (UI + API Proxy — Recommended)</option>
              <option value="api">Target Local API Directly (server.base_url)</option>
            </select>
            <label class="muted">Transport Protocol</label>
            <select id="share-protocol-select" class="input" style="margin-bottom:10px;">
              <option value="http2" selected>HTTP/2 over TCP/443 (Recommended — firewall-friendly)</option>
              <option value="auto">Auto (QUIC with HTTP/2 fallback)</option>
              <option value="quic">QUIC over UDP/7844</option>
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
        `,
        onMount: (bodyEl) => {
          const startBtn = bodyEl.querySelector('#btn-start-share');
          const errBox = bodyEl.querySelector('#share-error-box');
          startBtn.addEventListener('click', async () => {
            errBox.classList.add('hidden');
            startBtn.disabled = true;
            startBtn.textContent = 'Starting tunnel...';
            const ok = await store.dispatch(
              startShare({
                target: bodyEl.querySelector('#share-target-select').value,
                protocol: bodyEl.querySelector('#share-protocol-select').value,
                requireToken: bodyEl.querySelector('#share-require-token').checked,
                readOnly: bodyEl.querySelector('#share-read-only').checked,
              }),
            );
            if (ok) {
              showShareModal();
            } else {
              errBox.textContent = store.getState().share.error || 'Failed to start tunnel';
              errBox.classList.remove('hidden');
              startBtn.disabled = false;
              startBtn.textContent = 'Start Cloudflare Quick Tunnel';
            }
          });
        },
      }),
    );
  }

  shareBtn.addEventListener('click', showShareModal);
  bannerManage.addEventListener('click', showShareModal);
  bannerCopy.addEventListener('click', (e) => {
    const st = store.getState().share.status || {};
    copyText(st.shareUrlWithToken || st.publicUrl || '', e.target);
  });
}
