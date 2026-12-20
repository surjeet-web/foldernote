// Modal dialogs: editor, confirmations, bulk add, onboarding and custom widgets.
import { LOGO, TRIGGERS, triggerLabel } from './constants.js';
import { $ } from './dom.js';
import { invoke, safe, esc } from './api.js';
import { state, showToast, showBanner } from './store.js';
import { render } from './views.js';
import { refreshAll } from './refresh.js';
import { bindMotionPress } from './motion.js';

export function openCustomWidgetModal() {
  $('modalRoot').innerHTML =
    '<div class="modal-bg" id="cwBg"><div class="modal">' +
      '<div class="card-head"><h2>Build Custom Widget</h2><button class="icon-btn" id="cwClose">✕</button></div>' +
      '<p class="hint">This widget appears inside your Finder speech-bubble tooltip. You can also ask any AI agent connected to <span class="mono">http://127.0.0.1:47810/utcp</span> to generate widgets for you.</p>' +
      '<div class="two">' +
        '<div class="field"><label>Widget ID (slug)</label><input id="cwId" placeholder="deploy-links"/></div>' +
        '<div class="field"><label>Icon (emoji/symbol)</label><input id="cwIcon" value="✦" placeholder="🚀"/></div>' +
      '</div>' +
      '<div class="two">' +
        '<div class="field"><label>Tooltip Heading</label><input id="cwLabel" placeholder="Deploy Info"/></div>' +
        '<div class="field"><label>Only for tag (optional)</label><input id="cwScope" placeholder="e.g. web (blank = all)"/></div>' +
      '</div>' +
      '<div class="field"><label>Content (supports {{title}}, {{path}}, {{status}}, {{tags}})</label><textarea id="cwBody" rows="4" placeholder="Project {{title}} · Status: {{status}}"></textarea></div>' +
      '<div class="modal-actions"><span style="flex:1"></span><button class="btn-soft" id="cwCancel">Cancel</button><button class="btn-warm" id="cwSave">Save Widget</button></div>' +
    '</div></div>';
  $('cwClose').onclick = closeModal;
  $('cwCancel').onclick = closeModal;
  $('cwBg').addEventListener('click', e => { if (e.target.id === 'cwBg') closeModal(); });
  bindMotionPress($('modalRoot'));
  $('cwSave').onclick = async () => {
    const id = $('cwId').value.trim().toLowerCase().replace(/[^a-z0-9_-]+/g, '-').replace(/^-+|-+$/g, '');
    const label = $('cwLabel').value.trim();
    const body = $('cwBody').value.trim();
    if (!id || !label || !body) {
      showToast('ID, heading, and content are required.', 'error');
      return;
    }
    const resp = await safe(invoke('upsert_widget', {
      widget: {
        id,
        name: label,
        icon: $('cwIcon').value.trim() || '✦',
        label,
        body,
        enabled: true,
        scope_tag: $('cwScope').value.trim() || null
      }
    }), null);
    if (resp && resp.type === 'widgets_data') {
      state.customWidgets = resp.custom || [];
      closeModal();
      showToast('Custom widget added to tooltip.', 'good');
      render();
    } else {
      showToast('Could not save widget.', 'error');
    }
  };
}

export async function fetchNoteForEdit(path) {
  const resp = await safe(invoke('get_note', { path, includePrivateUnlocked: true }), null);
  if (resp && resp.type === 'note_data' && resp.note) {
    return { note: resp.note, tags: resp.tags || [] };
  }
  return null;
}

export async function saveNoteObject(path, note, tags, overrides) {
  const merged = Object.assign({}, note, overrides || {});
  const resp = await invoke('save_note', {
    path,
    volumeUuid: '',
    title: merged.title,
    summary: merged.summary,
    bodyMd: merged.body_md,
    status: merged.status || null,
    color: merged.color || null,
    tags,
    pinned: !!merged.pinned,
    private: !!merged.private,
    reviewAt: merged.review_at || null
  });
  if (resp && resp.type === 'error') throw new Error(resp.message);
}

