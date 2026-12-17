import { closeModal } from './slice.js';

export function mountModalFeature(store) {
  const backdrop = document.getElementById('modal-backdrop');
  const titleEl = document.getElementById('modal-title');
  const bodyEl = document.getElementById('modal-body');
  const closeBtn = document.getElementById('modal-close');

  closeBtn.addEventListener('click', () => store.dispatch(closeModal()));
  backdrop.addEventListener('click', (e) => {
    if (e.target === backdrop) store.dispatch(closeModal());
  });
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape' && store.getState().modal.open) {
      store.dispatch(closeModal());
    }
  });

  store.subscribeSelector(
    (s) => s.modal,
    (modal) => {
      if (!modal.open) {
        backdrop.classList.add('hidden');
        bodyEl.innerHTML = '';
        return;
      }
      titleEl.textContent = modal.title;
      bodyEl.innerHTML = modal.contentHtml;
      backdrop.classList.remove('hidden');
      if (typeof modal.onMount === 'function') {
        modal.onMount(bodyEl);
      }
    },
    { immediate: true },
  );
}
