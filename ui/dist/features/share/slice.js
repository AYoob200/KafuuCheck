export const shareInitialState = {
  status: { active: false },
  loading: false,
  error: null,
};

export function setShareStatus(status) {
  return { type: 'share/setStatus', payload: status };
}

export function setShareLoading(loading) {
  return { type: 'share/setLoading', payload: Boolean(loading) };
}

export function setShareError(error) {
  return { type: 'share/setError', payload: error };
}

export function shareReducer(state = shareInitialState, action) {
  switch (action.type) {
    case 'share/setStatus':
      return { ...state, status: action.payload || { active: false }, loading: false, error: null };
    case 'share/setLoading':
      return { ...state, loading: action.payload, error: action.payload ? null : state.error };
    case 'share/setError':
      return { ...state, loading: false, error: action.payload };
    default:
      return state;
  }
}