export function openBulkAdd() {
  const statuses = ['Active', 'Waiting', 'Archive', 'Delete-later'];
  $('modalRoot').innerHTML =
    '<div class="modal-bg" id="bulkBg"><div class="modal">' +
      '<div class="card-head"><h2>Bulk add folders</h2><button class="icon-btn" id="bulkClose">✕</button></div>' +
      '<p class="hint">Paste one folder path per line to create a FolderNote for each folder at once.</p>' +
      '<div class="field"><label>Folder paths (one per line)</label><textarea id="bulkPaths" rows="8" placeholder="/Users/you/Projects/acme\n/Users/you/Documents/Taxes_2026\n/Users/you/Pictures/Goa_RAW"></textarea></div>' +
      '<div class="two">' +
        '<div class="field"><label>Status for all</label><select id="bulkAddStatus">' + statuses.map(s => '<option>' + s + '</option>').join('') + '</select></div>' +
        '<div class="field"><label>Tags for all (comma separated)</label><input id="bulkAddTags" placeholder="client, docs"/></div>' +
      '</div>' +
      '<p class="hint" id="bulkProgress"></p>' +
      '<div class="modal-actions"><span style="flex:1"></span><button class="btn-soft" id="bulkCancel">Cancel</button><button class="btn-warm" id="bulkCreate">Create Notes</button></div>' +
    '</div></div>';
  const close = () => { $('modalRoot').innerHTML = ''; };
  $('bulkClose').onclick = close;
  $('bulkCancel').onclick = close;
  $('bulkBg').addEventListener('click', e => { if (e.target.id === 'bulkBg') close(); });
  $('bulkCreate').onclick = async () => {
    const paths = $('bulkPaths').value.split('\n').map(s => s.trim()).filter(Boolean);
    if (!paths.length) {
      $('bulkProgress').textContent = 'Paste at least one folder path first.';
      showToast('Paste at least one folder path.', 'error');
      return;
    }
    const status = $('bulkAddStatus').value || null;
    const tags = $('bulkAddTags').value.split(',').map(s => s.trim()).filter(Boolean);
    const btn = $('bulkCreate');
    btn.disabled = true;
    let ok = 0, failed = 0;
    for (let i = 0; i < paths.length; i++) {
      const p = paths[i];
      $('bulkProgress').textContent = 'Creating ' + (i + 1) + ' of ' + paths.length + '…';
      try {
        const title = p.split('/').filter(Boolean).pop() || 'Folder';
        const resp = await invoke('save_note', {
          path: p, volumeUuid: '', title, summary: '', bodyMd: '',
          status, color: null, tags, pinned: false, private: false, reviewAt: null
        });
        if (resp && resp.type === 'error') throw new Error(resp.message);
        ok++;
      } catch (_) { failed++; }
    }
    close();
    showBanner('Created ' + ok + ' note' + (ok === 1 ? '' : 's') + (failed ? ' · ' + failed + ' failed' : ''), failed ? 'error' : 'good');
    await refreshAll();
  };
}

export let editorAutoCloseTimer = null;

export let editorKeyHandler = null;

export function closeModal() {
  if (editorAutoCloseTimer) {
    clearTimeout(editorAutoCloseTimer);
    editorAutoCloseTimer = null;
  }
  if (editorKeyHandler) {
    document.removeEventListener('keydown', editorKeyHandler);
    editorKeyHandler = null;
  }
  $('modalRoot').innerHTML = '';
  state.onboardOpen = false;
}

