/**
 * KafuuCheck Studio — interactive Data-Flow & Call Graph tab.
 *
 * UI-only module. Consumes the `flow/getDataFlow` FunctionMap and the optional
 * `http/execute` result, and renders:
 *   - a pannable / zoomable SVG graph whose nodes can be dragged freely
 *     (positions are remembered per endpoint in localStorage),
 *   - a response-time chip and a "location" button on every node,
 *   - a node inspector with a friendly overview, a collapsible JSON tree and raw JSON.
 */
(function () {
  'use strict';

  const NODE_W = 230;
  const NODE_H = 88;
  const COL_W = 300;
  const ROW_H = 116;
  const PAD = 30;
  const DRAG_THRESHOLD = 4;
  const ROOT_KEY = 'kafuu.workspaceRoot';

  /** Per-endpoint view state (pan/zoom, selection) kept across re-renders. */
  const viewState = new Map();

  const ROLE_META = {
    entry: { label: 'Entry', color: '#38bdf8' },
    handler: { label: 'Handler', color: '#a855f7' },
    service: { label: 'Service', color: '#22c55e' },
    dataAccess: { label: 'Data Access', color: '#f59e0b' },
    middleware: { label: 'Middleware', color: '#f472b6' },
    utility: { label: 'Utility', color: '#94a3b8' },
    external: { label: 'External', color: '#64748b' },
  };

  const STATUS_META = {
    reachedProjected: { label: 'Reached', color: '#22c55e' },
    failedHere: { label: 'Failed here', color: '#ef4444' },
    blockedAtGuard: { label: 'Blocked at guard', color: '#ef4444' },
    notReached: { label: 'Not reached', color: '#64748b' },
  };

  // ---------------------------------------------------------------------------
  // Small helpers
  // ---------------------------------------------------------------------------

  const esc = (s) => window.escHtml(s);
  const roleMeta = (role) => ROLE_META[role] || { label: role || 'node', color: '#94a3b8' };
  const trunc = (s, n) => {
    const str = String(s ?? '');
    return str.length > n ? `${str.slice(0, n - 1)}…` : str;
  };
  const pick = (o, ...keys) => {
    for (const k of keys) if (o && o[k] !== undefined && o[k] !== null) return o[k];
    return undefined;
  };

  function splitPath(filePath) {
    const p = String(filePath || '').replace(/\\/g, '/');
    const idx = p.lastIndexOf('/');
    return idx >= 0
      ? { folder: p.slice(0, idx) || '/', file: p.slice(idx + 1) }
      : { folder: '.', file: p };
  }

  function loadLayout(endpointId) {
    try {
      return JSON.parse(localStorage.getItem(`kafuu.layout.${endpointId}`) || '{}');
    } catch (_) {
      return {};
    }
  }

  function saveLayout(endpointId, posMap) {
    try {
      const obj = {};
      for (const [id, p] of posMap.entries()) obj[id] = { x: Math.round(p.x), y: Math.round(p.y) };
      localStorage.setItem(`kafuu.layout.${endpointId}`, JSON.stringify(obj));
    } catch (_) { /* storage unavailable */ }
  }

  function copyText(text, btn) {
    const done = () => {
      if (!btn) return;
      const old = btn.textContent;
      btn.textContent = 'Copied ✓';
      setTimeout(() => { btn.textContent = old; }, 1200);
    };
    if (navigator.clipboard) navigator.clipboard.writeText(text).then(done, done);
    else done();
  }

  function formatMs(ms) {
    if (typeof ms !== 'number' || !isFinite(ms)) return '—';
    return ms >= 1000 ? `${(ms / 1000).toFixed(2)} s` : `${ms.toFixed(ms < 10 ? 1 : 0)} ms`;
  }

  // ---------------------------------------------------------------------------
  // Layout
  // ---------------------------------------------------------------------------

  function computeAutoLayout(flowMap) {
    const entryId = flowMap.endpoint.entryNodeId;
    const edges = flowMap.edges || [];
    const depth = new Map([[entryId, 0]]);
    const queue = [entryId];
    while (queue.length) {
      const cur = queue.shift();
      for (const e of edges) {
        if (e.from === cur && !depth.has(e.to)) {
          depth.set(e.to, depth.get(cur) + 1);
          queue.push(e.to);
        }
      }
    }
    const layers = new Map();
    for (const nid of Object.keys(flowMap.nodes)) {
      const d = depth.has(nid) ? depth.get(nid) : 0;
      if (!layers.has(d)) layers.set(d, []);
      layers.get(d).push(flowMap.nodes[nid]);
    }
    const pos = new Map();
    for (const [d, nodes] of layers.entries()) {
      // User code first, then by call-site order, then by name — keeps related calls together.
      nodes.sort((a, b) => (b.isUserCode - a.isUserCode) || a.name.localeCompare(b.name));
      nodes.forEach((n, i) => pos.set(n.id, { x: PAD + d * COL_W, y: PAD + i * ROW_H }));
    }
    return pos;
  }

  // ---------------------------------------------------------------------------
  // Timing (derived from the last `http/execute` result)
  // ---------------------------------------------------------------------------

  function nodeTiming(node, step, exec, entryId) {
    if (!exec) {
      return { text: '⏱ —', color: '#64748b', title: 'Run the request in "Try It Out" to measure response time' };
    }
    const total = formatMs(exec.durationMs);
    if (step && (step.status === 'failedHere' || step.status === 'blockedAtGuard')) {
      return { text: `✕ ${total}`, color: '#ef4444', title: `Request failed here after ${total} (HTTP ${exec.statusCode})` };
    }
    if (step && step.status === 'notReached') {
      return { text: '⏱ skipped', color: '#64748b', title: 'Not reached in the last request' };
    }
    if (node.id === entryId) {
      return { text: `⏱ ${total}`, color: '#38bdf8', title: `Total response time of the last request: ${total}` };
    }
    return {
      text: `⏱ ≤ ${total}`,
      color: '#22c55e',
      title: `Executed within the last request (total ${total}). Per-function timing is not instrumented, so this is an upper bound.`,
    };
  }

  // ---------------------------------------------------------------------------
  // Main render
  // ---------------------------------------------------------------------------

  window.renderDataFlowTab = function renderDataFlowTab(flowMap, lastExecution) {
    const container = document.getElementById('tab-dataflow');
    if (!flowMap || !flowMap.nodes) {
      container.innerHTML = '<div class="card"><p class="muted">No call/data-flow map available.</p></div>';
      return;
    }

    const endpointId = flowMap.endpoint.endpointId;
    const entryId = flowMap.endpoint.entryNodeId;
    const exec = lastExecution && lastExecution.endpointId === endpointId ? lastExecution : null;
    const trace = exec ? exec.flowTrace : null;
    const pinpoint = trace ? trace.failurePinpoint : null;
    const stepByNode = new Map();
    if (trace && trace.steps) for (const s of trace.steps) stepByNode.set(s.nodeId, s);

    if (!viewState.has(endpointId)) viewState.set(endpointId, { tx: 0, ty: 0, k: 1, selected: entryId, fitted: false });
    const vs = viewState.get(endpointId);
    if (!flowMap.nodes[vs.selected]) vs.selected = entryId;

    // Positions: auto layout overridden by any saved (dragged) positions.
    const posMap = computeAutoLayout(flowMap);
    const saved = loadLayout(endpointId);
    for (const [id, p] of Object.entries(saved)) if (posMap.has(id)) posMap.set(id, { x: p.x, y: p.y });

    const bindingsByEdge = new Map();
    for (const eb of (flowMap.dataFlow && flowMap.dataFlow.edgeBindings) || []) {
      const k = `${eb.fromNodeId}->${eb.toNodeId}`;
      if (!bindingsByEdge.has(k)) bindingsByEdge.set(k, []);
      bindingsByEdge.get(k).push(eb);
    }

    const conf = flowMap.mapConfidence || {};
    const exactPct = typeof conf.exactRatio === 'number' ? Math.round(conf.exactRatio * 100) : null;
    const entryOrigins = (flowMap.dataFlow && flowMap.dataFlow.entryBindings) || [];

    const pinpointHtml = pinpoint
      ? `<div class="card df-pinpoint">
          <h4>Failure Pinpoint · ${esc(pinpoint.stage)}</h4>
          <div>${esc(pinpoint.reason)}</div>
          ${pinpoint.filePath ? `<div class="muted mono" style="margin-top:4px;">${esc(pinpoint.filePath)}:${pinpoint.line || 1}</div>` : ''}
        </div>`
      : '';

    const execBadge = exec
      ? `<span class="badge ${exec.statusCode < 400 ? 'badge-ok' : 'badge-warn'}">Last run: ${exec.statusCode} ${esc(exec.statusText || '')} · ${formatMs(exec.durationMs)}</span>`
      : '<span class="badge" title="Execute the request in Try It Out">Not executed yet</span>';

    container.innerHTML = `
      ${pinpointHtml}
      <div class="card row-between df-toolbar">
        <div class="row-gap">
          <span class="badge">Nodes: ${Object.keys(flowMap.nodes).length}</span>
          <span class="badge">Edges: ${(flowMap.edges || []).length}</span>
          <span class="badge">Exact confidence: ${exactPct === null ? 'n/a' : `${exactPct}%`}</span>
          <span class="badge">Entry inputs: ${entryOrigins.length}</span>
          ${execBadge}
        </div>
        <div class="row-gap">
          <button class="btn btn-secondary btn-sm" data-act="zoom-in" type="button" title="Zoom in">＋</button>
          <button class="btn btn-secondary btn-sm" data-act="zoom-out" type="button" title="Zoom out">－</button>
          <button class="btn btn-secondary btn-sm" data-act="fit" type="button" title="Fit graph to view">Fit</button>
          <button class="btn btn-secondary btn-sm" data-act="reset" type="button" title="Discard dragged positions">Reset layout</button>
        </div>
      </div>
      <div class="df-layout">
        <div class="card df-canvas-card">
          <div class="df-canvas" tabindex="0">
            <svg class="df-svg" width="100%" height="100%">
              <defs>
                <marker id="df-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
                  <path d="M 0 1 L 10 5 L 0 9 z" fill="#64748b" />
                </marker>
                <marker id="df-arrow-hi" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
                  <path d="M 0 1 L 10 5 L 0 9 z" fill="#38bdf8" />
                </marker>
                <pattern id="df-grid" width="24" height="24" patternUnits="userSpaceOnUse">
                  <circle cx="1" cy="1" r="1" fill="#1e293b" />
                </pattern>
              </defs>
              <rect class="df-bg" x="0" y="0" width="100%" height="100%" fill="url(#df-grid)" />
              <g class="df-world">
                <g class="df-edges"></g>
                <g class="df-nodes"></g>
              </g>
            </svg>
            <div class="df-hint muted">Drag nodes to move · drag background to pan · wheel to zoom · 📍 shows source location</div>
            <div class="df-popover hidden"></div>
          </div>
        </div>
        <div id="node-inspector" class="card df-inspector"></div>
      </div>
    `;

    const canvas = container.querySelector('.df-canvas');
    const svg = container.querySelector('.df-svg');
    const world = container.querySelector('.df-world');
    const edgesLayer = container.querySelector('.df-edges');
    const nodesLayer = container.querySelector('.df-nodes');
    const popover = container.querySelector('.df-popover');
    const SVG_NS = 'http://www.w3.org/2000/svg';

    // ---- Edges -------------------------------------------------------------
    const edgeEls = (flowMap.edges || []).map((e, idx) => {
      const bindings = bindingsByEdge.get(`${e.from}->${e.to}`) || [];
      const label = bindings.length
        ? bindings.map((b) => b.callerExpression).slice(0, 2).join(', ')
        : e.dispatchKind;
      const g = document.createElementNS(SVG_NS, 'g');
      g.setAttribute('class', `df-edge${e.isCycle ? ' df-edge-cycle' : ''}`);
      g.dataset.idx = String(idx);
      g.innerHTML = `
        <path class="df-edge-path" fill="none" marker-end="url(#df-arrow)" />
        <text class="df-edge-label" text-anchor="middle">${esc(trunc(label, 30))}</text>
        <title>${esc(`${flowMap.nodes[e.from]?.name || e.from} → ${flowMap.nodes[e.to]?.name || e.to}\nline ${e.callSiteLine} · ${e.dispatchKind} · ${e.confidence}${bindings.length ? `\nargs: ${bindings.map((b) => b.callerExpression).join(', ')}` : ''}`)}</title>`;
      edgesLayer.appendChild(g);
      return { edge: e, g, path: g.querySelector('path'), text: g.querySelector('text') };
    });

    function routeEdge(el) {
      const p1 = posMap.get(el.edge.from);
      const p2 = posMap.get(el.edge.to);
      if (!p1 || !p2) { el.g.style.display = 'none'; return; }
      let x1; let y1; let x2; let y2; let d;
      if (el.edge.from === el.edge.to) {
        x1 = p1.x + NODE_W; y1 = p1.y + NODE_H / 2;
        d = `M ${x1} ${y1} C ${x1 + 60} ${y1 - 70}, ${p1.x + NODE_W / 2} ${p1.y - 60}, ${p1.x + NODE_W / 2} ${p1.y}`;
        el.text.setAttribute('x', x1 + 30); el.text.setAttribute('y', p1.y - 30);
      } else {
        const forward = p2.x >= p1.x + NODE_W / 2;
        x1 = forward ? p1.x + NODE_W : p1.x; y1 = p1.y + NODE_H / 2;
        x2 = forward ? p2.x : p2.x + NODE_W; y2 = p2.y + NODE_H / 2;
        const dx = Math.max(40, Math.abs(x2 - x1) / 2) * (forward ? 1 : -1);
        d = `M ${x1} ${y1} C ${x1 + dx} ${y1}, ${x2 - dx} ${y2}, ${x2} ${y2}`;
        el.text.setAttribute('x', (x1 + x2) / 2); el.text.setAttribute('y', (y1 + y2) / 2 - 6);
      }
      el.path.setAttribute('d', d);
    }

    // ---- Nodes -------------------------------------------------------------
    const nodeEls = new Map();
    for (const n of Object.values(flowMap.nodes)) {
      const step = stepByNode.get(n.id);
      const rm = roleMeta(n.role);
      const sm = step ? STATUS_META[step.status] : null;
      const border = sm ? sm.color : rm.color;
      const timing = nodeTiming(n, step, exec, entryId);
      const { file } = splitPath(n.filePath);
      const locText = n.isUserCode ? `${trunc(file, 22)}:${n.line}` : 'external';

      const g = document.createElementNS(SVG_NS, 'g');
      g.setAttribute('class', `df-node${n.isUserCode ? '' : ' df-node-ext'}`);
      g.dataset.nid = n.id;
      g.innerHTML = `
        <rect class="df-node-box" width="${NODE_W}" height="${NODE_H}" rx="10" stroke="${border}" />
        <rect class="df-node-role" width="5" height="${NODE_H - 16}" x="0" y="8" rx="2" fill="${rm.color}" />
        <text class="df-node-title" x="14" y="22">${esc(trunc(n.name, 22))}${n.isAsync ? ' ⚡' : ''}</text>
        <text class="df-node-sub" x="14" y="40">${esc(trunc(`${n.ownerType || '<module>'} · ${rm.label}`, 32))}</text>
        <text class="df-node-loc" x="14" y="58">${esc(locText)}</text>
        <g class="df-node-time">
          <rect x="10" y="${NODE_H - 22}" width="${NODE_W - 20}" height="16" rx="8" fill="${timing.color}22" />
          <text x="18" y="${NODE_H - 10}" fill="${timing.color}">${esc(timing.text)}</text>
          ${sm ? `<text x="${NODE_W - 18}" y="${NODE_H - 10}" text-anchor="end" fill="${sm.color}">${esc(sm.label)}</text>` : ''}
          <title>${esc(timing.title)}</title>
        </g>
        <g class="df-loc-btn" data-nid="${esc(n.id)}">
          <rect x="${NODE_W - 32}" y="6" width="26" height="22" rx="6" />
          <text x="${NODE_W - 19}" y="21" text-anchor="middle">📍</text>
          <title>Show file / folder / line</title>
        </g>
        <title>${esc(`${n.name}\n${n.filePath}:${n.line}`)}</title>`;
      nodesLayer.appendChild(g);
      nodeEls.set(n.id, g);
    }

    function placeNode(id) {
      const p = posMap.get(id);
      const g = nodeEls.get(id);
      if (p && g) g.setAttribute('transform', `translate(${p.x} ${p.y})`);
    }

    function applyView() {
      world.setAttribute('transform', `translate(${vs.tx} ${vs.ty}) scale(${vs.k})`);
    }

    function highlightSelection() {
      for (const [id, g] of nodeEls.entries()) g.classList.toggle('selected', id === vs.selected);
      for (const el of edgeEls) {
        const on = el.edge.from === vs.selected || el.edge.to === vs.selected;
        el.g.classList.toggle('hi', on);
        el.path.setAttribute('marker-end', on ? 'url(#df-arrow-hi)' : 'url(#df-arrow)');
        if (on) edgesLayer.appendChild(el.g); // bring to front
      }
    }

    for (const id of nodeEls.keys()) placeNode(id);
    edgeEls.forEach(routeEdge);

    function fitView() {
      const rect = canvas.getBoundingClientRect();
      if (!rect.width || !rect.height || !posMap.size) return;
      let minX = Infinity; let minY = Infinity; let maxX = -Infinity; let maxY = -Infinity;
      for (const p of posMap.values()) {
        minX = Math.min(minX, p.x); minY = Math.min(minY, p.y);
        maxX = Math.max(maxX, p.x + NODE_W); maxY = Math.max(maxY, p.y + NODE_H);
      }
      const w = maxX - minX + PAD * 2;
      const h = maxY - minY + PAD * 2;
      vs.k = Math.max(0.25, Math.min(1.2, Math.min(rect.width / w, rect.height / h)));
      vs.tx = (rect.width - (maxX - minX) * vs.k) / 2 - minX * vs.k;
      vs.ty = (rect.height - (maxY - minY) * vs.k) / 2 - minY * vs.k;
      applyView();
    }

    function zoomAt(factor, cx, cy) {
      const k = Math.max(0.2, Math.min(2.5, vs.k * factor));
      const wx = (cx - vs.tx) / vs.k;
      const wy = (cy - vs.ty) / vs.k;
      vs.k = k;
      vs.tx = cx - wx * k;
      vs.ty = cy - wy * k;
      applyView();
      hidePopover();
    }

    // ---- Popover (source location) ------------------------------------------
    function hidePopover() { popover.classList.add('hidden'); popover.dataset.nid = ''; }

    function showLocation(nid) {
      const n = flowMap.nodes[nid];
      if (!n) return;
      if (popover.dataset.nid === nid && !popover.classList.contains('hidden')) { hidePopover(); return; }
      popover.dataset.nid = nid;
      popover.innerHTML = renderLocationHtml(n);
      popover.classList.remove('hidden');
      const p = posMap.get(nid);
      const rect = canvas.getBoundingClientRect();
      let left = vs.tx + (p.x + NODE_W) * vs.k + 8;
      let top = vs.ty + p.y * vs.k;
      const pw = popover.offsetWidth || 300;
      const ph = popover.offsetHeight || 200;
      if (left + pw > rect.width - 8) left = Math.max(8, vs.tx + p.x * vs.k - pw - 8);
      top = Math.max(8, Math.min(top, rect.height - ph - 8));
      popover.style.left = `${left}px`;
      popover.style.top = `${top}px`;
      wireLocationActions(popover, n);
    }

    popover.addEventListener('pointerdown', (ev) => ev.stopPropagation());
    popover.addEventListener('wheel', (ev) => ev.stopPropagation());

    // ---- Pointer interaction: drag nodes / pan background -------------------
    let drag = null;

    svg.addEventListener('pointerdown', (ev) => {
      if (ev.button !== 0) return;
      const locBtn = ev.target.closest('.df-loc-btn');
      if (locBtn) {
        ev.stopPropagation();
        showLocation(locBtn.dataset.nid);
        return;
      }
      const nodeG = ev.target.closest('.df-node');
      if (nodeG) {
        const id = nodeG.dataset.nid;
        const p = posMap.get(id);
        drag = { kind: 'node', id, sx: ev.clientX, sy: ev.clientY, ox: p.x, oy: p.y, moved: false };
        nodesLayer.appendChild(nodeG); // bring to front
      } else {
        drag = { kind: 'pan', sx: ev.clientX, sy: ev.clientY, ox: vs.tx, oy: vs.ty, moved: false };
        hidePopover();
      }
      svg.setPointerCapture(ev.pointerId);
    });

    svg.addEventListener('pointermove', (ev) => {
      if (!drag) return;
      const dx = ev.clientX - drag.sx;
      const dy = ev.clientY - drag.sy;
      if (!drag.moved && Math.hypot(dx, dy) < DRAG_THRESHOLD) return;
      if (!drag.moved) {
        drag.moved = true;
        canvas.classList.add(drag.kind === 'node' ? 'dragging-node' : 'panning');
        if (drag.kind === 'node') hidePopover();
      }
      if (drag.kind === 'node') {
        posMap.set(drag.id, { x: drag.ox + dx / vs.k, y: drag.oy + dy / vs.k });
        placeNode(drag.id);
        for (const el of edgeEls) if (el.edge.from === drag.id || el.edge.to === drag.id) routeEdge(el);
      } else {
        vs.tx = drag.ox + dx;
        vs.ty = drag.oy + dy;
        applyView();
      }
    });

    const endDrag = (ev) => {
      if (!drag) return;
      const d = drag;
      drag = null;
      canvas.classList.remove('dragging-node', 'panning');
      try { svg.releasePointerCapture(ev.pointerId); } catch (_) { /* already released */ }
      if (d.kind === 'node') {
        if (d.moved) {
          saveLayout(endpointId, posMap);
        } else {
          vs.selected = d.id;
          highlightSelection();
          inspectNode(d.id, flowMap, stepByNode, exec);
        }
      }
    };
    svg.addEventListener('pointerup', endDrag);
    svg.addEventListener('pointercancel', endDrag);

    svg.addEventListener('wheel', (ev) => {
      ev.preventDefault();
      const rect = svg.getBoundingClientRect();
      zoomAt(ev.deltaY < 0 ? 1.1 : 1 / 1.1, ev.clientX - rect.left, ev.clientY - rect.top);
    }, { passive: false });

    canvas.addEventListener('keydown', (ev) => { if (ev.key === 'Escape') hidePopover(); });

    container.querySelector('.df-toolbar').addEventListener('click', (ev) => {
      const btn = ev.target.closest('button[data-act]');
      if (!btn) return;
      const rect = canvas.getBoundingClientRect();
      const act = btn.dataset.act;
      if (act === 'zoom-in') zoomAt(1.2, rect.width / 2, rect.height / 2);
      else if (act === 'zoom-out') zoomAt(1 / 1.2, rect.width / 2, rect.height / 2);
      else if (act === 'fit') fitView();
      else if (act === 'reset') {
        localStorage.removeItem(`kafuu.layout.${endpointId}`);
        const auto = computeAutoLayout(flowMap);
        for (const [id, p] of auto.entries()) posMap.set(id, p);
        for (const id of nodeEls.keys()) placeNode(id);
        edgeEls.forEach(routeEdge);
        hidePopover();
        fitView();
      }
    });

    // Initial view: fit once per endpoint (the tab may be hidden, so defer until visible).
    applyView();
    highlightSelection();
    const ensureFitted = () => {
      if (vs.fitted) return true;
      const rect = canvas.getBoundingClientRect();
      if (!rect.width) return false;
      fitView();
      vs.fitted = true;
      return true;
    };
    if (!ensureFitted()) {
      const ro = new ResizeObserver(() => { if (ensureFitted()) ro.disconnect(); });
      ro.observe(canvas);
    }

    inspectNode(vs.selected, flowMap, stepByNode, exec);
  };

  // ---------------------------------------------------------------------------
  // Source location
  // ---------------------------------------------------------------------------

  function renderLocationHtml(n) {
    if (!n.isUserCode) {
      return `
        <div class="df-pop-head"><strong>${esc(n.name)}</strong><span class="badge">external</span></div>
        <div class="muted">External library / framework boundary — no workspace source.</div>
        ${n.namespaceOrModule ? `<div class="kv"><span>Module</span><code>${esc(n.namespaceOrModule)}</code></div>` : ''}
        ${n.ownerType ? `<div class="kv"><span>Type</span><code>${esc(n.ownerType)}</code></div>` : ''}`;
    }
    const { folder, file } = splitPath(n.filePath);
    const root = localStorage.getItem(ROOT_KEY) || '';
    const lines = n.endLine && n.endLine !== n.line ? `${n.line} – ${n.endLine}` : `${n.line}`;
    const vscodeHref = root
      ? `vscode://file/${encodeURI(`${root.replace(/\\/g, '/').replace(/\/+$/, '')}/${n.filePath}:${n.line}`)}`
      : '';
    return `
      <div class="df-pop-head"><strong>📍 ${esc(n.name)}</strong><button class="btn-icon df-pop-close" type="button" title="Close">&times;</button></div>
      <div class="kv"><span>📁 Folder</span><code>${esc(folder)}</code></div>
      <div class="kv"><span>📄 File</span><code>${esc(file)}</code></div>
      <div class="kv"><span>🔢 Line</span><code>${esc(lines)}</code></div>
      ${n.ownerType ? `<div class="kv"><span>🏷 Type</span><code>${esc(n.ownerType)}</code></div>` : ''}
      ${n.namespaceOrModule ? `<div class="kv"><span>📦 Namespace</span><code>${esc(n.namespaceOrModule)}</code></div>` : ''}
      <div class="df-pop-path mono">${esc(n.filePath)}:${n.line}</div>
      <div class="row-gap" style="margin-top:8px;">
        <button class="btn btn-sm" data-pop="copy" type="button">Copy path:line</button>
        ${vscodeHref ? `<a class="btn btn-secondary btn-sm" href="${esc(vscodeHref)}">Open in VS Code</a>` : ''}
        <button class="btn btn-secondary btn-sm" data-pop="root" type="button">${root ? 'Change root' : 'Set workspace root'}</button>
      </div>
      <div class="df-pop-root hidden">
        <input class="input" placeholder="Local workspace folder, e.g. D:\\Projects\\MyApi" value="${esc(root)}" />
        <button class="btn btn-sm" data-pop="save-root" type="button">Save</button>
      </div>`;
  }

  function wireLocationActions(box, n) {
    const close = box.querySelector('.df-pop-close');
    if (close) close.addEventListener('click', () => box.classList.add('hidden'));
    const copy = box.querySelector('[data-pop="copy"]');
    if (copy) copy.addEventListener('click', () => copyText(`${n.filePath}:${n.line}`, copy));
    const rootBtn = box.querySelector('[data-pop="root"]');
    if (rootBtn) rootBtn.addEventListener('click', () => box.querySelector('.df-pop-root').classList.toggle('hidden'));
    const save = box.querySelector('[data-pop="save-root"]');
    if (save) {
      save.addEventListener('click', () => {
        const val = box.querySelector('.df-pop-root input').value.trim();
        if (val) localStorage.setItem(ROOT_KEY, val); else localStorage.removeItem(ROOT_KEY);
        box.innerHTML = renderLocationHtml(n);
        wireLocationActions(box, n);
      });
    }
  }

  // ---------------------------------------------------------------------------
  // Friendly data rendering
  // ---------------------------------------------------------------------------

  /** Human-readable description of a `DataFlowOrigin` (handles snake/camel field names). */
  function originChip(o, flowMap) {
    if (!o || typeof o !== 'object') return `<span class="chip">${esc(String(o))}</span>`;
    const kind = o.sourceKind;
    switch (kind) {
      case 'httpPath':
        return `<span class="chip chip-http" title="Bound from the route path">🔗 Route <b>{${esc(o.param)}}</b></span>`;
      case 'httpQuery':
        return `<span class="chip chip-http" title="Bound from the query string">❓ Query <b>${esc(o.param)}</b></span>`;
      case 'httpHeader':
        return `<span class="chip chip-http" title="Bound from a request header">📨 Header <b>${esc(o.header)}</b></span>`;
      case 'httpBody': {
        const fp = pick(o, 'field_path', 'fieldPath');
        return `<span class="chip chip-http" title="Bound from the request body">📦 Body <b>${fp ? esc(fp) : '(whole body)'}</b></span>`;
      }
      case 'authClaim':
        return `<span class="chip chip-auth" title="Read from the authenticated user">🔐 Auth <b>${esc(o.expression)}</b></span>`;
      case 'nodeParam':
        return `<span class="chip" title="Comes from a parameter of the caller">↪ Param <b>${esc(pick(o, 'param_name', 'paramName'))}</b></span>`;
      case 'callReturn': {
        const from = pick(o, 'from_node_id', 'fromNodeId');
        const name = flowMap.nodes[from] ? flowMap.nodes[from].name : from;
        return `<span class="chip chip-call" title="${esc(from)}">↩ Return of <b>${esc(name)}()</b> · L${esc(pick(o, 'call_site_line', 'callSiteLine'))}</span>`;
      }
      case 'constructedDto': {
        const fields = pick(o, 'field_origins', 'fieldOrigins') || [];
        const inner = fields.map(([k, v]) => `<div class="dto-field"><code>${esc(k)}</code> ← ${originChip(v, flowMap)}</div>`).join('');
        return `<div class="chip-dto"><span class="chip chip-dto-head">🧱 new <b>${esc(pick(o, 'dto_name', 'dtoName'))}</b>(…)</span>${inner}</div>`;
      }
      case 'literal':
        return `<span class="chip chip-lit" title="Literal value">✎ <b>${esc(o.preview)}</b></span>`;
      case 'unknown':
        return `<span class="chip chip-unknown" title="Unresolved expression">∿ <code>${esc(o.expression)}</code></span>`;
      default:
        return `<span class="chip">${esc(kind || JSON.stringify(o))}</span>`;
    }
  }

  /** Inline value preview used in friendly tables. */
  function valuePreview(v) {
    if (v === null || v === undefined) return '<span class="jv-null">null</span>';
    if (typeof v === 'string') return `<span class="jv-str">"${esc(trunc(v, 80))}"</span>`;
    if (typeof v === 'number') return `<span class="jv-num">${v}</span>`;
    if (typeof v === 'boolean') return `<span class="jv-bool">${v}</span>`;
    return jsonTree(v, 1);
  }

  /** Collapsible, colour-coded JSON tree. */
  function jsonTree(value, openDepth = 2, key = null, depth = 0) {
    const keyHtml = key !== null ? `<span class="jv-key">${esc(key)}</span><span class="jv-punc">: </span>` : '';
    if (value === null || typeof value !== 'object') {
      let cls = 'jv-null'; let txt = 'null';
      if (typeof value === 'string') { cls = 'jv-str'; txt = `"${value}"`; }
      else if (typeof value === 'number') { cls = 'jv-num'; txt = String(value); }
      else if (typeof value === 'boolean') { cls = 'jv-bool'; txt = String(value); }
      else if (value === undefined) { txt = 'undefined'; }
      return `<div class="jv-row">${keyHtml}<span class="${cls}">${esc(txt)}</span></div>`;
    }
    const isArr = Array.isArray(value);
    const entries = isArr ? value.map((v, i) => [i, v]) : Object.entries(value);
    const summary = isArr ? `[ ${entries.length} item${entries.length === 1 ? '' : 's'} ]` : `{ ${entries.length} key${entries.length === 1 ? '' : 's'} }`;
    if (!entries.length) return `<div class="jv-row">${keyHtml}<span class="jv-punc">${isArr ? '[]' : '{}'}</span></div>`;
    const children = entries.map(([k, v]) => jsonTree(v, openDepth, k, depth + 1)).join('');
    return `<details class="jv-node" ${depth < openDepth ? 'open' : ''}>
      <summary>${keyHtml}<span class="jv-summary">${summary}</span></summary>
      <div class="jv-children">${children}</div>
    </details>`;
  }

  function section(title, body, extra = '') {
    return `<div class="insp-section"><div class="insp-title">${title}${extra}</div>${body}</div>`;
  }

  // ---------------------------------------------------------------------------
  // Node inspector
  // ---------------------------------------------------------------------------

  let inspectToken = 0;

  async function inspectNode(nodeId, flowMap, stepByNode, exec) {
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

    // Raw JSON bundle shown in the JSON / Raw views.
    const bundle = {
      node,
      dataFlow: nf || null,
      liveStep: step,
      callers: incoming,
      calls: outgoing,
      argumentBindings: edgeBindings.filter((b) => b.fromNodeId === nodeId || b.toNodeId === nodeId),
    };
    if (nodeId === flowMap.endpoint.entryNodeId) bundle.entryBindings = (flowMap.dataFlow && flowMap.dataFlow.entryBindings) || [];

    // ---- Overview: signature & parameters
    const originsByParam = new Map((nf && nf.incomingParamOrigins) || []);
    const entryOrigins = nodeId === flowMap.endpoint.entryNodeId
      ? new Map(((flowMap.dataFlow && flowMap.dataFlow.entryBindings) || []).map(([k, o]) => [k, [o]]))
      : new Map();
    const paramNames = new Set([...(node.inputs || []).map((p) => p.name), ...originsByParam.keys(), ...entryOrigins.keys()]);
    const inputsByName = new Map((node.inputs || []).map((p) => [p.name, p]));

    const signature = `${node.ownerType ? `<span class="sig-owner">${esc(node.ownerType)}</span>.` : ''}<span class="sig-name">${esc(node.name)}</span>(${(node.inputs || [])
      .map((p) => `<span class="sig-param">${p.isVariadic ? '...' : ''}${esc(p.name)}${p.isOptional ? '?' : ''}</span>: <span class="sig-type">${esc(p.typeName)}</span>`)
      .join(', ')})${node.returnType ? ` → <span class="sig-type">${esc(node.returnType)}</span>` : ''}`;

    const paramRows = [...paramNames].map((name) => {
      const info = inputsByName.get(name);
      const origins = originsByParam.get(name) || entryOrigins.get(name) || [];
      const live = step && step.resolvedInputs && Object.prototype.hasOwnProperty.call(step.resolvedInputs, name)
        ? valuePreview(step.resolvedInputs[name])
        : '<span class="muted">—</span>';
      return `<tr>
        <td><code>${esc(name)}</code>${info && info.isOptional ? ' <span class="muted">opt</span>' : ''}</td>
        <td class="muted">${esc(info ? info.typeName : '')}</td>
        <td>${origins.length ? origins.map((o) => originChip(o, flowMap)).join(' ') : '<span class="muted">untraced</span>'}</td>
        ${exec ? `<td>${live}</td>` : ''}
      </tr>`;
    }).join('');
    const paramsHtml = paramRows
      ? `<table class="insp-table"><thead><tr><th>Param</th><th>Type</th><th>Comes from</th>${exec ? '<th>Live value</th>' : ''}</tr></thead><tbody>${paramRows}</tbody></table>`
      : '<p class="muted">No parameters.</p>';

    const callRow = (e, otherId, dir) => {
      const other = flowMap.nodes[otherId];
      const binds = edgeBindings.filter((b) => (dir === 'out' ? b.fromNodeId === nodeId && b.toNodeId === otherId : b.fromNodeId === otherId && b.toNodeId === nodeId));
      return `<div class="call-row" data-goto="${esc(otherId)}" title="Inspect ${esc(other ? other.name : otherId)}">
        <div class="row-between">
          <span><span class="call-dot" style="background:${roleMeta(other && other.role).color}"></span><b>${esc(other ? other.name : otherId)}</b> <span class="muted">${esc(other && other.ownerType ? other.ownerType : '')}</span></span>
          <span class="muted">L${e.callSiteLine}</span>
        </div>
        <div class="row-gap" style="margin-top:4px;">
          <span class="tag">${esc(e.dispatchKind)}</span>
          <span class="tag tag-${esc(e.confidence)}">${esc(e.confidence)}</span>
          ${e.isCycle ? '<span class="tag tag-cycle">cycle</span>' : ''}
        </div>
        ${binds.length ? `<div class="call-binds">${binds.map((b) => `<div><code>${esc(b.callerExpression)}</code> → <code>${esc(b.calleeParamName || `arg${b.argIndex}`)}</code>${b.calleeParamType ? ` <span class="muted">${esc(b.calleeParamType)}</span>` : ''}</div>`).join('')}</div>` : ''}
      </div>`;
    };

    const outHtml = outgoing.length ? outgoing.map((e) => callRow(e, e.to, 'out')).join('') : '<p class="muted">Calls nothing (leaf).</p>';
    const inHtml = incoming.length ? incoming.map((e) => callRow(e, e.from, 'in')).join('') : '<p class="muted">No callers (entry point).</p>';

    const returnsHtml = nf && nf.returnOrigins && nf.returnOrigins.length
      ? nf.returnOrigins.map((o) => originChip(o, flowMap)).join(' ')
      : '<span class="muted">Not traced.</span>';
    const transformsHtml = nf && nf.transformations && nf.transformations.length
      ? `<ul class="insp-list">${nf.transformations.map((t) => `<li>${esc(t)}</li>`).join('')}</ul>`
      : '';

    const outputHtml = step && step.projectedOutput !== undefined && step.projectedOutput !== null
      ? section('Response Output', `<div class="json-view">${jsonTree(step.projectedOutput, 2)}</div>`)
      : '';

    const overviewHtml = `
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
          <h4 class="insp-name">${esc(node.name)}</h4>
          <span class="badge" style="border-color:${rm.color};color:${rm.color};">${esc(rm.label)}</span>
        </div>
        <div class="row-gap" style="margin:6px 0;">
          ${node.isAsync ? '<span class="tag">async</span>' : ''}
          <span class="tag">${node.isUserCode ? 'user code' : 'external'}</span>
          ${sm ? `<span class="tag" style="color:${sm.color};border-color:${sm.color};">${esc(sm.label)}</span>` : ''}
          <span class="tag" style="color:${timing.color};border-color:${timing.color};" title="${esc(timing.title)}">${esc(timing.text)}</span>
          <span id="blast-badge"></span>
        </div>
        ${node.isUserCode ? `
          <div class="insp-loc">
            <div class="insp-loc-grid">
              <span>📁</span><code title="Folder">${esc(folder)}</code>
              <span>📄</span><code title="File">${esc(file)}</code>
              <span>🔢</span><code title="Line">${node.line}${node.endLine && node.endLine !== node.line ? ` – ${node.endLine}` : ''}</code>
            </div>
            <button class="btn btn-secondary btn-sm" data-insp="copy-loc" type="button">Copy path:line</button>
          </div>` : '<div class="muted">External / framework boundary</div>'}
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
        <pre class="pre-code">${esc(rawText)}</pre>
      </div>
    `;

    // ---- Wire inspector interactions
    panel.querySelectorAll('.insp-tab').forEach((t) => {
      t.addEventListener('click', () => {
        panel.querySelectorAll('.insp-tab').forEach((b) => b.classList.toggle('active', b === t));
        panel.querySelectorAll('.insp-view').forEach((v) => v.classList.toggle('hidden', v.dataset.view !== t.dataset.view));
      });
    });
    panel.querySelectorAll('[data-insp="copy-json"]').forEach((b) => b.addEventListener('click', () => copyText(rawText, b)));
    const copyLoc = panel.querySelector('[data-insp="copy-loc"]');
    if (copyLoc) copyLoc.addEventListener('click', () => copyText(`${node.filePath}:${node.line}`, copyLoc));
    const expand = panel.querySelector('[data-insp="expand"]');
    if (expand) expand.addEventListener('click', () => panel.querySelectorAll('[data-view="tree"] details').forEach((d) => { d.open = true; }));
    const collapse = panel.querySelector('[data-insp="collapse"]');
    if (collapse) collapse.addEventListener('click', () => panel.querySelectorAll('[data-view="tree"] details').forEach((d) => { d.open = false; }));
    panel.querySelectorAll('.call-row[data-goto]').forEach((row) => {
      row.addEventListener('click', () => {
        const target = document.querySelector(`#tab-dataflow .df-node[data-nid="${CSS.escape(row.dataset.goto)}"]`);
        const vs = viewState.get(flowMap.endpoint.endpointId);
        if (vs) vs.selected = row.dataset.goto;
        document.querySelectorAll('#tab-dataflow .df-node').forEach((g) => g.classList.toggle('selected', g === target));
        document.querySelectorAll('#tab-dataflow .df-edge').forEach((g) => g.classList.remove('hi'));
        inspectNode(row.dataset.goto, flowMap, stepByNode, exec);
      });
    });

    // ---- Async: blast radius + source snippet
    const snippetBox = () => (token === inspectToken ? document.getElementById('snippet-box') : null);
    if (node.isUserCode && node.filePath) {
      window.rpcCall('map/affectedEndpoints', { filePath: node.filePath, line: node.line })
        .then((affected) => {
          const el = token === inspectToken ? document.getElementById('blast-badge') : null;
          if (el) el.innerHTML = `<span class="tag" title="Endpoints affected by changing this code">💥 Blast radius: ${affected.length}</span>`;
        })
        .catch(() => {});
      try {
        const snip = await window.rpcCall('source/getSnippet', { filePath: node.filePath, line: node.line, contextLines: 8 });
        const box = snippetBox();
        if (!box) return;
        box.classList.remove('muted');
        box.innerHTML = `<div class="code-view">${snip.lines.map((l) => `<div class="code-line${l.isTarget ? ' target' : ''}"><span class="code-ln">${l.lineNumber}</span><span class="code-txt">${esc(l.text) || ' '}</span></div>`).join('')}</div>`;
      } catch (err) {
        const box = snippetBox();
        if (box) box.innerHTML = `<p class="muted">${esc(err.message)}</p>`;
      }
    } else {
      const box = snippetBox();
      if (box) box.innerHTML = '<p class="muted">External library node (no workspace source).</p>';
    }
  }
})();
