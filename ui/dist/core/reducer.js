/**
 * Combines feature slice reducers into a pure root reducer, preserving object
 * identity when no slice changed.
 */
export function combineReducers(reducers) {
  const entries = Object.entries(reducers);
  return function rootReducer(state = {}, action) {
    let hasChanged = false;
    const nextState = {};
    for (const [key, reducer] of entries) {
      const prevSlice = state[key];
      const nextSlice = reducer(prevSlice, action);
      nextState[key] = nextSlice;
      if (!Object.is(nextSlice, prevSlice)) {
        hasChanged = true;
      }
    }
    return hasChanged ? nextState : state;
  };
}
