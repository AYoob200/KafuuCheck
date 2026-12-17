export const workspaceInitialState = {
  version: null,
  activeTab: 'console',
  baseUrl: '',
  statusText: 'Connecting...',
};

export function setVersion(version) {
  return { type: 'workspace/setVersion', payload: version };
}

export function setStatusText(text) {
  return { type: 'workspace/setStatus', payload: text };
}

export function setActiveTab(tab) {
  return { type: 'workspace/setActiveTab', payload: tab };
}

export function setBaseUrl(baseUrl) {
  return { type: 'workspace/setBaseUrl', payload: baseUrl };
}

export function workspaceReducer(state = workspaceInitialState, action) {
  switch (action.type) {
    case 'workspace/setVersion':
      return state.version === action.payload ? state : { ...state, version: action.payload };
    case 'workspace/setStatus':
      return state.statusText === action.payload ? state : { ...state, statusText: action.payload };
    case 'workspace/setActiveTab':
      return state.activeTab === action.payload ? state : { ...state, activeTab: action.payload };
    case 'workspace/setBaseUrl':
      return state.baseUrl === action.payload ? state : { ...state, baseUrl: action.payload };
    default:
      return state;
  }
}