export function confirmDialog(title, message, confirmLabel, isDanger) {
  return new Promise(resolve => {
    const existing = $('confirmBg');
    if (existing) existing.remove();
    const host = document.createElement('div');
    host.className = 'modal-bg';
    host.id = 'confirmBg';
    host.style.zIndex = '250';
    host.innerHTML =
      '<div class="modal" style="max-width:440px">' +
        '<div class="card-head"><h2>' + esc(title) + '</h2><button class="icon-btn" id="cfmClose" aria-label="Close">✕</button></div>' +
        '<p class="hint" style="margin:0 0 14px;white-space:pre-line">' + esc(message) + '</p>' +
        '<div class="modal-actions"><span style="flex:1"></span>' +
          '<button class="btn-soft" id="cfmCancel">Cancel</button>' +
          '<button class="' + (isDanger ? 'btn-kill' : 'btn-warm') + '" id="cfmOk">' + esc(confirmLabel || 'Confirm') + '</button>' +
        '</div>' +
      '</div>';
    document.body.appendChild(host);
    const done = val => {
      document.removeEventListener('keydown', onKey);
      host.remove();
      resolve(val);
    };
    const onKey = e => {
      if (e.key === 'Escape') {
        e.stopPropagation();
        done(false);
      }
    };
    document.addEventListener('keydown', onKey);
    host.querySelector('#cfmClose').onclick = () => done(false);
    host.querySelector('#cfmCancel').onclick = () => done(false);
    host.querySelector('#cfmOk').onclick = () => done(true);
    host.addEventListener('click', e => { if (e.target === host) done(false); });
    bindMotionPress(host);
    const focusBtn = host.querySelector(isDanger ? '#cfmCancel' : '#cfmOk');
    if (focusBtn) focusBtn.focus();
  });
}

