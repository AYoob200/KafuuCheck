export const historyInitialState = {
  items: [],
};

export function setHistoryItems(items) {
  return { type: 'history/setItems', payload: items };
}

export function historyReducer(state = historyInitialState, action) {
  switch (action.type) {
    case 'history/setItems':
      return { items: action.payload || [] };
    default:
      return state;
  }
}
