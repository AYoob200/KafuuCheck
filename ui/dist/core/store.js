/**
 * Shallow equality check for primitives and plain selector objects.
 */
export function shallowEqual(a, b) {
  if (Object.is(a, b)) return true;
  if (
    typeof a !== 'object' ||
    a === null ||
    typeof b !== 'object' ||
    b === null ||
    Array.isArray(a) ||
    Array.isArray(b)
  ) {
    return false;
  }
  const keysA = Object.keys(a);
  const keysB = Object.keys(b);
  if (keysA.length !== keysB.length) return false;
  for (const key of keysA) {
    if (!Object.prototype.hasOwnProperty.call(b, key) || !Object.is(a[key], b[key])) {
      return false;
    }
  }
  return true;
}

/**
 * Creates a Unidirectional Data Flow store with thunk support and selector subscriptions.
 */
export function createStore(rootReducer, preloadedState) {
  let state = rootReducer(preloadedState, { type: '@@kafuu/INIT' });
  const listeners = new Set();

  function getState() {
    return state;
  }

  function dispatch(action) {
    if (typeof action === 'function') {
      return action(dispatch, getState);
    }
    const nextState = rootReducer(state, action);
    if (!Object.is(nextState, state)) {
      state = nextState;
      for (const listener of Array.from(listeners)) {
        listener();
      }
    }
    return action;
  }

  function subscribe(listener) {
    listeners.add(listener);
    return () => listeners.delete(listener);
  }

  function subscribeSelector(selector, onChange, options = {}) {
    const { immediate = false, equalityFn = shallowEqual } = options;
    let prevSlice = selector(state);
    if (immediate) {
      onChange(prevSlice, undefined, state);
    }
    return subscribe(() => {
      const nextState = state;
      const nextSlice = selector(nextState);
      if (!equalityFn(prevSlice, nextSlice)) {
        const oldSlice = prevSlice;
        prevSlice = nextSlice;
        onChange(nextSlice, oldSlice, nextState);
      }
    });
  }

  return {
    getState,
    dispatch,
    subscribe,
    subscribeSelector,
  };
}
