export const consoleInitialState = {
  executing: false,
  lastExecution: null,
  lastError: null,
  maskSecretsInCurl: true,
};

export function executeStart() {
  return { type: 'console/executeStart' };
}

export function executeSuccess(result) {
  return { type: 'console/executeSuccess', payload: result };
}

export function executeError(message) {
  return { type: 'console/executeError', payload: message };
}

export function setMaskSecretsInCurl(mask) {
  return { type: 'console/setMaskCurl', payload: Boolean(mask) };
}

export function consoleReducer(state = consoleInitialState, action) {
  switch (action.type) {
    case 'endpoints/selectLoaded':
      return { ...state, executing: false, lastError: null };
    case 'console/executeStart':
      return { ...state, executing: true, lastError: null };
    case 'console/executeSuccess':
      return { ...state, executing: false, lastExecution: action.payload, lastError: null };
    case 'console/executeError':
      return { ...state, executing: false, lastError: action.payload };
    case 'console/setMaskCurl':
      return state.maskSecretsInCurl === action.payload
        ? state
        : { ...state, maskSecretsInCurl: action.payload };
    default:
      return state;
  }
}
