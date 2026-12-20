// Event delegation hub for `data-action` buttons.
import { triggerLabel } from './constants.js';
import { $ } from './dom.js';
import { invoke, safe, esc } from './api.js';
import { state, showToast, showBanner } from './store.js';
import { last14Days } from './format.js';
import { render } from './views.js';
import { refreshAll } from './refresh.js';
import { openCustomWidgetModal, fetchNoteForEdit, saveNoteObject, openBulkAdd, closeModal, confirmDialog, openEditor, openOnboarding } from './modals.js';
import { ensureTimerLoop } from './timer.js';
import { bindMotionPress } from './motion.js';

export async function handleAction(el) {
  const action = el.dataset.action;
  if (action === 'edit') { openEditor(el.dataset.path); }
  else if (action === 'family') {
    const p = el.dataset.path || '';
    const resp = await safe(invoke('get_version_family', { path: p }), null);
    const fam = resp && resp.type === 'version_family_data' ? resp.family : null;
    if (!fam || !fam.members || !fam.members.length) {
      showToast('No sibling versions or zips found for this folder.', 'info');
      return;
    }
    const fmtSize = b => {
      if (!b) return '';
      if (b >= 1073741824) return (b / 1073741824).toFixed(1) + ' GB';
      if (b >= 1048576) return (b / 1048576).toFixed(1) + ' MB';
      if (b >= 1024) return Math.round(b / 1024) + ' KB';
      return b + ' B';
    };
    const rows = fam.members.map(m =>
      '<div class="folder-row">' +
        '<div class="folder-info">' +
          '<div class="folder-title">' + (m.is_current ? '<span class="pin">●</span> ' : '') + esc(m.name) +
            ' <span class="pill-status">' + esc(m.version_label) + '</span>' +
            (m.is_archive ? ' <span class="tag">' + esc(m.archive_ext || 'zip') + (m.size_bytes ? ' · ' + fmtSize(m.size_bytes) : '') + '</span>' : '') +
            (m.is_current ? ' <span class="tag">current</span>' : '') +
          '</div>' +
          '<div class="folder-sub mono">' + esc(m.path) + '</div>' +
        '</div>' +
        '<div class="row-actions">' +
          (!m.is_archive ? '<button class="btn-soft small" data-fam-edit="' + esc(m.path) + '">Note</button>' : '') +
          '<button class="btn-soft small" data-fam-copy="' + esc(m.path) + '">Copy</button>' +
        '</div>' +
      '</div>'
    ).join('');
    $('modalRoot').innerHTML =
      '<div class="modal-bg" id="famBg"><div class="modal">' +
        '<div class="card-head"><h2>Version Family · ' + esc(fam.family_display) + '</h2><button class="icon-btn" id="famClose" aria-label="Close">✕</button></div>' +
        '<p class="hint">Connected folders and archives matching <span class="mono">' + esc(fam.family_key) + '</span>. Untitled and unversioned folders are automatically excluded.</p>' +
        '<div>' + rows + '</div>' +
        '<div class="modal-actions"><span style="flex:1"></span><button class="btn-soft" id="famDone">Close</button></div>' +
      '</div></div>';
    $('famClose').onclick = closeModal;
    $('famDone').onclick = closeModal;
    $('famBg').addEventListener('click', e => { if (e.target.id === 'famBg') closeModal(); });
    $('modalRoot').querySelectorAll('[data-fam-edit]').forEach(b => b.addEventListener('click', () => openEditor(b.dataset.famEdit)));
    $('modalRoot').querySelectorAll('[data-fam-copy]').forEach(b => b.addEventListener('click', async () => {
      try { await navigator.clipboard.writeText(b.dataset.famCopy); showToast('Copied path.', 'good'); }
      catch (_) { showToast('Could not copy path.', 'error'); }
    }));
    bindMotionPress($('modalRoot'));
  }
  else if (action === 'copy-path') {
    const p = el.dataset.path || '';
    try {
      await navigator.clipboard.writeText(p);
      showToast('Copied folder path.', 'good');
    } catch (_) {
      showToast('Could not copy path.', 'error');
    }
  }
  else if (action === 'delete') {
    const path = el.dataset.path;
    const ok = await confirmDialog(
      'Delete FolderNote?',
      'Delete the FolderNote for:\n' + path + '\n\nThe folder itself will not be touched.',
      'Delete',
      true
    );
    if (!ok) return;
    const resp = await safe(invoke('delete_note', { path }), null);
    if (resp && resp.type === 'error') showBanner('Delete failed: ' + resp.message, 'error');
    else { showBanner('FolderNote deleted.', 'good'); await refreshAll(); }
  }
  else if (action === 'add') { openEditor(null); }
  else if (action === 'toggle-widget') {
    const id = el.dataset.widget;
    const set = new Set(state.peekConfig.enabled_widgets || []);
    if (set.has(id)) set.delete(id); else set.add(id);
    state.peekConfig.enabled_widgets = [...set];
    await safe(invoke('set_peek_config', { config: state.peekConfig }), null);
    render();
  }
  else if (action === 'toggle-arrow') {
    state.peekConfig.show_arrow = !state.peekConfig.show_arrow;
    render();
  }
  else if (action === 'peek-accent') {
    state.peekConfig.accent_hex = el.dataset.hex;
    render();
  }
  else if (action === 'save-peek-config') {
    const resp = await safe(invoke('set_peek_config', { config: state.peekConfig }), null);
    if (resp && resp.type === 'peek_config_data') {
      state.peekConfig = resp.config;
      showToast('Tooltip settings saved & applied live.', 'good');
      render();
    } else {
      showToast('Could not save tooltip settings.', 'error');
    }
  }
  else if (action === 'reset-peek-config') {
    state.peekConfig = {
      width:384, max_height:316, font_scale:1.0, corner_radius:13, dwell_ms:600,
      show_arrow:true, theme:'auto', accent_hex:'#D95F1E',
      enabled_widgets:['summary','body','checklist','version_family','status','tags','stats','pinned','review_countdown','quick_links','last_updated']
    };
    await safe(invoke('set_peek_config', { config: state.peekConfig }), null);
    showToast('Tooltip reset to defaults.', 'good');
    render();
  }
  else if (action === 'new-widget') { openCustomWidgetModal(); }
  else if (action === 'toggle-custom-widget') {
    const wid = el.dataset.wid;
    const w = state.customWidgets.find(x => x.id === wid);
    if (!w) return;
    w.enabled = !w.enabled;
    const resp = await safe(invoke('upsert_widget', { widget: w }), null);
    if (resp && resp.type === 'widgets_data') state.customWidgets = resp.custom || [];
    render();
  }
  else if (action === 'delete-custom-widget') {
    const wid = el.dataset.wid;
    const resp = await safe(invoke('delete_widget', { id: wid }), null);
    if (resp && resp.type === 'widgets_data') {
      state.customWidgets = resp.custom || [];
      showToast('Custom widget deleted.', 'good');
      render();
    }
  }
  else if (action === 'copy-agent-prompt') {
    const prompt = 'Connect to FolderNote UTCP server at http://127.0.0.1:47810/utcp. Call list_widgets to see existing widgets, then use create_widget to build a custom tooltip widget (id, name, icon, label, body, optional scope_tag). Placeholders: {{title}}, {{path}}, {{status}}, {{tags}}.';
    try { await navigator.clipboard.writeText(prompt); showToast('Copied AI agent widget prompt.', 'good'); }
    catch (_) { showToast('Could not copy prompt.', 'error'); }
  }
  else if (action === 'timer-toggle') {
    state.timerRunning = !state.timerRunning;
    ensureTimerLoop();
    render();
  }
  else if (action === 'timer-reset') {
    state.timerRunning = false;
    state.timerSecs = state.timerTotal;
    render();
  }
  else if (action === 'timer-preset') {
    const mins = Number(el.dataset.mins) || 25;
    state.timerRunning = false;
    state.timerTotal = mins * 60;
    state.timerSecs = mins * 60;
    render();
  }
  else if (action === 'connect-icloud') {
    const pw = ($('syncPass') && $('syncPass').value) || '';
    const resp = await safe(invoke('configure_sync', {
      enabled:true, provider:'icloud', customDir:null, passphrase: pw || null
    }), null);
    if (resp && resp.type === 'sync_status') {
      state.syncStatus = resp.status;
      showBanner('Connected to your personal iCloud Drive.', 'good');
      render();
    } else {
      showBanner('iCloud connection error: ' + ((resp && resp.message) || 'Check Full Disk Access or pick a custom folder.'), 'error');
      await refreshAll();
    }
  }
  else if (action === 'connect-custom-sync') {
    const dir = (($('customSyncDir') && $('customSyncDir').value) || '').trim();
    if (!dir) { showToast('Enter a folder path first.', 'error'); return; }
    const pw = ($('syncPass') && $('syncPass').value) || '';
    const resp = await safe(invoke('configure_sync', {
      enabled:true, provider:'custom', customDir:dir, passphrase: pw || null
    }), null);
    if (resp && resp.type === 'sync_status') {
      state.syncStatus = resp.status;
      showBanner('Connected sync folder: ' + dir, 'good');
      render();
    } else {
      showBanner('Could not connect folder: ' + ((resp && resp.message) || 'unknown error'), 'error');
    }
  }
  else if (action === 'disconnect-sync') {
    const resp = await safe(invoke('configure_sync', {
      enabled:false, provider:'off', customDir:null, passphrase:null
    }), null);
    if (resp && resp.type === 'sync_status') {
      state.syncStatus = resp.status;
      showToast('Cloud sync paused. Local backups remain active.', 'info');
      render();
    }
  }
  else if (action === 'backup-now') {
    const resp = await safe(invoke('backup_now', { includePrivate: true }), null);
    if (resp && resp.type === 'backup_result') {
      showBanner('Verified backup: ' + resp.notes_saved + ' notes (' + resp.snapshot_count + ' snapshot' + (resp.snapshot_count === 1 ? '' : 's') + ').', 'good');
      await refreshAll();
    } else {
      showBanner('Backup failed: ' + ((resp && resp.message) || 'unknown error'), 'error');
      await refreshAll();
    }
  }
  else if (action === 'sync-now') {
    showToast('Syncing with cloud folder…', 'info');
    const resp = await safe(invoke('sync_now', { includePrivate: true }), null);
    if (resp && resp.type === 'sync_status') {
      state.syncStatus = resp.status;
      showBanner('Sync complete — ' + (resp.status.snapshot_count || 0) + ' verified cloud snapshot(s), ' + (resp.status.local_backup_count || 0) + ' local.', 'good');
      await refreshAll();
    } else {
      showBanner('Sync failed: ' + ((resp && resp.message) || 'unknown error'), 'error');
      await refreshAll();
    }
  }
  else if (action === 'pick-sync-folder') {
    const picked = await safe(invoke('pick_sync_folder'), null);
    if (picked) {
      const inp = $('customSyncDir');
      if (inp) inp.value = picked;
      showToast('Selected: ' + picked, 'good');
    }
  }
  else if (action === 'reveal-path') {
    const p = el.dataset.path || '';
    try {
      await invoke('reveal_sync_folder', { path: p });
      showToast('Opened in Finder.', 'good');
    } catch (e) {
      showToast('Could not open in Finder: ' + (e && e.message ? e.message : e), 'error');
    }
  }
  else if (action === 'open-fda') {
    await safe(invoke('open_system_settings', { pane: 'full_disk_access' }), null);
    showToast('Opened Full Disk Access settings.', 'info');
  }
  else if (action === 'restore-snapshot') {
    const path = el.dataset.path || '';
    const name = el.dataset.name || path;
    const isEnc = el.dataset.enc === '1';
    const ok = await confirmDialog(
      'Restore snapshot?',
      'Safely merge notes from:\n' + name + '\n\nNewer local edits will NOT be overwritten.' + (isEnc ? '\n\nMake sure your encryption passphrase is entered above.' : ''),
      'Restore & Merge',
      false
    );
    if (!ok) return;
    const pw = ($('syncPass') && $('syncPass').value) || '';
    const resp = await safe(invoke('restore_snapshot', { path, passphrase: pw || null }), null);
    if (resp && resp.type === 'restore_result') {
      showBanner('Restored ' + resp.restored + ' note(s) from ' + name + '.', 'good');
      await refreshAll();
    } else {
      showBanner('Restore failed: ' + ((resp && resp.message) || 'unknown error'), 'error');
    }
  }
  else if (action === 'restore-latest') {
    const ok = await confirmDialog(
      'Restore from latest backup?',
      'This safely merges notes from your newest iCloud/cloud or local backup.\n\nNewer local edits will NOT be overwritten.',
      'Restore & Merge',
      false
    );
    if (!ok) return;
    const pw = ($('syncPass') && $('syncPass').value) || '';
    const resp = await safe(invoke('restore_latest', { passphrase: pw || null }), null);
    if (resp && resp.type === 'restore_result') {
      showBanner('Restored ' + resp.restored + ' note(s) from backup.', 'good');
      await refreshAll();
    } else {
      showBanner('Restore failed: ' + ((resp && resp.message) || 'no backup found'), 'error');
    }
  }
  else if (action === 'refresh') { await refreshAll(); }
  else if (action === 'go') { state.page = el.dataset.page; state.heatDetail = ''; render(); }
  else if (action === 'open-accessibility') { await safe(invoke('prompt_accessibility'), null); await safe(invoke('open_system_settings', { pane: 'accessibility' }), null); await refreshAll(); showBanner('Opened Accessibility settings. Turn FolderNote ON, then click Refresh status.'); }
  else if (action === 'grant-accessibility') {
    const ok = await safe(invoke('prompt_accessibility'), false);
    if (!ok) await safe(invoke('open_system_settings', { pane: 'accessibility' }), null);
    await refreshAll();
    showBanner(ok ? 'Accessibility permission is granted.' : 'Turn FolderNote ON in the Accessibility list, then click Refresh status.', ok ? 'good' : 'info');
  }
  else if (action === 'reset-accessibility') {
    try { await invoke('reset_accessibility'); } catch (e) { showBanner('Could not reset permission: ' + (e && e.message ? e.message : e), 'error'); return; }
    await safe(invoke('prompt_accessibility'), null);
    await safe(invoke('open_system_settings', { pane: 'accessibility' }), null);
    await refreshAll();
    showBanner('Accessibility permission reset. Turn FolderNote ON in the list, then click Refresh status.');
  }
  else if (action === 'quit-app') {
    const ok = await confirmDialog(
      'Force quit FolderNote?',
      'This stops the FolderNote window, the fn-agent background daemon, and the Finder Sync extension helper.\n\nYour notes stay saved.',
      '⏻ Force Quit',
      true
    );
    if (!ok) return;
    showBanner('Stopping FolderNote, background agent and Finder extension…');
    try { await invoke('quit_foldernote'); } catch (e) {
      showBanner('Quit failed: ' + (e && e.message ? e.message : e), 'error');
    }
  }
  else if (action === 'open-extensions') { await safe(invoke('open_system_settings', { pane: 'extensions' }), null); showBanner('Opened Extensions settings. Enable Folder Note Finder Extension, then click Refresh.'); }
  else if (action === 'open-onboarding') { openOnboarding(0); }
  else if (action === 'enable-extension') {
    const res = await safe(invoke('enable_finder_extension'), null);
    await refreshAll();
    if (res && res.enabled) showBanner('Finder Sync extension enabled.', 'good');
    else showBanner('Finder extension registered. If it is still off, enable it in System Settings → Finder Extensions.', 'info');
  }
  else if (action === 'toggle-launch-login') {
    const cur = !!(state.status && state.status.launch_at_login);
    try {
      const res = await invoke('set_launch_at_login', { enabled: !cur });
      await refreshAll();
      if (res && res.launch_at_login) showToast('Launch at Login enabled (starts fn-agent on sign-in).', 'good');
      else showToast('Launch at Login disabled.', 'info');
    } catch (e) {
      showBanner('Could not update Launch at Login: ' + (e && e.message ? e.message : e), 'error');
    }
  }
  else if (action === 'choose-trigger') {
    const trig = el.dataset.trigger;
    try {
      await invoke('set_shortcut_trigger', { trigger: trig });
      showBanner('Right-click shortcut set to: ' + triggerLabel(trig), 'good');
      await refreshAll();
    } catch (e) { showBanner('Could not save shortcut: ' + (e && e.message ? e.message : e), 'error'); }
  }
  else if (action === 'heat') {
    const d = last14Days()[Number(el.dataset.index)];
    if (d) {
      state.heatDetail = d.key + ' · ' + d.count + ' folder note' + (d.count === 1 ? '' : 's') + ' updated';
      const elDetail = $('heatDetail');
      if (elDetail) elDetail.textContent = state.heatDetail;
    }
  }
  else if (action === 'relink') {
    const i = Number(el.dataset.index);
    const o = state.orphans[i];
    const input = $('orphan-' + i);
    const newPath = input ? input.value.trim() : '';
    if (!o || !newPath) { showBanner('Enter the new folder path first.', 'error'); return; }
    const resp = await safe(invoke('relink_orphan', { folderUid: o.uid, newPath, newVolumeUuid: '' }), null);
    if (resp && resp.type === 'error') showBanner('Relink failed: ' + resp.message, 'error');
    else { showBanner('Folder relinked.', 'good'); await refreshAll(); }
  }
  else if (action === 'activate-license') {
    const key = ($('licInput') && $('licInput').value.trim()) || '';
    if (!key) { showBanner('Enter a license key first.', 'error'); return; }
    const resp = await safe(invoke('activate_license', { key }), null);
    if (resp && resp.type === 'license_info') {
      state.license = resp;
      showBanner('Offline license #' + resp.serial + ' activated.', 'good');
      await refreshAll();
    } else if (resp && resp.type === 'error') {
      showBanner('License rejected: ' + resp.message, 'error');
    } else {
      showBanner('Could not reach the local agent to verify the license.', 'error');
    }
  }
  else if (action === 'draft-assist') {
    const path = ($('draftPath') && $('draftPath').value.trim()) || '';
    if (!path) { showBanner('Enter a folder path for draft assist.', 'error'); return; }
    const resp = await safe(invoke('draft_assist', { path }), null);
    const out = $('draftResult');
    if (resp && resp.type === 'draft_suggestion') {
      if (out) out.textContent = resp.summary + ' (model: ' + resp.model_used + ')';
    } else if (resp && resp.type === 'error') {
      if (out) out.textContent = 'Error: ' + resp.message;
    } else if (out) {
      out.textContent = 'Could not reach the local agent.';
    }
  }
  else if (action === 'export') {
    const format = ($('expFormat') && $('expFormat').value) || 'json';
    const includePrivate = !!($('expPrivate') && $('expPrivate').checked);
    const resp = await safe(invoke('export_all', { format, includePrivate }), null);
    if (resp && resp.type === 'export_data') {
      state.exportResult = { format: resp.format, content: resp.content };
      render();
      showBanner('Export ready.', 'good');
    } else if (resp && resp.type === 'error') {
      showBanner('Export failed: ' + resp.message, 'error');
    } else {
      showBanner('Could not reach the local agent to export.', 'error');
    }
  }
  else if (action === 'copy-export') {
    const out = $('expOut');
    if (!out) return;
    out.select();
    try {
      await navigator.clipboard.writeText(out.value);
      showBanner('Copied export to clipboard.', 'good');
    } catch (_) {
      try { document.execCommand('copy'); showBanner('Copied export to clipboard.', 'good'); }
      catch (e) { showBanner('Copy failed — select the text and copy manually.', 'error'); }
    }
  }
  else if (action === 'download-export') {
    const out = $('expOut');
    if (!out || !state.exportResult) return;
    const fmt = el.dataset.format || state.exportResult.format || 'json';
    const mime = fmt === 'json' ? 'application/json' : fmt === 'csv' ? 'text/csv' : fmt === 'html' ? 'text/html' : 'text/markdown';
    const a = document.createElement('a');
    a.href = URL.createObjectURL(new Blob([out.value], { type: mime }));
    a.download = 'foldernote-export.' + fmt;
    document.body.appendChild(a);
    a.click();
    a.remove();
  }
  else if (action === 'bulk-add') { openBulkAdd(); }
  else if (action === 'bulk-clear') { state.selected.clear(); render(); }
  else if (action === 'bulk-status') {
    const status = ($('bulkStatus') && $('bulkStatus').value) || '';
    if (!status) { showBanner('Choose a status first.', 'error'); return; }
    const paths = [...state.selected];
    if (!paths.length) return;
    let ok = 0, failed = 0;
    for (const p of paths) {
      try {
        const found = await fetchNoteForEdit(p);
        if (!found) throw new Error('not found');
        await saveNoteObject(p, found.note, found.tags, { status });
        ok++;
      } catch (_) { failed++; }
    }
    showBanner('Updated status on ' + ok + ' note' + (ok === 1 ? '' : 's') + (failed ? ' · ' + failed + ' failed' : ''), failed ? 'error' : 'good');
    await refreshAll();
  }
  else if (action === 'bulk-tag') {
    const tag = (($('bulkTag') && $('bulkTag').value) || '').trim();
    if (!tag) { showBanner('Enter a tag to add.', 'error'); return; }
    const paths = [...state.selected];
    if (!paths.length) return;
    let ok = 0, failed = 0;
    for (const p of paths) {
      try {
        const found = await fetchNoteForEdit(p);
        if (!found) throw new Error('not found');
        const tags = found.tags.includes(tag) ? found.tags : found.tags.concat([tag]);
        await saveNoteObject(p, found.note, tags, {});
        ok++;
      } catch (_) { failed++; }
    }
    showBanner('Added #' + tag + ' to ' + ok + ' note' + (ok === 1 ? '' : 's') + (failed ? ' · ' + failed + ' failed' : ''), failed ? 'error' : 'good');
    await refreshAll();
  }
  else if (action === 'bulk-delete') {
    const paths = [...state.selected];
    if (!paths.length) return;
    const okConfirm = await confirmDialog(
      'Delete selected notes?',
      'Delete ' + paths.length + ' selected FolderNote' + (paths.length === 1 ? '' : 's') + '?\n\nThe folders themselves will not be touched.',
      'Delete ' + paths.length,
      true
    );
    if (!okConfirm) return;
    let ok = 0, failed = 0;
    for (const p of paths) {
      const resp = await safe(invoke('delete_note', { path: p }), null);
      if (resp && resp.type === 'ack') ok++; else failed++;
    }
    state.selected.clear();
    showBanner('Deleted ' + ok + ' note' + (ok === 1 ? '' : 's') + (failed ? ' · ' + failed + ' failed' : ''), failed ? 'error' : 'good');
    await refreshAll();
  }
}
