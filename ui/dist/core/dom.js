/**
 * Escapes HTML special characters to prevent XSS when building template strings.
 */
export function escHtml(str) {
  return String(str ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

/**
 * Copies text to clipboard and temporarily updates a button's label.
 */
export function copyText(text, btn, feedback = 'Copied!') {
  const done = () => {
    if (!btn) return;
    const prev = btn.textContent;
    btn.textContent = feedback;
    setTimeout(() => {
      btn.textContent = prev;
    }, 1300);
  };
  if (navigator.clipboard) {
    navigator.clipboard.writeText(text).then(done, done);
  } else {
    done();
  }
}

/**
 * Formats a millisecond duration for compact UI badges.
 */
export function formatMs(ms) {
  if (typeof ms !== 'number' || !Number.isFinite(ms)) return '—';
  return ms >= 1000 ? `${(ms / 1000).toFixed(2)} s` : `${ms.toFixed(ms < 10 ? 1 : 0)} ms`;
}

/**
 * Splits a file path into `{ folder, file }` using forward slashes.
 */
export function splitPath(filePath) {
  const p = String(filePath || '').replace(/\\/g, '/');
  const idx = p.lastIndexOf('/');
  return idx >= 0
    ? { folder: p.slice(0, idx) || '/', file: p.slice(idx + 1) }
    : { folder: '.', file: p };
}

/**
 * Truncates a string to `n` characters with an ellipsis.
 */
export function trunc(str, n) {
  const s = String(str ?? '');
  return s.length > n ? `${s.slice(0, n - 1)}…` : s;
}
