import { copyText, escHtml, splitPath } from '../../core/dom.js';

const ROOT_KEY = 'kafuu.workspaceRoot';

export function renderLocationHtml(n) {
  if (!n.isUserCode) {
    return `
      <div class="df-pop-head"><strong>${escHtml(n.name)}</strong><span class="badge">external</span></div>
      <div class="muted">External library / framework boundary — no workspace source.</div>
      ${n.namespaceOrModule ? `<div class="kv"><span>Module</span><code>${escHtml(n.namespaceOrModule)}</code></div>` : ''}
      ${n.ownerType ? `<div class="kv"><span>Type</span><code>${escHtml(n.ownerType)}</code></div>` : ''}`;
  }

  const { folder, file } = splitPath(n.filePath);
  const root = localStorage.getItem(ROOT_KEY) || '';
  const lines = n.endLine && n.endLine !== n.line ? `${n.line} – ${n.endLine}` : `${n.line}`;
  const vscodeHref = root
    ? `vscode://file/${encodeURI(`${root.replace(/\\/g, '/').replace(/\/+$/, '')}/${n.filePath}:${n.line}`)}`
    : '';

  return `
    <div class="df-pop-head"><strong>📍 ${escHtml(n.name)}</strong><button class="btn-icon df-pop-close" type="button" title="Close">&times;</button></div>
    <div class="kv"><span>📁 Folder</span><code>${escHtml(folder)}</code></div>
    <div class="kv"><span>📄 File</span><code>${escHtml(file)}</code></div>
    <div class="kv"><span>🔢 Line</span><code>${escHtml(lines)}</code></div>
    ${n.ownerType ? `<div class="kv"><span>🏷 Type</span><code>${escHtml(n.ownerType)}</code></div>` : ''}
    ${n.namespaceOrModule ? `<div class="kv"><span>📦 Namespace</span><code>${escHtml(n.namespaceOrModule)}</code></div>` : ''}
    <div class="df-pop-path mono">${escHtml(n.filePath)}:${n.line}</div>
    <div class="row-gap" style="margin-top:8px;">
      <button class="btn btn-sm" data-pop="copy" type="button">Copy path:line</button>
      ${vscodeHref ? `<a class="btn btn-secondary btn-sm" href="${escHtml(vscodeHref)}">Open in VS Code</a>` : ''}
      <button class="btn btn-secondary btn-sm" data-pop="root" type="button">${root ? 'Change root' : 'Set workspace root'}</button>
    </div>
    <div class="df-pop-root hidden">
      <input class="input" placeholder="Local workspace folder, e.g. D:\\Projects\\MyApi" value="${escHtml(root)}" />
      <button class="btn btn-sm" data-pop="save-root" type="button">Save</button>
    </div>`;
}

export function wireLocationActions(box, n) {
  const close = box.querySelector('.df-pop-close');
  if (close) close.addEventListener('click', () => box.classList.add('hidden'));
  const copy = box.querySelector('[data-pop="copy"]');
  if (copy) copy.addEventListener('click', () => copyText(`${n.filePath}:${n.line}`, copy, 'Copied ✓'));
  const rootBtn = box.querySelector('[data-pop="root"]');
  if (rootBtn) {
    rootBtn.addEventListener('click', () => box.querySelector('.df-pop-root').classList.toggle('hidden'));
  }
  const save = box.querySelector('[data-pop="save-root"]');
  if (save) {
    save.addEventListener('click', () => {
      const val = box.querySelector('.df-pop-root input').value.trim();
      if (val) localStorage.setItem(ROOT_KEY, val);
      else localStorage.removeItem(ROOT_KEY);
      box.innerHTML = renderLocationHtml(n);
      wireLocationActions(box, n);
    });
  }
}
