export const endpointsInitialState = {
  items: [],
  searchQuery: '',
  methodFilter: '',
  selectedId: null,
  currentSpec: null,
  currentFlowMap: null,
};

export function setEndpointList(items) {
  return { type: 'endpoints/setList', payload: items };
}

export function setSearchQuery(query) {
  return { type: 'endpoints/setSearch', payload: query };
}

export function setMethodFilter(method) {
  return { type: 'endpoints/setMethodFilter', payload: method };
}

export function selectEndpointStart(endpointId) {
  return { type: 'endpoints/selectStart', payload: endpointId };
}

export function selectEndpointLoaded(spec, flowMap) {
  return { type: 'endpoints/selectLoaded', payload: { spec, flowMap } };
}

export function endpointsReducer(state = endpointsInitialState, action) {
  switch (action.type) {
    case 'endpoints/setList':
      return { ...state, items: action.payload || [] };
    case 'endpoints/setSearch':
      return state.searchQuery === action.payload ? state : { ...state, searchQuery: action.payload };
    case 'endpoints/setMethodFilter':
      return state.methodFilter === action.payload
        ? state
        : { ...state, methodFilter: action.payload };
    case 'endpoints/selectStart':
      return { ...state, selectedId: action.payload };
    case 'endpoints/selectLoaded':
      return {
        ...state,
        currentSpec: action.payload.spec,
        currentFlowMap: action.payload.flowMap,
      };
    default:
      return state;
  }
}
