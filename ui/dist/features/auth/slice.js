export const authInitialState = {
  type: 'none',
};

export function setAuth(authConfig) {
  return { type: 'auth/set', payload: authConfig };
}

export function clearAuth() {
  return { type: 'auth/clear' };
}

export function authReducer(state = authInitialState, action) {
  switch (action.type) {
    case 'auth/set':
      return { ...action.payload };
    case 'auth/clear':
      return authInitialState;
    default:
      return state;
  }
}
