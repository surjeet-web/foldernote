// Focus timer loop and live preview bindings.
import { $ } from './dom.js';
import { invoke } from './api.js';
import { state, showToast } from './store.js';
import { fmtTimer } from './format.js';
import { renderTooltipPreviewHtml, render } from './views.js';
import { refreshAll } from './refresh.js';
import { openEditor } from './modals.js';

export let timerInterval = null;

export function ensureTimerLoop() {
  if (timerInterval) return;
  timerInterval = setInterval(() => {
    if (!state.timerRunning) return;
    if (state.timerSecs > 0) {
      state.timerSecs--;
      const d = $('timerDisplay');
      if (d) d.textContent = fmtTimer(state.timerSecs);
    } else {
      state.timerRunning = false;
      showToast('⏱ Focus timer finished!', 'good');
      if (state.page === 'widgets') render();
    }
  }, 1000);
}

export function updateLivePreview() {
  const stage = $('previewStage');
  if (stage) stage.innerHTML = '<div class="folder-glyph">📁</div>' + renderTooltipPreviewHtml();
}

export function bindStudioControls() {
  const wire = (id, key, fmt, lblId) => {
    const el = $(id);
    if (!el) return;
    el.addEventListener('input', () => {
      state.peekConfig[key] = Number(el.value);
      const lbl = $(lblId);
      if (lbl) lbl.textContent = fmt(state.peekConfig[key]);
      updateLivePreview();
    });
  };
  wire('slWidth', 'width', v => Math.round(v) + ' px', 'lblW');
  wire('slHeight', 'max_height', v => Math.round(v) + ' px', 'lblH');
  wire('slFont', 'font_scale', v => Number(v).toFixed(2) + '×', 'lblF');
  wire('slRadius', 'corner_radius', v => Math.round(v) + ' px', 'lblR');
  wire('slDwell', 'dwell_ms', v => Math.round(v) + ' ms', 'lblD');
  const th = $('selPeekTheme');
  if (th) {
    th.addEventListener('change', () => {
      state.peekConfig.theme = th.value;
      updateLivePreview();
    });
  }
}

export async function pollPendingOpen() {
  try {
    const pending = await invoke('take_pending_open');
    if (pending && pending.path) {
      await refreshAll();
      openEditor(pending.path);
    }
  } catch (_) { /* ignore while bridge is starting */ }
}
