import { copyText, escHtml, formatMs, splitPath, trunc } from '../../core/dom.js';
import { rpcCall } from '../../core/rpc.js';
import { openModal } from '../modal/slice.js';
import { inspectNode } from './inspector.js';
import { computeAutoLayout, DRAG_THRESHOLD, loadLayout, NODE_H, NODE_W, PAD, saveLayout } from './layout.js';
import { renderLocationHtml, wireLocationActions } from './location.js';
import { selectDataFlowNode, setHideUnreached } from './slice.js';
import { nodeTiming, roleMeta, STATUS_META, traceModeMeta } from './timing.js';

export function mountDataFlowFeature(store) {
  const container = document.getElementById('tab-dataflow');
  const viewState = new Map();

  let currentContext = null;

  store.subscribeSelector(
    (s) => ({
      flowMap: s.endpoints.currentFlowMap,
      lastExecution: s.console.lastExecution,
      hideUnreached: s.dataflow.hideUnreached,
    }),
    ({ flowMap, lastExecution, hideUnreached }) => {
      renderGraph(flowMap, lastExecution, hideUnreached);
    },
    { immediate: true },
  );

  store.subscribeSelector(
    (s) => s.dataflow.selectedNodeId,
    (selectedNodeId) => {
      if (!currentContext || !selectedNodeId) return;
      const { flowMap, stepByNode, exec, nodeEls, edgeEls, edgesLayer, vs } = currentContext;
      if (!flowMap.nodes[selectedNodeId]) return;
      vs.selected = selectedNodeId;
      for (const [id, g] of nodeEls.entries()) g.classList.toggle('selected', id === selectedNodeId);
      for (const el of edgeEls) {
        const on = el.edge.from === selectedNodeId || el.edge.to === selectedNodeId;
        el.g.classList.toggle('hi', on);
        el.path.setAttribute('marker-end', on ? 'url(#df-arrow-hi)' : 'url(#df-arrow)');
        if (on) edgesLayer.appendChild(el.g);
      }
      inspectNode({
        nodeId: selectedNodeId,
        flowMap,
        stepByNode,
        exec,
        onSelectNode: (nid) => store.dispatch(selectDataFlowNode(nid)),
      });
    },
  );

  async function openTelemetrySetupModal() {
    let status = {
      otlpEndpoint: `${window.location.origin}/v1/traces`,
      customEndpoint: `${window.location.origin}/telemetry/spans`,
      retainedTraces: 0,
      totalSpansIngested: 0,
    };
    try {
      status = await rpcCall('telemetry/status', {});
    } catch (_) {
      /* fallback to origin URL */
    }

    const envLine = `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT=${status.otlpEndpoint}`;
    const dotnetSnippet = `// Program.cs (ASP.NET Core)\nbuilder.Services.AddOpenTelemetry().WithTracing(t => t\n  .AddAspNetCoreInstrumentation()\n  .AddSource("MyApp.*")\n  .AddOtlpExporter(o => {\n    o.Endpoint = new Uri("${status.otlpEndpoint}");\n    o.Protocol = OpenTelemetry.Exporter.OtlpExportProtocol.HttpProtobuf;\n  }));`;
    const serverTimingSnippet = `// Zero-SDK Alternative: return W3C Server-Timing header from your API\nServer-Timing: FindByIdAsync;dur=14.5, GetById;dur=19.2`;

    store.dispatch(
      openModal({
        title: 'Exact Per-Function Timing Setup (OTLP / Server-Timing)',
        contentHtml: `
          <div class="card">
            <div class="row-between" style="margin-bottom:8px;">
              <strong>Built-in Local OTLP/HTTP JSON Collector</strong>
              <span class="badge badge-ok">${status.retainedTraces} traces · ${status.totalSpansIngested} spans</span>
            </div>
            <p class="muted">Point your local backend's OpenTelemetry HTTP/JSON exporter at this endpoint (no Jaeger or external collector needed):</p>
            <div class="share-url-box">
              <input class="input" type="text" readonly value="${escHtml(envLine)}" />
              <button id="btn-copy-otlp-env" class="btn btn-sm" type="button">Copy Env</button>
            </div>
            <h4 style="margin-top:12px;">ASP.NET Core / OpenTelemetry</h4>
            <pre class="pre-code">${escHtml(dotnetSnippet)}</pre>
            <h4 style="margin-top:12px;">Lightweight Server-Timing Header (Any Language)</h4>
            <pre class="pre-code">${escHtml(serverTimingSnippet)}</pre>
          </div>
        `,
        onMount: (bodyEl) => {
          bodyEl.querySelector('#btn-copy-otlp-env').addEventListener('click', (e) => {
            copyText(envLine, e.target);
          });
        },
      }),
    );
  }

  function renderGraph(flowMap, lastExecution, hideUnreached) {
    currentContext = null;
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

    if (!viewState.has(endpointId)) {
      viewState.set(endpointId, { tx: 0, ty: 0, k: 1, selected: entryId, fitted: false });
    }
    const vs = viewState.get(endpointId);
    const storeSelected = store.getState().dataflow.selectedNodeId;
    if (storeSelected && flowMap.nodes[storeSelected]) vs.selected = storeSelected;
    if (!flowMap.nodes[vs.selected]) vs.selected = entryId;

    const posMap = computeAutoLayout(flowMap);
    const saved = loadLayout(endpointId);
    for (const [id, p] of Object.entries(saved)) {
      if (posMap.has(id)) posMap.set(id, { x: p.x, y: p.y });
    }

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
          <h4>Failure Pinpoint · ${escHtml(pinpoint.stage)}</h4>
          <div>${escHtml(pinpoint.reason)}</div>
          ${pinpoint.filePath ? `<div class="muted mono" style="margin-top:4px;">${escHtml(pinpoint.filePath)}:${pinpoint.line || 1}</div>` : ''}
        </div>`
      : '';

    const totalNodes = Object.keys(flowMap.nodes).length;
    const visibleNodeIds = new Set();
    for (const n of Object.values(flowMap.nodes)) {
      const step = stepByNode.get(n.id);
      const isHidden =
        hideUnreached && exec && n.id !== entryId && step && step.status === 'notReached';
      if (!isHidden) visibleNodeIds.add(n.id);
    }
    const hiddenCount = totalNodes - visibleNodeIds.size;
    const visibleEdges = (flowMap.edges || []).filter(
      (e) => visibleNodeIds.has(e.from) && visibleNodeIds.has(e.to),
    );
    const tm = traceModeMeta(trace);

    const execBadge = exec
      ? `<span class="badge ${exec.statusCode < 400 ? 'badge-ok' : 'badge-warn'}">Last run: ${exec.statusCode} ${escHtml(exec.statusText || '')} · ${formatMs(exec.durationMs)}</span>
         <span class="badge ${tm.badgeClass}" title="${escHtml(tm.title)}">${escHtml(tm.label)}</span>`
      : '<span class="badge" title="Execute the request in Try It Out">Not executed yet</span>';

    const hideToggleLabel =
      hideUnreached && exec && hiddenCount > 0
        ? `Hide Unreached (${visibleNodeIds.size} shown · ${hiddenCount} hidden)`
        : 'Hide Unreached';

    container.innerHTML = `
      ${pinpointHtml}
      <div class="card row-between df-toolbar">
        <div class="row-gap">
          <span class="badge">Nodes: ${visibleNodeIds.size}/${totalNodes}</span>
          <span class="badge">Edges: ${visibleEdges.length}</span>
          <span class="badge">Exact confidence: ${exactPct === null ? 'n/a' : `${exactPct}%`}</span>
          <span class="badge">Entry inputs: ${entryOrigins.length}</span>
          ${execBadge}
        </div>
        <div class="row-gap">
          <button class="btn btn-secondary btn-sm${hideUnreached ? ' df-toggle-active' : ''}" data-act="toggle-hide-unreached" type="button" title="Hide nodes and branches not reached during the last execution">${escHtml(hideToggleLabel)}</button>
          <button class="btn btn-secondary btn-sm" data-act="telemetry-setup" type="button" title="Configure OTLP or Server-Timing for exact per-function timing">⏱ Timing Setup</button>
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

    const edgeEls = visibleEdges.map((e, idx) => {
      const bindings = bindingsByEdge.get(`${e.from}->${e.to}`) || [];
      const label = bindings.length
        ? bindings.map((b) => b.callerExpression).slice(0, 2).join(', ')
        : e.dispatchKind;
      const g = document.createElementNS(SVG_NS, 'g');
      g.setAttribute('class', `df-edge${e.isCycle ? ' df-edge-cycle' : ''}`);
      g.dataset.idx = String(idx);
      g.innerHTML = `
        <path class="df-edge-path" fill="none" marker-end="url(#df-arrow)" />
        <text class="df-edge-label" text-anchor="middle">${escHtml(trunc(label, 30))}</text>
        <title>${escHtml(`${flowMap.nodes[e.from]?.name || e.from} → ${flowMap.nodes[e.to]?.name || e.to}\nline ${e.callSiteLine} · ${e.dispatchKind} · ${e.confidence}${bindings.length ? `\nargs: ${bindings.map((b) => b.callerExpression).join(', ')}` : ''}`)}</title>`;
      edgesLayer.appendChild(g);
      return { edge: e, g, path: g.querySelector('path'), text: g.querySelector('text') };
    });

    function routeEdge(el) {
      const p1 = posMap.get(el.edge.from);
      const p2 = posMap.get(el.edge.to);
      if (!p1 || !p2) {
        el.g.style.display = 'none';
        return;
      }
      let x1;
      let y1;
      let x2;
      let y2;
      let d;
      if (el.edge.from === el.edge.to) {
        x1 = p1.x + NODE_W;
        y1 = p1.y + NODE_H / 2;
        d = `M ${x1} ${y1} C ${x1 + 60} ${y1 - 70}, ${p1.x + NODE_W / 2} ${p1.y - 60}, ${p1.x + NODE_W / 2} ${p1.y}`;
        el.text.setAttribute('x', x1 + 30);
        el.text.setAttribute('y', p1.y - 30);
      } else {
        const forward = p2.x >= p1.x + NODE_W / 2;
        x1 = forward ? p1.x + NODE_W : p1.x;
        y1 = p1.y + NODE_H / 2;
        x2 = forward ? p2.x : p2.x + NODE_W;
        y2 = p2.y + NODE_H / 2;
        const dx = Math.max(40, Math.abs(x2 - x1) / 2) * (forward ? 1 : -1);
        d = `M ${x1} ${y1} C ${x1 + dx} ${y1}, ${x2 - dx} ${y2}, ${x2} ${y2}`;
        el.text.setAttribute('x', (x1 + x2) / 2);
        el.text.setAttribute('y', (y1 + y2) / 2 - 6);
      }
      el.path.setAttribute('d', d);
    }

    const nodeEls = new Map();
    for (const n of Object.values(flowMap.nodes)) {
      if (!visibleNodeIds.has(n.id)) continue;
      const step = stepByNode.get(n.id);
      const rm = roleMeta(n.role);
      const sm = step ? STATUS_META[step.status] : null;
      const border = sm ? sm.color : rm.color;
      const timing = nodeTiming(n, step, exec, entryId);
      const { file } = splitPath(n.filePath);
      const locText = n.isUserCode ? `${trunc(file, 22)}:${n.line}` : 'external';
      const orderPrefix = step && step.executionOrder != null ? `#${step.executionOrder} ` : '';
      const rightLabel =
        step && step.branchOutcome ? step.branchOutcome : sm ? sm.label : '';
      const barWidth =
        timing.pct !== null ? Math.max(4, Math.round(((NODE_W - 20) * timing.pct) / 100)) : 0;

      const g = document.createElementNS(SVG_NS, 'g');
      g.setAttribute('class', `df-node${n.isUserCode ? '' : ' df-node-ext'}`);
      g.dataset.nid = n.id;
      g.innerHTML = `
        <rect class="df-node-box" width="${NODE_W}" height="${NODE_H}" rx="10" stroke="${border}" />
        <rect class="df-node-role" width="5" height="${NODE_H - 16}" x="0" y="8" rx="2" fill="${rm.color}" />
        <text class="df-node-title" x="14" y="22">${escHtml(trunc(`${orderPrefix}${n.name}`, 22))}${n.isAsync ? ' ⚡' : ''}</text>
        <text class="df-node-sub" x="14" y="40">${escHtml(trunc(`${n.ownerType || '<module>'} · ${rm.label}`, 32))}</text>
        <text class="df-node-loc" x="14" y="58">${escHtml(locText)}</text>
        <g class="df-node-time">
          <rect x="10" y="${NODE_H - 22}" width="${NODE_W - 20}" height="16" rx="8" fill="${timing.color}22" />
          ${barWidth > 0 ? `<rect x="10" y="${NODE_H - 22}" width="${barWidth}" height="16" rx="8" fill="${timing.color}44" />` : ''}
          <text x="18" y="${NODE_H - 10}" fill="${timing.color}">${escHtml(timing.text)}</text>
          ${rightLabel ? `<text x="${NODE_W - 18}" y="${NODE_H - 10}" text-anchor="end" fill="${sm ? sm.color : timing.color}">${escHtml(trunc(rightLabel, 14))}</text>` : ''}
          <title>${escHtml(timing.title)}</title>
        </g>
        <g class="df-loc-btn" data-nid="${escHtml(n.id)}">
          <rect x="${NODE_W - 32}" y="6" width="26" height="22" rx="6" />
          <text x="${NODE_W - 19}" y="21" text-anchor="middle">📍</text>
          <title>Show file / folder / line</title>
        </g>
        <title>${escHtml(`${n.name}\n${n.filePath}:${n.line}`)}</title>`;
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
        if (on) edgesLayer.appendChild(el.g);
      }
    }

    for (const id of nodeEls.keys()) placeNode(id);
    edgeEls.forEach(routeEdge);

    function fitView() {
      const rect = canvas.getBoundingClientRect();
      if (!rect.width || !rect.height || !posMap.size) return;
      let minX = Infinity;
      let minY = Infinity;
      let maxX = -Infinity;
      let maxY = -Infinity;
      for (const p of posMap.values()) {
        minX = Math.min(minX, p.x);
        minY = Math.min(minY, p.y);
        maxX = Math.max(maxX, p.x + NODE_W);
        maxY = Math.max(maxY, p.y + NODE_H);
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

    function hidePopover() {
      popover.classList.add('hidden');
      popover.dataset.nid = '';
    }

    function showLocation(nid) {
      const n = flowMap.nodes[nid];
      if (!n) return;
      if (popover.dataset.nid === nid && !popover.classList.contains('hidden')) {
        hidePopover();
        return;
      }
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
        nodesLayer.appendChild(nodeG);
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
      try {
        svg.releasePointerCapture(ev.pointerId);
      } catch (_) {
        /* already released */
      }
      if (d.kind === 'node') {
        if (d.moved) {
          saveLayout(endpointId, posMap);
        } else {
          store.dispatch(selectDataFlowNode(d.id));
        }
      }
    };

    svg.addEventListener('pointerup', endDrag);
    svg.addEventListener('pointercancel', endDrag);

    svg.addEventListener(
      'wheel',
      (ev) => {
        ev.preventDefault();
        const rect = svg.getBoundingClientRect();
        zoomAt(ev.deltaY < 0 ? 1.1 : 1 / 1.1, ev.clientX - rect.left, ev.clientY - rect.top);
      },
      { passive: false },
    );

    canvas.addEventListener('keydown', (ev) => {
      if (ev.key === 'Escape') hidePopover();
    });

    container.querySelector('.df-toolbar').addEventListener('click', (ev) => {
      const btn = ev.target.closest('button[data-act]');
      if (!btn) return;
      const rect = canvas.getBoundingClientRect();
      const act = btn.dataset.act;
      if (act === 'toggle-hide-unreached') {
        store.dispatch(setHideUnreached(!store.getState().dataflow.hideUnreached));
      } else if (act === 'telemetry-setup') {
        openTelemetrySetupModal();
      } else if (act === 'zoom-in') zoomAt(1.2, rect.width / 2, rect.height / 2);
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

    currentContext = { flowMap, stepByNode, exec, nodeEls, edgeEls, edgesLayer, vs };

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
      const ro = new ResizeObserver(() => {
        if (ensureFitted()) ro.disconnect();
      });
      ro.observe(canvas);
    }

    inspectNode({
      nodeId: vs.selected,
      flowMap,
      stepByNode,
      exec,
      onSelectNode: (nid) => store.dispatch(selectDataFlowNode(nid)),
    });
  }
}
