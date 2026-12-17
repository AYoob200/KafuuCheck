import { copyText, escHtml, formatMs, splitPath, trunc } from '../../core/dom.js';
import { rpcCall } from '../../core/rpc.js';
import { nodeTiming, roleMeta, STATUS_META } from './timing.js';

const pick = (o, ...keys) => {
  for (const k of keys) if (o && o[k] !== undefined && o[k] !== null) return o[k];
  return undefined;
};

export function originChip(o, flowMap) {
  if (!o || typeof o !== 'object') return `<span class="chip">${escHtml(String(o))}</span>`;
  const kind = o.sourceKind;
  switch (kind) {
    case 'httpPath':
      return `<span class="chip chip-http" title="Bound from the route path">🔗 Route <b>{${escHtml(o.param)}}</b></span>`;
    case 'httpQuery':
      return `<span class="chip chip-http" title="Bound from the query string">❓ Query <b>${escHtml(o.param)}</b></span>`;
    case 'httpHeader':
      return `<span class="chip chip-http" title="Bound from a request header">📨 Header <b>${escHtml(o.header)}</b></span>`;
    case 'httpBody': {
      const fp = pick(o, 'field_path', 'fieldPath');
      return `<span class="chip chip-http" title="Bound from the request body">📦 Body <b>${fp ? escHtml(fp) : '(whole body)'}</b></span>`;
    }
    case 'authClaim':
      return `<span class="chip chip-auth" title="Read from the authenticated user">🔐 Auth <b>${escHtml(o.expression)}</b></span>`;
    case 'nodeParam':
      return `<span class="chip" title="Comes from a parameter of the caller">↪ Param <b>${escHtml(pick(o, 'param_name', 'paramName'))}</b></span>`;
    case 'callReturn': {
      const from = pick(o, 'from_node_id', 'fromNodeId');
      const name = flowMap.nodes[from] ? flowMap.nodes[from].name : from;
      return `<span class="chip chip-call" title="${escHtml(from)}">↩ Return of <b>${escHtml(name)}()</b> · L${escHtml(pick(o, 'call_site_line', 'callSiteLine'))}</span>`;
    }
    case 'constructedDto': {
      const fields = pick(o, 'field_origins', 'fieldOrigins') || [];
      const inner = fields
        .map(([k, v]) => `<div class="dto-field"><code>${escHtml(k)}</code> ← ${originChip(v, flowMap)}</div>`)
        .join('');
      return `<div class="chip-dto"><span class="chip chip-dto-head">🧱 new <b>${escHtml(pick(o, 'dto_name', 'dtoName'))}</b>(…)</span>${inner}</div>`;
    }
    case 'literal':
      return `<span class="chip chip-lit" title="Literal value">✎ <b>${escHtml(o.preview)}</b></span>`;
    case 'unknown':
      return `<span class="chip chip-unknown" title="Unresolved expression">∿ <code>${escHtml(o.expression)}</code></span>`;
    default:
      return `<span class="chip">${escHtml(kind || JSON.stringify(o))}</span>`;
  }
}

export function jsonTree(value, openDepth = 2, key = null, depth = 0) {
  const keyHtml =
    key !== null ? `<span class="jv-key">${escHtml(key)}</span><span class="jv-punc">: </span>` : '';
  if (value === null || typeof value !== 'object') {
    let cls = 'jv-null';
    let txt = 'null';
    if (typeof value === 'string') {
      cls = 'jv-str';
      txt = `"${value}"`;
    } else if (typeof value === 'number') {
      cls = 'jv-num';
      txt = String(value);
    } else if (typeof value === 'boolean') {
      cls = 'jv-bool';
      txt = String(value);
    } else if (value === undefined) {
      txt = 'undefined';
    }
    return `<div class="jv-row">${keyHtml}<span class="${cls}">${escHtml(txt)}</span></div>`;
  }
  const isArr = Array.isArray(value);
  const entries = isArr ? value.map((v, i) => [i, v]) : Object.entries(value);
  const summary = isArr
    ? `[ ${entries.length} item${entries.length === 1 ? '' : 's'} ]`
    : `{ ${entries.length} key${entries.length === 1 ? '' : 's'} }`;
  if (!entries.length) {
    return `<div class="jv-row">${keyHtml}<span class="jv-punc">${isArr ? '[]' : '{}'}</span></div>`;
  }
  const children = entries.map(([k, v]) => jsonTree(v, openDepth, k, depth + 1)).join('');
  return `<details class="jv-node" ${depth < openDepth ? 'open' : ''}>
    <summary>${keyHtml}<span class="jv-summary">${summary}</span></summary>
    <div class="jv-children">${children}</div>
  </details>`;
}

