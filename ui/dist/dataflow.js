window.renderDataFlowTab = function renderDataFlowTab(flowMap, lastExecution) {
  const container = document.getElementById('tab-dataflow');
  if (!flowMap || !flowMap.nodes) {
    container.innerHTML = '<div class="card"><p class="muted">No call/data-flow map available.</p></div>';
    return;
  }

  const trace = lastExecution && lastExecution.endpointId === flowMap.endpoint.endpointId
    ? lastExecution.flowTrace
    : null;
  const pinpoint = trace ? trace.failurePinpoint : null;
  const stepByNode = new Map();
  if (trace && trace.steps) {
    for (const s of trace.steps) stepByNode.set(s.nodeId, s);
  }

  const pinpointHtml = pinpoint
    ? `<div class="card" style="border-color: var(--red);">
        <h4 style="color: var(--red);">Failure Pinpoint: ${escHtml(pinpoint.stage)}</h4>
        <div>${escHtml(pinpoint.reason)}</div>
        ${pinpoint.filePath ? `<div class="muted" style="margin-top:4px;">${escHtml(pinpoint.filePath)}:${pinpoint.line || 1}</div>` : ''}
      </div>`
    : '';

  // Compute BFS depth layers for SVG DAG layout
  const entryId = flowMap.endpoint.entryNodeId;
  const depthMap = new Map();
  const queue = [[entryId, 0]];
  depthMap.set(entryId, 0);
  while (queue.length) {
    const [cur, d] = queue.shift();
    for (const e of flowMap.edges || []) {
      if (e.from === cur && !depthMap.has(e.to)) {
        depthMap.set(e.to, d + 1);
        queue.push([e.to, d + 1]);
      }
    }
  }
  const layers = new Map();
  for (const nid of Object.keys(flowMap.nodes)) {
    const d = depthMap.has(nid) ? depthMap.get(nid) : 0;
    if (!layers.has(d)) layers.set(d, []);
    layers.get(d).push(flowMap.nodes[nid]);
  }

  const colW = 250;
  const rowH = 100;
  const nodeW = 200;
  const nodeH = 68;
  const maxDepth = Math.max(0, ...layers.keys());
  let maxRows = 1;
  for (const arr of layers.values()) maxRows = Math.max(maxRows, arr.length);

  const posMap = new Map();
  for (const [d, nodes] of layers.entries()) {
    nodes.sort((a, b) => a.name.localeCompare(b.name));
    nodes.forEach((n, idx) => {
      posMap.set(n.id, { x: 24 + d * colW, y: 24 + idx * rowH });
    });
  }

  const svgW = Math.max(520, (maxDepth + 1) * colW + 40);
  const svgH = Math.max(240, maxRows * rowH + 40);

  const edgeBindingsByEdge = new Map();
  if (flowMap.dataFlow && flowMap.dataFlow.edgeBindings) {
    for (const eb of flowMap.dataFlow.edgeBindings) {
      const k = `${eb.fromNodeId}->${eb.toNodeId}`;
      if (!edgeBindingsByEdge.has(k)) edgeBindingsByEdge.set(k, []);
      edgeBindingsByEdge.get(k).push(eb);
    }
  }

  const svgEdges = (flowMap.edges || []).map((e) => {
    const p1 = posMap.get(e.from);
    const p2 = posMap.get(e.to);
    if (!p1 || !p2) return '';
    const x1 = p1.x + nodeW;
    const y1 = p1.y + nodeH / 2;
    const x2 = p2.x;
    const y2 = p2.y + nodeH / 2;
    const mx = (x1 + x2) / 2;
    const bindings = edgeBindingsByEdge.get(`${e.from}->${e.to}`) || [];
    const label = bindings.length
      ? bindings.map((b) => b.callerExpression).slice(0, 2).join(', ')
      : e.dispatchKind;
    const stroke = e.isCycle ? '#f59e0b' : '#475569';
    return `<g>
      <path d="M ${x1} ${y1} C ${mx} ${y1}, ${mx} ${y2}, ${x2} ${y2}" fill="none" stroke="${stroke}" stroke-width="2" marker-end="url(#arrow)" />
      <text x="${mx}" y="${(y1 + y2) / 2 - 6}" text-anchor="middle" fill="#94a3b8" font-size="10">${escHtml(label.slice(0, 28))}</text>
    </g>`;
  }).join('');

  const svgNodes = Object.values(flowMap.nodes).map((n) => {
    const pos = posMap.get(n.id);
    if (!pos) return '';
    const step = stepByNode.get(n.id);
    let border = '#38bdf8';
    if (step) {
      if (step.status === 'failedHere' || step.status === 'blockedAtGuard') border = '#ef4444';
      else if (step.status === 'reachedProjected') border = '#22c55e';
      else if (step.status === 'notReached') border = '#64748b';
    }
    const roleColor = n.isUserCode ? '#1e293b' : '#0f172a';
    return `<g class="df-node" data-nid="${escHtml(n.id)}" style="cursor:pointer;">
      <rect x="${pos.x}" y="${pos.y}" width="${nodeW}" height="${nodeH}" rx="8" fill="${roleColor}" stroke="${border}" stroke-width="2" />
      <text x="${pos.x + 10}" y="${pos.y + 22}" fill="#f1f5f9" font-size="12" font-weight="700">${escHtml(n.name.slice(0, 24))}</text>
      <text x="${pos.x + 10}" y="${pos.y + 40}" fill="#94a3b8" font-size="10">${escHtml(n.ownerType || n.role)} · ${escHtml(n.role)}</text>
      <text x="${pos.x + 10}" y="${pos.y + 56}" fill="#38bdf8" font-size="10">${step ? escHtml(step.status) : `L${n.line}`}</text>
    </g>`;
  }).join('');

  const conf = flowMap.mapConfidence || { exactPct: 0, totalEdges: 0 };
  const entryOrigins = (flowMap.dataFlow && flowMap.dataFlow.entryBindings) || [];

  container.innerHTML = `
    ${pinpointHtml}
    <div class="card row-between">
      <div class="row-gap">
        <span class="badge">Nodes: ${Object.keys(flowMap.nodes).length}</span>
        <span class="badge">Edges: ${(flowMap.edges || []).length}</span>
        <span class="badge">Exact Confidence: ${conf.exactPct}%</span>
        <span class="badge">Entry Inputs: ${entryOrigins.length}</span>
      </div>
      <span class="muted">Click any node to inspect data-flow &amp; source code</span>
    </div>
    <div class="df-layout">
      <div class="card" style="overflow:auto;">
        <svg width="${svgW}" height="${svgH}" viewBox="0 0 ${svgW} ${svgH}">
          <defs>
            <marker id="arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
              <path d="M 0 1 L 10 5 L 0 9 z" fill="#64748b" />
            </marker>
          </defs>
          ${svgEdges}
          ${svgNodes}
        </svg>
      </div>
      <div id="node-inspector" class="card">
        <h4>Node &amp; Source Inspector</h4>
        <p class="muted">Select a node in the diagram to view incoming parameter origins, live values, blast radius, and source code.</p>
      </div>
    </div>
  `;

  container.querySelectorAll('.df-node').forEach((g) => {
    g.addEventListener('click', () => inspectNode(g.dataset.nid, flowMap, stepByNode.get(g.dataset.nid)));
  });

  if (flowMap.nodes[entryId]) {
    inspectNode(entryId, flowMap, stepByNode.get(entryId));
  }
};

