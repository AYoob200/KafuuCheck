export const modalInitialState = {
  open: false,
  title: '',
  contentHtml: '',
  onMount: null,
};

export function openModal({ title, contentHtml, onMount = null }) {
  return {
    type: 'modal/open',
    payload: { title, contentHtml, onMount },
  };
}

export function closeModal() {
  return { type: 'modal/close' };
}

export function modalReducer(state = modalInitialState, action) {
  switch (action.type) {
    case 'modal/open':
      return {
        open: true,
        title: action.payload.title || '',
        contentHtml: action.payload.contentHtml || '',
        onMount: action.payload.onMount || null,
      };
    case 'modal/close':
      return state.open ? modalInitialState : state;
    default:
      return state;
  }
}
