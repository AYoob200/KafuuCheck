import { openSchemasModal } from './actions.js';

export function mountSchemasFeature(store) {
  const btn = document.getElementById('btn-schemas');
  btn.addEventListener('click', () => {
    store.dispatch(openSchemasModal());
  });
}
