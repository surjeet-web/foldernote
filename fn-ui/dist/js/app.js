// Application entry point and global event wiring.
import { $ } from './dom.js';
import { detectCapabilities } from './capabilities.js';
import { state } from './store.js';
import { filteredNotes, renderLibraryRows, render, updateBulkBar } from './views.js';
import { refreshAll } from './refresh.js';
import { closeModal, openEditor, openOnboarding } from './modals.js';
import { pollPendingOpen } from './timer.js';
import { handleAction } from './actions.js';
import { bindMotionPress, updateNavPill, applyTheme } from './motion.js';
import { buildNav } from './nav.js';

export async function init() {
  const caps = detectCapabilities();
  if (!caps.cascadeLayers) console.warn('[FolderNote] Cascade Layers unsupported by this webview; some styles may fall back.');
  applyTheme(localStorage.getItem('fn_theme') || 'auto');
  document.querySelectorAll('#themeSeg button').forEach(b => {
    b.addEventListener('click', () => applyTheme(b.dataset.themeSet));
  });
  buildNav();
  bindMotionPress(document);
  window.addEventListener('resize', updateNavPill);
  $('addBtn').addEventListener('click', () => openEditor(null));
  $('refreshBtn').addEventListener('click', () => refreshAll());
  $('quitBtn').addEventListener('click', () => handleAction($('quitBtn')));
  $('view').addEventListener('click', e => {
    const el = e.target.closest('[data-action]');
    if (el && $('view').contains(el)) handleAction(el);
  });
  $('view').addEventListener('change', e => {
    const cb = e.target.closest('.row-check');
    if (cb) {
      if (cb.checked) state.selected.add(cb.dataset.check);
      else state.selected.delete(cb.dataset.check);
      updateBulkBar();
      return;
    }
    const all = e.target.closest('#selectAll');
    if (all) {
      const list = filteredNotes();
      if (all.checked) list.forEach(n => state.selected.add(n.path));
      else list.forEach(n => state.selected.delete(n.path));
      render();
    }
  });
  const gs = $('globalSearch');
  gs.addEventListener('input', () => {
    state.search = gs.value;
    if (state.page !== 'library') {
      state.page = 'library';
      state.heatDetail = '';
      render();
      gs.focus();
    } else {
      const libSearch = $('libSearch');
      if (libSearch && libSearch.value !== state.search) libSearch.value = state.search;
      const list = $('libList');
      if (list) list.innerHTML = renderLibraryRows();
      const count = $('libCount');
      if (count) {
        const n = filteredNotes().length;
        count.textContent = n + ' note' + (n === 1 ? '' : 's');
      }
    }
  });
  document.addEventListener('keydown', e => {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
      e.preventDefault();
      gs.focus();
      gs.select();
    } else if (e.key === 'Escape') {
      if ($('confirmBg')) return;
      if ($('modalRoot').innerHTML) closeModal();
    }
  });
  render();
  await refreshAll();
  if (localStorage.getItem('fn_onboarded') !== '1') openOnboarding(0);
  setInterval(pollPendingOpen, 1200);
}

init();
