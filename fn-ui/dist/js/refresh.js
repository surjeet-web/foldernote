// Data loading: pulls every slice of state from the local agent in parallel.
import { invoke, safe } from './api.js';
import { state } from './store.js';
import { render } from './views.js';

export async function refreshAll() {
  const [notesResp, orphansResp, activityResp, status, trigger, userNumber, peekResp, widgetsResp, syncResp] = await Promise.all([
    safe(invoke('list_notes', { tag:null, status:null, limit:500 }), null),
    safe(invoke('list_orphans'), null),
    safe(invoke('activity_summary'), null),
    safe(invoke('get_app_status'), null),
    safe(invoke('get_shortcut_trigger'), 'always'),
    safe(invoke('get_user_number'), state.userNumber),
    safe(invoke('get_peek_config'), null),
    safe(invoke('list_widgets'), null),
    safe(invoke('get_sync_status'), null)
  ]);
  if (peekResp && peekResp.type === 'peek_config_data' && peekResp.config) state.peekConfig = peekResp.config;
  if (widgetsResp && widgetsResp.type === 'widgets_data') state.customWidgets = widgetsResp.custom || [];
  if (syncResp && syncResp.type === 'sync_status' && syncResp.status) state.syncStatus = syncResp.status;
  if (typeof userNumber === 'number' && userNumber > 0) state.userNumber = userNumber;
  if (status) {
    state.status = status;
    state.status.shortcut_trigger = trigger || status.shortcut_trigger || 'always';
    state.license = status.license || state.license;
  }
  state.notes = notesResp && notesResp.type === 'search_results' ? notesResp.hits : [];
  const validPaths = new Set(state.notes.map(n => n.path));
  state.selected = new Set([...state.selected].filter(p => validPaths.has(p)));
  state.orphans = orphansResp && orphansResp.type === 'orphans'
    ? orphansResp.items.map(([uid, path]) => ({ uid, path })) : [];
  if (activityResp && activityResp.type === 'activity_summary') {
    state.activity = {
      total_notes: activityResp.total_notes || 0,
      private_notes: activityResp.private_notes || 0,
      orphan_folders: activityResp.orphan_folders || 0,
      active_days: activityResp.active_days || []
    };
  } else {
    state.activity = {
      total_notes: state.notes.length,
      private_notes: state.license && state.license.activated ? state.activity.private_notes : 0,
      orphan_folders: state.orphans.length,
      active_days: []
    };
  }
  state.loading = false;
  render();
}