function valuePreview(v) {
  if (v === null || v === undefined) return '<span class="jv-null">null</span>';
  if (typeof v === 'string') return `<span class="jv-str">"${escHtml(trunc(v, 80))}"</span>`;
  if (typeof v === 'number') return `<span class="jv-num">${v}</span>`;
  if (typeof v === 'boolean') return `<span class="jv-bool">${v}</span>`;
  return jsonTree(v, 1);
}

function section(title, body, extra = '') {
  return `<div class="insp-section"><div class="insp-title">${title}${extra}</div>${body}</div>`;
}

let inspectToken = 0;

export async function inspectNode({ nodeId, flowMap, stepByNode, exec, onSelectNode }) {
  const panel = document.getElementById('node-inspector');
  const node = flowMap.nodes[nodeId];
  if (!panel || !node) return;
  const token = ++inspectToken;
  const step = stepByNode.get(nodeId) || null;
  const nf = flowMap.dataFlow && flowMap.dataFlow.nodeFlows ? flowMap.dataFlow.nodeFlows[nodeId] : null;
  const edgeBindings = (flowMap.dataFlow && flowMap.dataFlow.edgeBindings) || [];
  const outgoing = (flowMap.edges || []).filter((e) => e.from === nodeId);
  const incoming = (flowMap.edges || []).filter((e) => e.to === nodeId);
  const rm = roleMeta(node.role);
  const sm = step ? STATUS_META[step.status] : null;
  const timing = nodeTiming(node, step, exec, flowMap.endpoint.entryNodeId);
  const { folder, file } = splitPath(node.filePath);

  const bundle = {
    node,
    dataFlow: nf || null,
    liveStep: step,
    callers: incoming,
    calls: outgoing,
    argumentBindings: edgeBindings.filter((b) => b.fromNodeId === nodeId || b.toNodeId === nodeId),
  };
  if (nodeId === flowMap.endpoint.entryNodeId) {
    bundle.entryBindings = (flowMap.dataFlow && flowMap.dataFlow.entryBindings) || [];
  }

  const originsByParam = new Map((nf && nf.incomingParamOrigins) || []);
  const entryOrigins =
    nodeId === flowMap.endpoint.entryNodeId
      ? new Map(((flowMap.dataFlow && flowMap.dataFlow.entryBindings) || []).map(([k, o]) => [k, [o]]))
      : new Map();
  const paramNames = new Set([
    ...(node.inputs || []).map((p) => p.name),
    ...originsByParam.keys(),
    ...entryOrigins.keys(),
  ]);
  const inputsByName = new Map((node.inputs || []).map((p) => [p.name, p]));

  const signature = `${node.ownerType ? `<span class="sig-owner">${escHtml(node.ownerType)}</span>.` : ''}<span class="sig-name">${escHtml(node.name)}</span>(${(node.inputs || [])
    .map(
      (p) =>
        `<span class="sig-param">${p.isVariadic ? '...' : ''}${escHtml(p.name)}${p.isOptional ? '?' : ''}</span>: <span class="sig-type">${escHtml(p.typeName)}</span>`,
    )
    .join(', ')})${node.returnType ? ` → <span class="sig-type">${escHtml(node.returnType)}</span>` : ''}`;

  const paramRows = [...paramNames]
    .map((name) => {
      const info = inputsByName.get(name);
      const origins = originsByParam.get(name) || entryOrigins.get(name) || [];
      const live =
        step && step.resolvedInputs && Object.prototype.hasOwnProperty.call(step.resolvedInputs, name)
          ? valuePreview(step.resolvedInputs[name])
          : '<span class="muted">—</span>';
      return `<tr>
        <td><code>${escHtml(name)}</code>${info && info.isOptional ? ' <span class="muted">opt</span>' : ''}</td>
        <td class="muted">${escHtml(info ? info.typeName : '')}</td>
        <td>${origins.length ? origins.map((o) => originChip(o, flowMap)).join(' ') : '<span class="muted">untraced</span>'}</td>
        ${exec ? `<td>${live}</td>` : ''}
      </tr>`;
    })
    .join('');

  const paramsHtml = paramRows
    ? `<table class="insp-table"><thead><tr><th>Param</th><th>Type</th><th>Comes from</th>${exec ? '<th>Live value</th>' : ''}</tr></thead><tbody>${paramRows}</tbody></table>`
    : '<p class="muted">No parameters.</p>';

  const callRow = (e, otherId, dir) => {
    const other = flowMap.nodes[otherId];
    const binds = edgeBindings.filter((b) =>
      dir === 'out'
        ? b.fromNodeId === nodeId && b.toNodeId === otherId
        : b.fromNodeId === otherId && b.toNodeId === nodeId,
    );
    return `<div class="call-row" data-goto="${escHtml(otherId)}" title="Inspect ${escHtml(other ? other.name : otherId)}">
      <div class="row-between">
        <span><span class="call-dot" style="background:${roleMeta(other && other.role).color}"></span><b>${esc(other ? other.name : otherId)}</b> <span class="muted">${escHtml(other && other.ownerType ? other.ownerType : '')}</span></span>
        <span class="muted">L${e.callSiteLine}</span>
      </div>
      <div class="row-gap" style="margin-top:4px;">
        <span class="tag">${escHtml(e.dispatchKind)}</span>
        <span class="tag tag-${escHtml(e.confidence)}">${escHtml(e.confidence)}</span>
        ${e.isCycle ? '<span class="tag tag-cycle">cycle</span>' : ''}
      </div>
      ${binds.length ? `<div class="call-binds">${binds.map((b) => `<div><code>${escHtml(b.callerExpression)}</code> → <code>${escHtml(b.calleeParamName || `arg${b.argIndex}`)}</code>${b.calleeParamType ? ` <span class="muted">${escHtml(b.calleeParamType)}</span>` : ''}</div>`).join('')}</div>` : ''}
    </div>`;
  };

  const outHtml = outgoing.length
    ? outgoing.map((e) => callRow(e, e.to, 'out')).join('')
    : '<p class="muted">Calls nothing (leaf).</p>';
  const inHtml = incoming.length
    ? incoming.map((e) => callRow(e, e.from, 'in')).join('')
    : '<p class="muted">No callers (entry point).</p>';

  const returnsHtml =
    nf && nf.returnOrigins && nf.returnOrigins.length
      ? nf.returnOrigins.map((o) => originChip(o, flowMap)).join(' ')
      : '<span class="muted">Not traced.</span>';
  const transformsHtml =
    nf && nf.transformations && nf.transformations.length
      ? `<ul class="insp-list">${nf.transformations.map((t) => `<li>${escHtml(t)}</li>`).join('')}</ul>`
      : '';

  const outputHtml =
    step && step.projectedOutput !== undefined && step.projectedOutput !== null
      ? section('Response Output', `<div class="json-view">${jsonTree(step.projectedOutput, 2)}</div>`)
      : '';

  const timingBreakdownHtml =
    step && (step.inclusiveDurationMs != null || step.executionOrder != null || step.branchOutcome)
      ? section(
          'Execution &amp; Timing Breakdown',
          `<div class="df-timing-grid">
            ${step.executionOrder != null ? `<div class="kv"><span>Step Order</span><code>#${step.executionOrder}</code></div>` : ''}
            ${step.branchOutcome ? `<div class="kv"><span>Branch Outcome</span><code>${escHtml(step.branchOutcome)}</code></div>` : ''}
            ${step.inclusiveDurationMs != null ? `<div class="kv"><span>Inclusive Time</span><code>${formatMs(step.inclusiveDurationMs)}</code></div>` : ''}
            ${step.selfDurationMs != null ? `<div class="kv"><span>Self Time</span><code>${formatMs(step.selfDurationMs)}</code></div>` : ''}
            ${step.pctOfTotal != null ? `<div class="kv"><span>Share of Request</span><code>${step.pctOfTotal.toFixed(1)}%</code></div>` : ''}
            ${step.timingSource ? `<div class="kv"><span>Timing Source</span><code>${escHtml(step.timingSource)}</code></div>` : ''}
          </div>`,
        )
      : '';

  const overviewHtml = `
    ${timingBreakdownHtml}
    ${section('Signature', `<div class="sig mono">${signature}</div>`)}
    ${section('Parameters &amp; Data Lineage', paramsHtml)}
    ${section('Returns', `<div class="row-gap">${returnsHtml}</div>${transformsHtml}`)}
    ${outputHtml}
    ${section(`Calls (${outgoing.length})`, outHtml)}
    ${section(`Called by (${incoming.length})`, inHtml)}
    ${section('Source Preview', '<div id="snippet-box" class="muted">Loading source…</div>')}
  `;

  const rawText = JSON.stringify(bundle, null, 2);

  panel.innerHTML = `
    <div class="insp-head">
      <div class="row-between">
        <h4 class="insp-name">${escHtml(node.name)}</h4>
        <span class="badge" style="border-color:${rm.color};color:${rm.color};">${escHtml(rm.label)}</span>
      </div>
      <div class="row-gap" style="margin:6px 0;">
        ${node.isAsync ? '<span class="tag">async</span>' : ''}
        <span class="tag">${node.isUserCode ? 'user code' : 'external'}</span>
        ${sm ? `<span class="tag" style="color:${sm.color};border-color:${sm.color};">${escHtml(sm.label)}</span>` : ''}
        ${step && step.executionOrder != null ? `<span class="tag">#${step.executionOrder}</span>` : ''}
        ${step && step.branchOutcome ? `<span class="tag">${escHtml(step.branchOutcome)}</span>` : ''}
        <span class="tag" style="color:${timing.color};border-color:${timing.color};" title="${escHtml(timing.title)}">${escHtml(timing.text)}</span>
        <span id="blast-badge"></span>
      </div>
      ${
        node.isUserCode
          ? `
        <div class="insp-loc">
          <div class="insp-loc-grid">
            <span>📁</span><code title="Folder">${escHtml(folder)}</code>
            <span>📄</span><code title="File">${escHtml(file)}</code>
            <span>🔢</span><code title="Line">${node.line}${node.endLine && node.endLine !== node.line ? ` – ${node.endLine}` : ''}</code>
          </div>
          <button class="btn btn-secondary btn-sm" data-insp="copy-loc" type="button">Copy path:line</button>
        </div>`
          : '<div class="muted">External / framework boundary</div>'
      }
    </div>
    <div class="insp-tabs">
      <button class="insp-tab active" data-view="overview" type="button">Overview</button>
      <button class="insp-tab" data-view="tree" type="button">JSON Tree</button>
      <button class="insp-tab" data-view="raw" type="button">Raw JSON</button>
    </div>
    <div class="insp-view" data-view="overview">${overviewHtml}</div>
    <div class="insp-view hidden" data-view="tree">
      <div class="row-gap" style="margin-bottom:8px;">
        <button class="btn btn-secondary btn-sm" data-insp="expand" type="button">Expand all</button>
        <button class="btn btn-secondary btn-sm" data-insp="collapse" type="button">Collapse all</button>
        <button class="btn btn-secondary btn-sm" data-insp="copy-json" type="button">Copy JSON</button>
      </div>
      <div class="json-view">${jsonTree(bundle, 1)}</div>
    </div>
    <div class="insp-view hidden" data-view="raw">
      <div class="row-gap" style="margin-bottom:8px;">
        <button class="btn btn-secondary btn-sm" data-insp="copy-json" type="button">Copy JSON</button>
      </div>
      <pre class="pre-code">${escHtml(rawText)}</pre>
    </div>
  `;

  panel.querySelectorAll('.insp-tab').forEach((t) => {
    t.addEventListener('click', () => {
      panel.querySelectorAll('.insp-tab').forEach((b) => b.classList.toggle('active', b === t));
      panel.querySelectorAll('.insp-view').forEach((v) => v.classList.toggle('hidden', v.dataset.view !== t.dataset.view));
    });
  });

  panel.querySelectorAll('[data-insp="copy-json"]').forEach((b) => {
    b.addEventListener('click', () => copyText(rawText, b, 'Copied ✓'));
  });
  const copyLoc = panel.querySelector('[data-insp="copy-loc"]');
  if (copyLoc) {
    copyLoc.addEventListener('click', () => copyText(`${node.filePath}:${node.line}`, copyLoc, 'Copied ✓'));
  }
  const expand = panel.querySelector('[data-insp="expand"]');
  if (expand) {
    expand.addEventListener('click', () =>
      panel.querySelectorAll('[data-view="tree"] details').forEach((d) => {
        d.open = true;
      }),
    );
  }
  const collapse = panel.querySelector('[data-insp="collapse"]');
  if (collapse) {
    collapse.addEventListener('click', () =>
      panel.querySelectorAll('[data-view="tree"] details').forEach((d) => {
        d.open = false;
      }),
    );
  }
  panel.querySelectorAll('.call-row[data-goto]').forEach((row) => {
    row.addEventListener('click', () => {
      if (onSelectNode) onSelectNode(row.dataset.goto);
    });
  });

  const snippetBox = () => (token === inspectToken ? document.getElementById('snippet-box') : null);
  if (node.isUserCode && node.filePath) {
    rpcCall('map/affectedEndpoints', { filePath: node.filePath, line: node.line })
      .then((affected) => {
        const el = token === inspectToken ? document.getElementById('blast-badge') : null;
        if (el) {
          el.innerHTML = `<span class="tag" title="Endpoints affected by changing this code">💥 Blast radius: ${affected.length}</span>`;
        }
      })
      .catch(() => {});

    try {
      const snip = await rpcCall('source/getSnippet', {
        filePath: node.filePath,
        line: node.line,
        contextLines: 8,
      });
      const box = snippetBox();
      if (!box) return;
      box.classList.remove('muted');
      box.innerHTML = `<div class="code-view">${snip.lines
        .map(
          (l) =>
            `<div class="code-line${l.isTarget ? ' target' : ''}"><span class="code-ln">${l.lineNumber}</span><span class="code-txt">${escHtml(l.text) || ' '}</span></div>`,
        )
        .join('')}</div>`;
    } catch (err) {
      const box = snippetBox();
      if (box) box.innerHTML = `<p class="muted">${escHtml(err.message)}</p>`;
    }
  } else {
    const box = snippetBox();
    if (box) box.innerHTML = '<p class="muted">External library node (no workspace source).</p>';
  }
}

function esc(s) {
  return escHtml(s);
}
