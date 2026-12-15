window.renderConsoleTab = function renderConsoleTab(spec) {
  const container = document.getElementById('tab-console');
  const ep = spec.endpoint;

  const paramsHtml = ep.parameters.length
    ? `<table class="param-table">
        <thead><tr><th>Name</th><th>In</th><th>Type</th><th>Required</th><th>Value</th></tr></thead>
        <tbody>
          ${ep.parameters.map((p) => `
            <tr>
              <td><code>${escHtml(p.name)}</code></td>
              <td><span class="badge">${escHtml(p.location)}</span></td>
              <td class="muted">${escHtml(p.typeName)}</td>
              <td>${p.required ? '<span class="badge badge-warn">required</span>' : 'optional'}</td>
              <td><input class="input-sm param-input" data-loc="${escHtml(p.location)}" data-name="${escHtml(p.name)}" value="${escHtml(p.defaultValue || '')}" placeholder="${escHtml(p.typeName)}" /></td>
            </tr>
          `).join('')}
        </tbody>
      </table>`
    : '<p class="muted">No path, query, or header parameters.</p>';

  const sampleBodyText = spec.sampleRequestBody ? JSON.stringify(spec.sampleRequestBody, null, 2) : '';
  const bodyHtml = ep.requestBody
    ? `<div class="row-between" style="margin-bottom:8px;">
        <span class="muted">Content-Type: <code>${escHtml(ep.requestBody.contentType)}</code> (${escHtml(ep.requestBody.dtoTypeName || 'object')})</span>
        <div class="row-gap">
          <button id="btn-reset-sample" class="btn btn-secondary btn-sm" type="button">Reset Sample</button>
          <button id="btn-toggle-req-schema" class="btn btn-secondary btn-sm" type="button">View Schema</button>
        </div>
      </div>
      <textarea id="req-body-editor" class="code-editor">${escHtml(sampleBodyText)}</textarea>
      <pre id="req-schema-box" class="pre-code hidden">${escHtml(JSON.stringify(spec.requestSchema || {}, null, 2))}</pre>`
    : '<p class="muted">No request body for this endpoint.</p>';

  container.innerHTML = `
    <div class="card">
      <h4>Parameters</h4>
      ${paramsHtml}
    </div>
    <div class="card">
      <h4>Request Body</h4>
      ${bodyHtml}
    </div>
    <div class="card row-between">
      <div class="row-gap">
        <button id="btn-execute" class="btn" type="button">&#x25B6; Execute</button>
        <label class="muted"><input id="chk-mask-curl" type="checkbox" checked /> Mask secrets in cURL</label>
      </div>
      <button id="btn-copy-curl" class="btn btn-secondary btn-sm" type="button">Copy cURL</button>
    </div>
    <div id="curl-box-card" class="card">
      <h4>cURL</h4>
      <pre id="curl-output" class="pre-code">${escHtml(spec.defaultCurl)}</pre>
    </div>
    <div id="response-card" class="card hidden"></div>
  `;

  if (ep.requestBody) {
    document.getElementById('btn-reset-sample').addEventListener('click', () => {
      document.getElementById('req-body-editor').value = sampleBodyText;
    });
    document.getElementById('btn-toggle-req-schema').addEventListener('click', () => {
      document.getElementById('req-schema-box').classList.toggle('hidden');
    });
  }

  document.getElementById('btn-copy-curl').addEventListener('click', () => {
    const txt = document.getElementById('curl-output').textContent;
    if (navigator.clipboard) navigator.clipboard.writeText(txt);
  });

  document.getElementById('btn-execute').addEventListener('click', async () => {
    const pathParams = {};
    const queryParams = {};
    const headers = {};
    container.querySelectorAll('.param-input').forEach((inp) => {
      const val = inp.value.trim();
      if (!val) return;
      if (inp.dataset.loc === 'path') pathParams[inp.dataset.name] = val;
      else if (inp.dataset.loc === 'query') queryParams[inp.dataset.name] = val;
      else if (inp.dataset.loc === 'header') headers[inp.dataset.name] = val;
    });

    let body = { kind: 'none' };
    if (ep.requestBody) {
      const raw = document.getElementById('req-body-editor').value.trim();
      if (raw) {
        try {
          body = { kind: 'json', value: JSON.parse(raw) };
        } catch (err) {
          body = { kind: 'raw', contentType: ep.requestBody.contentType || 'text/plain', text: raw };
        }
      }
    }

    const baseOverride = document.getElementById('base-url-input').value.trim() || null;
    const req = {
      endpointId: ep.endpointId,
      baseUrl: baseOverride,
      pathParams,
      queryParams,
      headers,
      auth: window.KafuuState.auth,
      body,
      validateContract: true,
      traceDataFlow: true,
      maskSecretsInCurl: document.getElementById('chk-mask-curl').checked,
    };

    const btn = document.getElementById('btn-execute');
    btn.disabled = true;
    btn.textContent = 'Executing...';
    try {
      const res = await rpcCall('http/execute', req);
      window.KafuuState.lastExecution = res;
      document.getElementById('curl-output').textContent = res.curlCommand;
      renderResponseCard(res);
      if (window.renderDataFlowTab && window.KafuuState.currentFlowMap) {
        window.renderDataFlowTab(window.KafuuState.currentFlowMap, res);
      }
      window.refreshHistory();
    } catch (err) {
      const rc = document.getElementById('response-card');
      rc.classList.remove('hidden');
      rc.innerHTML = `<h4>Execution Error</h4><pre class="pre-code">${escHtml(err.message)}</pre>`;
    } finally {
      btn.disabled = false;
      btn.textContent = '▶ Execute';
    }
  });
};

function renderResponseCard(res) {
  const rc = document.getElementById('response-card');
  rc.classList.remove('hidden');
  const ok = res.statusCode >= 200 && res.statusCode < 400;
  const badgeClass = ok ? 'badge-ok' : 'badge-warn';
  const prettyBody = typeof res.responseBody === 'string'
    ? res.responseBody
    : JSON.stringify(res.responseBody, null, 2);
  const diffIssues = res.contractDiff ? res.contractDiff.issues : [];

  rc.innerHTML = `
    <div class="row-between" style="margin-bottom:10px;">
      <h4>Live Response</h4>
      <div class="row-gap">
        <span class="badge ${badgeClass}">${res.statusCode} ${escHtml(res.statusText)}</span>
        <span class="badge">${res.durationMs.toFixed(1)} ms</span>
        <span class="badge">${res.payloadBytes} B</span>
      </div>
    </div>
    <pre class="pre-code">${escHtml(prettyBody)}</pre>
    <h4 style="margin-top:12px;">Response Headers</h4>
    <pre class="pre-code">${escHtml(JSON.stringify(res.responseHeaders, null, 2))}</pre>
    <h4 style="margin-top:12px;">Contract Diff (${diffIssues.length} issues)</h4>
    <pre class="pre-code">${escHtml(JSON.stringify(res.contractDiff || {}, null, 2))}</pre>
  `;
}

window.renderHistoryTab = function renderHistoryTab(items) {
  const container = document.getElementById('tab-history');
  if (!items.length) {
    container.innerHTML = '<p class="muted">No requests executed in this session yet.</p>';
    return;
  }
  container.innerHTML = items.map((h) => `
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
  `).join('');
};