export async function openEditor(path) {
  if (editorAutoCloseTimer) {
    clearTimeout(editorAutoCloseTimer);
    editorAutoCloseTimer = null;
  }
  if (editorKeyHandler) {
    document.removeEventListener('keydown', editorKeyHandler);
    editorKeyHandler = null;
  }
  let note = null;
  let tags = [];
  if (path) {
    const resp = await safe(invoke('get_note', { path, includePrivateUnlocked: true }), null);
    if (resp && resp.type === 'note_data' && resp.note) {
      note = resp.note;
      tags = resp.tags || [];
    }
  }
  const editing = !!note;
  const folderName = path ? (path.split('/').filter(Boolean).pop() || '') : '';
  const data = note || {
    title: folderName, path: path || '', summary: '', body_md: '',
    status: 'Active', pinned: false, private: false
  };
  const statuses = ['', 'Active', 'Waiting', 'Archive', 'Delete-later'];
  const statusOptions = statuses.map(s =>
    '<option value="' + s + '" ' + ((data.status || '') === s ? 'selected' : '') + '>' + (s || 'No status') + '</option>'
  ).join('');
  $('modalRoot').innerHTML =
    '<div class="modal-bg" id="editorBg"><div class="modal">' +
      '<div class="card-head"><h2>' + (editing ? 'Edit FolderNote' : 'Add FolderNote') + '</h2><button class="icon-btn" id="edClose" aria-label="Close">✕</button></div>' +
      '<div class="field"><label>Folder path</label><input id="fPath" value="' + esc(data.path) + '" placeholder="/Users/you/Folder" ' + (editing ? 'readonly' : '') + '/></div>' +
      '<div class="two">' +
        '<div class="field"><label>Title</label><input id="fTitle" value="' + esc(data.title) + '" placeholder="Folder title"/></div>' +
        '<div class="field"><label>Status</label><select id="fStatus">' + statusOptions + '</select></div>' +
      '</div>' +
      '<div class="field"><label>Summary (shown on hover)</label><input id="fSummary" value="' + esc(data.summary) + '" placeholder="One-line summary"/></div>' +
      '<div class="field"><label>Body (Markdown)</label><textarea id="fBody" rows="7" placeholder="Notes, checklists, links…">' + esc(data.body_md || '') + '</textarea></div>' +
      '<div class="two">' +
        '<div class="field"><label>Tags (comma separated)</label><input id="fTags" value="' + esc(tags.join(', ')) + '" placeholder="client, web"/></div>' +
        '<div class="field"><label>Options</label><div class="checks">' +
          '<label class="inline-check"><input type="checkbox" id="fPinned" ' + (data.pinned ? 'checked' : '') + '/> Pinned</label>' +
          '<label class="inline-check"><input type="checkbox" id="fPrivate" ' + (data.private ? 'checked' : '') + '/> Private</label>' +
        '</div></div>' +
      '</div>' +
      '<p class="hint" style="margin-bottom:0">Private notes are never indexed, mirrored to .foldernote.md, or included in exports. Shortcut: ⌘S to save.</p>' +
      '<div id="edFeedback" class="modal-feedback" hidden></div>' +
      '<div class="modal-actions">' +
        (editing ? '<button class="btn-danger" id="edDelete">Delete</button>' : '') +
        '<span style="flex:1"></span>' +
        '<button class="btn-soft" id="edCancel">Cancel</button>' +
        '<button class="btn-warm" id="edSave">Save Note</button>' +
      '</div>' +
    '</div></div>';

  const setFeedback = (msg, kind) => {
    const fb = $('edFeedback');
    if (!fb) return;
    fb.hidden = false;
    fb.className = 'modal-feedback ' + (kind || '');
    fb.textContent = msg;
  };
  const setBusy = busy => {
    const s = $('edSave'), c = $('edCancel'), d = $('edDelete');
    if (s) s.disabled = busy;
    if (c) c.disabled = busy;
    if (d) d.disabled = busy;
  };

  $('edClose').onclick = closeModal;
  $('edCancel').onclick = closeModal;
  bindMotionPress($('modalRoot'));
  $('editorBg').addEventListener('click', e => { if (e.target.id === 'editorBg') closeModal(); });

  const doSave = async () => {
    const newPath = $('fPath').value.trim();
    if (!newPath) {
      setFeedback('Folder path is required.', 'error');
      $('fPath').focus();
      return;
    }
    const btn = $('edSave');
    setBusy(true);
    btn.textContent = 'Saving…';
    const titleVal = $('fTitle').value.trim() || (newPath.split('/').filter(Boolean).pop() || 'Untitled');
    try {
      const resp = await invoke('save_note', {
        path: newPath,
        volumeUuid: '',
        title: titleVal,
        summary: $('fSummary').value.trim(),
        bodyMd: $('fBody').value,
        status: $('fStatus').value || null,
        color: null,
        tags: $('fTags').value.split(',').map(s => s.trim()).filter(Boolean),
        pinned: $('fPinned').checked,
        private: $('fPrivate').checked,
        reviewAt: null
      });
      if (resp && resp.type === 'error') throw new Error(resp.message);
      btn.textContent = '✓ Saved!';
      btn.classList.add('btn-saved');
      setFeedback('Saved "' + titleVal + '". Closing…', 'good');
      showBanner('Saved "' + titleVal + '".', 'good');
      await refreshAll();
      editorAutoCloseTimer = setTimeout(() => {
        editorAutoCloseTimer = null;
        closeModal();
      }, 650);
    } catch (e) {
      const msg = e && e.message ? e.message : String(e);
      setFeedback('Save failed: ' + msg, 'error');
      showToast('Save failed: ' + msg, 'error');
      setBusy(false);
      btn.textContent = 'Save Note';
      btn.classList.remove('btn-saved');
    }
  };
  $('edSave').onclick = doSave;

  editorKeyHandler = e => {
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 's') {
      e.preventDefault();
      if ($('edSave') && !$('edSave').disabled) doSave();
    }
  };
  document.addEventListener('keydown', editorKeyHandler);

  const focusEl = editing ? $('fSummary') : $('fPath');
  if (focusEl) focusEl.focus();

  if (editing) {
    $('edDelete').onclick = async () => {
      const ok = await confirmDialog(
        'Delete FolderNote?',
        'Delete the FolderNote for:\n' + data.path + '\n\nThe folder itself will not be touched.',
        'Delete',
        true
      );
      if (!ok) return;
      const delBtn = $('edDelete');
      setBusy(true);
      if (delBtn) delBtn.textContent = 'Deleting…';
      try {
        const resp = await invoke('delete_note', { path: data.path });
        if (resp && resp.type === 'error') throw new Error(resp.message);
        setFeedback('FolderNote deleted. Closing…', 'good');
        showBanner('FolderNote deleted.', 'good');
        await refreshAll();
        editorAutoCloseTimer = setTimeout(() => {
          editorAutoCloseTimer = null;
          closeModal();
        }, 450);
      } catch (e) {
        const msg = e && e.message ? e.message : String(e);
        setFeedback('Delete failed: ' + msg, 'error');
        showToast('Delete failed: ' + msg, 'error');
        setBusy(false);
        if (delBtn) delBtn.textContent = 'Delete';
      }
    };
  }
}

