export const dataflowInitialState = {
  selectedNodeId: null,
  hideUnreached: false,
};

export function selectDataFlowNode(nodeId) {
  return { type: 'dataflow/selectNode', payload: nodeId };
}

export function setHideUnreached(flag) {
  return { type: 'dataflow/setHideUnreached', payload: Boolean(flag) };
}

export function dataflowReducer(state = dataflowInitialState, action) {
  switch (action.type) {
    case 'endpoints/selectLoaded':
      return {
        ...state,
        selectedNodeId: action.payload?.flowMap?.endpoint?.entryNodeId || null,
      };
    case 'dataflow/selectNode':
      return state.selectedNodeId === action.payload
        ? state
        : { ...state, selectedNodeId: action.payload };
    case 'dataflow/setHideUnreached':
      return state.hideUnreached === action.payload
        ? state
        : { ...state, hideUnreached: action.payload };
    default:
      return state;
  }
}