async function inspectNode(nodeId, flowMap, liveStep) {
  const panel = document.getElementById('node-inspector');
  const node = flowMap.nodes[nodeId];
  if (!node) return;

  const nf = flowMap.dataFlow && flowMap.dataFlow.nodeFlows ? flowMap.dataFlow.nodeFlows[nodeId] : null;
  const incomingHtml = nf && nf.incomingParamOrigins && nf.incomingParamOrigins.length
    ? `<pre class="pre-code">${escHtml(JSON.stringify(nf.incomingParamOrigins, null, 2))}</pre>`
    : '<p class="muted">No traced incoming parameters.</p>';

  const liveHtml = liveStep
    ? `<h4>Live Projected Inputs</h4><pre class="pre-code">${escHtml(JSON.stringify(liveStep.resolvedInputs, null, 2))}</pre>`
    : '';

  panel.innerHTML = `
    <div class="row-between">
      <h4>${escHtml(node.name)}</h4>
      <span class="badge">${escHtml(node.role)}</span>
    </div>
    <div class="muted" style="margin-bottom:8px;">${escHtml(node.filePath)}:${node.line}</div>
    <div id="blast-badge" class="muted" style="margin-bottom:8px;">Checking blast radius...</div>
    <h4>Incoming Parameter Lineage</h4>
    ${incomingHtml}
    ${liveHtml}
    <h4>Source Preview</h4>
    <div id="snippet-box" class="muted">Loading source...</div>
  `;

  if (node.isUserCode && node.filePath) {
    try {
      const affected = await rpcCall('map/affectedEndpoints', { filePath: node.filePath, line: node.line });
      document.getElementById('blast-badge').innerHTML = `<span class="badge">Blast Radius: ${affected.length} endpoint(s)</span>`;
    } catch (_) {
      document.getElementById('blast-badge').textContent = '';
    }

    try {
      const snip = await rpcCall('source/getSnippet', { filePath: node.filePath, line: node.line, contextLines: 8 });
      const codeLines = snip.lines.map((l) => {
        const prefix = l.isTarget ? '>> ' : '   ';
        return `${prefix}${String(l.lineNumber).padStart(4, ' ')} | ${l.text}`;
      }).join('\n');
      document.getElementById('snippet-box').innerHTML = `<pre class="pre-code">${escHtml(codeLines)}</pre>`;
    } catch (err) {
      document.getElementById('snippet-box').innerHTML = `<p class="muted">${escHtml(err.message)}</p>`;
    }
  } else {
    document.getElementById('blast-badge').textContent = 'External / Framework Boundary';
    document.getElementById('snippet-box').innerHTML = '<p class="muted">External library node (no workspace source).</p>';
  }
}