export function openOnboarding(step) {
  state.onboardOpen = true;
  state.onboardStep = step || 0;
  renderOnboarding();
}

export function onboardingTrigger() {
  const s = state.status || {};
  return s.shortcut_trigger || 'always';
}

export function renderOnboarding() {
  const step = state.onboardStep;
  const total = 5;
  const s = state.status || {};
  const dots = Array.from({ length: total }, (_, i) => '<span class="step-dot ' + (i <= step ? 'on' : '') + '"></span>').join('');
  let body = '';
  let footer = '';
  const backBtn = step > 0 ? '<button class="btn-soft" data-ob="back">Back</button>' : '<span></span>';

  if (step === 0) {
    body = '<img class="onboard-logo" src="' + LOGO + '" alt="FolderNote"/>' +
      '<h2>Welcome to FolderNote</h2>' +
      '<p>FolderNote attaches rich notes to any folder on your Mac. Right-click a folder in Finder to add a note, or manage everything from this dashboard. Everything stays local — your notes live in a local SQLite database.</p>' +
      '<div class="status-box"><span class="dot ' + (s.agent_ready ? 'good' : 'bad') + '"></span>' + (s.agent_ready ? 'Local agent is running.' : 'Local agent is still starting…') + '</div>';
    footer = '<button class="btn-ghost" data-ob="skip" style="border-color:#d4cdc4;color:#6f6860">Skip for now</button><span style="flex:1"></span><button class="btn-warm" data-ob="next">Get started</button>';
  } else if (step === 1) {
    const current = onboardingTrigger();
    body = '<h2>Choose your right-click shortcut</h2>' +
      '<p>Pick how you want to open FolderNote from Finder\'s right-click menu. You can change this any time in Settings.</p>' +
      '<div class="choice-grid">' + TRIGGERS.map(t =>
        '<button class="choice ' + (t.id === current ? 'sel' : '') + '" data-ob="trigger" data-trigger="' + t.id + '"><strong>' + esc(t.label) + '</strong><small>' + esc(t.desc) + '</small></button>'
      ).join('') + '</div>';
    footer = backBtn + '<span style="flex:1"></span><button class="btn-warm" data-ob="next">Continue</button>';
  } else if (step === 2) {
    body = '<h2>Grant Accessibility permission</h2>' +
      '<p>macOS requires Accessibility permission so FolderNote can resolve the folder under your cursor and show the hover Peek Card. Keep FolderNote open while using hover.</p>' +
      '<div class="status-box ' + (s.accessibility_trusted ? 'ok' : 'warn') + '"><span class="dot ' + (s.accessibility_trusted ? 'good' : 'bad') + '"></span>' +
        (s.accessibility_trusted ? 'Accessibility permission granted.' : 'Accessibility permission not granted yet.') + '</div>' +
      '<div class="row"><button class="btn-dark" data-ob="open-accessibility">Grant Permission</button><button class="btn-soft" data-ob="reset-accessibility">Reset &amp; Re-grant</button><button class="btn-soft" data-ob="recheck">Re-check</button></div>' +
      '<p style="margin-top:12px;font-size:12px">Click <strong>Grant Permission</strong>: macOS adds <strong>FolderNote</strong> to System Settings → Privacy &amp; Security → Accessibility and opens that pane. Turn the <strong>FolderNote</strong> switch ON, then come back and click <strong>Re-check</strong>. If the switch already looks ON but the status stays “not granted”, click <strong>Reset &amp; Re-grant</strong> and enable it once — the grant now survives future app updates.</p>';
    footer = backBtn + '<span style="flex:1"></span><button class="btn-warm" data-ob="next">' + (s.accessibility_trusted ? 'Continue' : 'Skip for now') + '</button>';
  } else if (step === 3) {
    body = '<h2>Enable the Finder extension</h2>' +
      '<p>FolderNote ships a Finder Sync extension that adds <strong>Add FolderNote</strong> / <strong>Edit FolderNote</strong> to Finder\'s right-click menu and shows a badge on noted folders.</p>' +
      '<div class="status-box ' + (s.finder_extension_enabled ? 'ok' : 'warn') + '"><span class="dot ' + (s.finder_extension_enabled ? 'good' : 'bad') + '"></span>' +
        (s.finder_extension_enabled ? 'Finder Sync extension is enabled.' : 'Finder Sync extension is not enabled yet.') + '</div>' +
      '<div class="row"><button class="btn-dark" data-ob="enable-extension">Enable Extension</button><button class="btn-soft" data-ob="open-extensions">Open Extensions Settings</button><button class="btn-soft" data-ob="recheck">Re-check</button></div>' +
      '<p style="margin-top:12px;font-size:12px">If macOS asks for confirmation, enable <strong>FolderNote Finder Extension</strong> in System Settings → General → Login Items &amp; Extensions → Finder Extensions.</p>';
    footer = backBtn + '<span style="flex:1"></span><button class="btn-warm" data-ob="next">' + (s.finder_extension_enabled ? 'Continue' : 'Skip for now') + '</button>';
  } else {
    body = '<h2>You\'re all set</h2>' +
      '<p>FolderNote is ready. Right-click any folder in Finder and choose <strong>' + esc(triggerLabel(onboardingTrigger()).replace('Hold ', '').replace(' + right-click', ' + right-click')) + '</strong> to add a note — or use the Dashboard here to manage your notes, orphans, license and exports.</p>' +
      '<div class="status-box ok"><span class="dot good"></span>Setup guide complete — you can reopen it any time from Settings.</div>';
    footer = backBtn + '<span style="flex:1"></span><button class="btn-warm" data-ob="finish">Open Dashboard</button>';
  }

  $('modalRoot').innerHTML =
    '<div class="modal-bg" id="obBg"><div class="onboard">' +
      '<div class="steps">' + dots + '</div>' + body +
      '<div class="ob-actions">' + footer + '</div>' +
    '</div></div>';

  const bg = $('obBg');
  bg.addEventListener('click', e => { if (e.target.id === 'obBg') closeOnboarding(); });
  bg.querySelectorAll('[data-ob]').forEach(btn => {
    btn.addEventListener('click', async () => {
      const ob = btn.dataset.ob;
      if (ob === 'next') { state.onboardStep = Math.min(total - 1, step + 1); renderOnboarding(); }
      else if (ob === 'back') { state.onboardStep = Math.max(0, step - 1); renderOnboarding(); }
      else if (ob === 'skip' || ob === 'finish') closeOnboarding();
      else if (ob === 'trigger') {
        const trig = btn.dataset.trigger;
        try {
          await invoke('set_shortcut_trigger', { trigger: trig });
          state.status = state.status || {};
          state.status.shortcut_trigger = trig;
          renderOnboarding();
        } catch (e) { showBanner('Could not save shortcut: ' + (e && e.message ? e.message : e), 'error'); }
      } else if (ob === 'open-accessibility') {
        await safe(invoke('prompt_accessibility'), null);
        await safe(invoke('open_system_settings', { pane: 'accessibility' }), null);
        await refreshAll();
        renderOnboarding();
      } else if (ob === 'reset-accessibility') {
        try { await invoke('reset_accessibility'); } catch (e) { showBanner('Could not reset permission: ' + (e && e.message ? e.message : e), 'error'); }
        await safe(invoke('prompt_accessibility'), null);
        await safe(invoke('open_system_settings', { pane: 'accessibility' }), null);
        await refreshAll();
        renderOnboarding();
      } else if (ob === 'open-extensions') {
        await safe(invoke('open_system_settings', { pane: 'extensions' }), null);
      } else if (ob === 'enable-extension') {
        await safe(invoke('enable_finder_extension'), null);
        await refreshAll();
        renderOnboarding();
      } else if (ob === 'recheck') {
        await refreshAll();
        renderOnboarding();
      }
    });
  });
}

export function closeOnboarding() {
  localStorage.setItem('fn_onboarded', '1');
  closeModal();
  refreshAll();
}
