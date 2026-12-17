import { escHtml } from '../../core/dom.js';
import { rpcCall } from '../../core/rpc.js';
import { openModal } from '../modal/slice.js';

export function openSchemasModal() {
  return async (dispatch) => {
    const schemas = await rpcCall('api/listSchemas', {});
    const html = schemas
      .map(
        (s) => `
          <div class="card">
            <div class="row-between"><strong>${escHtml(s.name)}</strong><span class="badge">${escHtml(s.kind)}</span></div>
            <div class="muted">${escHtml(s.filePath)}:${s.line}</div>
            <pre class="pre-code">${escHtml(JSON.stringify(s.fields.length ? s.fields : s.enumValues, null, 2))}</pre>
          </div>
        `,
      )
      .join('');
    dispatch(
      openModal({
        title: `DTO & Enum Schemas (${schemas.length})`,
        contentHtml: html || '<p class="muted">No DTO schemas extracted.</p>',
      }),
    );
  };
}
