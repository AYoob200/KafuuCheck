export const NODE_W = 230;
export const NODE_H = 88;
export const COL_W = 300;
export const ROW_H = 116;
export const PAD = 30;
export const DRAG_THRESHOLD = 4;

export function loadLayout(endpointId) {
  try {
    return JSON.parse(localStorage.getItem(`kafuu.layout.${endpointId}`) || '{}');
  } catch (_) {
    return {};
  }
}

export function saveLayout(endpointId, posMap) {
  try {
    const obj = {};
    for (const [id, p] of posMap.entries()) {
      obj[id] = { x: Math.round(p.x), y: Math.round(p.y) };
    }
    localStorage.setItem(`kafuu.layout.${endpointId}`, JSON.stringify(obj));
  } catch (_) {
    /* storage unavailable */
  }
}

export function computeAutoLayout(flowMap) {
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
    nodes.sort((a, b) => (b.isUserCode - a.isUserCode) || a.name.localeCompare(b.name));
    nodes.forEach((n, i) => pos.set(n.id, { x: PAD + d * COL_W, y: PAD + i * ROW_H }));
  }
  return pos;
}
