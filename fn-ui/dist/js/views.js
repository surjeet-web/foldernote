// Pure view renderers: every function returns an HTML string from `state`.
import { TRIGGERS, triggerLabel, BUILTIN_WIDGETS, ACCENT_PRESETS } from './constants.js';
import { $ } from './dom.js';
import { esc } from './api.js';
import { state } from './store.js';
import { fmtTimer, fmtBytesUi, matches, last14Days } from './format.js';
import { bindStudioControls } from './timer.js';
import { bindMotionPress, updateNavPill } from './motion.js';

export function renderStatus() {
  const s = state.status || {};
  const ready = !!s.agent_ready;
  $('agentDot').className = 'dot ' + (ready ? 'good' : 'bad');
  $('agentLabel').textContent = ready ? 'Agent connected' : 'Agent offline';
  $('agentMeta').textContent = ready
    ? 'v' + (s.agent_version || '?') + ' · ' + (s.noted_count ?? 0) + ' noted folders'
    : 'Could not reach the local agent.';
  const badge = $('userBadge');
  badge.hidden = false;
  badge.textContent = 'You are user #' + state.userNumber;
}

export function offlineNotice() {
  const s = state.status;
  if (s && !s.agent_ready) {
    return '<div class="banner error">Local agent is not reachable yet. <button class="btn-soft small" data-action="refresh" style="margin-left:8px">Retry</button></div>';
  }
  return '';
}

export function folderRow(n, selectable) {
  const tags = (n.tags || []).map(t => '<span class="tag">#' + esc(t) + '</span>').join('');
  const check = selectable
    ? '<input type="checkbox" class="row-check" data-check="' + esc(n.path) + '" aria-label="Select ' + esc(n.title || n.path) + '" ' + (state.selected.has(n.path) ? 'checked' : '') + '/>'
    : '';
  return '<div class="folder-row">' +
    '<div class="folder-left">' + check +
      '<div class="folder-info">' +
        '<div class="folder-title">' + (n.pinned ? '<span class="pin">★</span>' : '') + esc(n.title || 'Untitled') +
          (n.status ? ' <span class="pill-status">' + esc(n.status) + '</span>' : '') + (tags ? ' ' + tags : '') + '</div>' +
        '<div class="folder-sub">' + esc(n.summary || 'No summary') + ' · <span class="mono">' + esc(n.path) + '</span></div>' +
      '</div>' +
    '</div>' +
    '<div class="row-actions">' +
      '<button class="btn-soft small" data-action="family" data-path="' + esc(n.path) + '" title="Show related folder versions and zips">Versions</button>' +
      '<button class="btn-soft small" data-action="copy-path" data-path="' + esc(n.path) + '" title="Copy folder path">Copy</button>' +
      '<button class="btn-soft small" data-action="edit" data-path="' + esc(n.path) + '">Edit</button>' +
      '<button class="btn-soft small" data-action="delete" data-path="' + esc(n.path) + '">Delete</button>' +
    '</div>' +
  '</div>';
}

export function filteredNotes() {
  return state.notes.filter(n => matches(n, state.search.trim().toLowerCase()));
}

export function emptyNotesHtml() {
  const trig = state.status && state.status.shortcut_trigger;
  const hold = trig && trig !== 'always' ? ' while holding <strong>' + esc(triggerLabel(trig).split(' +')[0]) + '</strong>' : '';
  return '<div class="empty">' +
    '<div class="empty-title">No FolderNotes yet</div>' +
    '<p>Right-click any folder in Finder and choose <strong>Add FolderNote</strong>' + hold + ', or create one here.</p>' +
    '<button class="btn-warm" data-action="add">+ Add your first note</button>' +
  '</div>';
}

export function renderLibraryRows() {
  const list = filteredNotes();
  if (!list.length) {
    return state.notes.length
      ? '<div class="empty">No notes match “' + esc(state.search) + '”.</div>'
      : emptyNotesHtml();
  }
  return list.map(n => folderRow(n, true)).join('');
}

export function renderDashboard() {
  const a = state.activity;
  const searchable = Math.max(0, (a.total_notes || 0) - (a.private_notes || 0));
  const days = last14Days();
  const maxCount = Math.max(1, ...days.map(d => d.count));
  const cells = days.map((d, i) => {
    const lvl = d.count === 0 ? '' : d.count >= maxCount && maxCount > 1 ? 'max' : d.count >= 2 ? 'hot' : 'warm';
    return '<button class="cell ' + lvl + '" data-action="heat" data-index="' + i + '" title="' + d.key + ': ' + d.count + ' note' + (d.count === 1 ? '' : 's') + ' updated"></button>';
  }).join('');
  const detail = state.heatDetail || 'Click any cell to see how many notes were updated that day.';

  const recent = state.notes.slice(0, 6);
  const recentHtml = recent.length ? recent.map(n => folderRow(n, false)).join('') : emptyNotesHtml();

  return '<div class="grid">' +
    '<div class="metrics">' +
      '<article class="metric hero"><div class="label">Annotated Folders</div><div class="value">' + (a.total_notes || 0) + '</div><div class="tagline">Folders with a FolderNote</div></article>' +
      '<article class="metric"><div class="label">Searchable (FTS5)</div><div class="value">' + searchable + '</div><div class="tagline">Public notes in full-text index</div></article>' +
      '<article class="metric"><div class="label">Private Locked</div><div class="value">' + (a.private_notes || 0) + '</div><div class="tagline">Excluded from search, sidecars &amp; exports</div></article>' +
    '</div>' +
    '<div class="col-main">' +
      '<section class="card">' +
        '<div class="card-head"><h2>Folder Note Activity</h2><span class="muted">Last 14 days</span></div>' +
        '<div class="heat">' + cells + '</div>' +
        '<div class="heat-labels"><span>' + days[0].key + '</span><span>Today</span></div>' +
        '<div class="detail" id="heatDetail">' + esc(detail) + '</div>' +
      '</section>' +
      '<section class="card">' +
        '<div class="card-head"><h2>Recent Annotated Folders</h2><button class="btn-warm small" data-action="add">+ Add Note</button></div>' +
        recentHtml +
      '</section>' +
    '</div>' +
    '<div class="col-side">' +
      '<section class="card">' +
        '<div class="card-head"><h2>Your FolderNote ID</h2></div>' +
        '<div class="user-hero">You are user #' + state.userNumber + '</div>' +
        '<p class="hint" style="margin:8px 0 0">Early access member. Your number moves up by 1–2 every time you open FolderNote.</p>' +
      '</section>' +
      '<section class="card">' +
        '<div class="card-head"><h2>Quick actions</h2></div>' +
        '<div class="row">' +
          '<button class="btn-warm small" data-action="add">+ Add Note</button>' +
          '<button class="btn-soft small" data-action="go" data-page="widgets">✦ Widgets &amp; Tooltip</button>' +
          '<button class="btn-soft small" data-action="go" data-page="sync">☁ iCloud &amp; Backup</button>' +
          '<button class="btn-soft small" data-action="bulk-add">Bulk add folders</button>' +
          '<button class="btn-soft small" data-action="go" data-page="library">Search folders</button>' +
          '<button class="btn-soft small" data-action="go" data-page="settings">Settings</button>' +
        '</div>' +
      '</section>' +
      (state.orphans.length ? '<section class="card"><div class="card-head"><h2>Orphaned folders</h2><span class="pill">' + state.orphans.length + '</span></div><p class="hint" style="margin:0 0 10px">Some noted folders moved or were deleted.</p><button class="btn-soft small" data-action="go" data-page="orphans">Review orphans</button></section>' : '') +
    '</div>' +
  '</div>';
}

export function renderLibrary() {
  const list = filteredNotes();
  const allChecked = list.length > 0 && list.every(n => state.selected.has(n.path));
  return '<section class="card">' +
    '<div class="card-head"><h2>All notes</h2><div class="row"><span class="muted" id="libCount">' + list.length + ' note' + (list.length === 1 ? '' : 's') + '</span><button class="btn-warm small" data-action="bulk-add">+ Bulk add folders</button></div></div>' +
    '<div class="field" style="margin-bottom:12px"><input id="libSearch" value="' + esc(state.search) + '" placeholder="Search folders — tag:client status:active path:Projects …" aria-label="Search notes"/></div>' +
    (state.notes.length ? '<div class="bulk-bar" id="bulkBar"' + (state.selected.size ? '' : ' hidden') + '>' +
      '<strong id="bulkCount">' + state.selected.size + ' selected</strong>' +
      '<select id="bulkStatus" aria-label="Status for selected notes"><option value="">Set status…</option><option>Active</option><option>Waiting</option><option>Archive</option><option>Delete-later</option></select>' +
      '<button class="btn-dark small" data-action="bulk-status">Apply</button>' +
      '<input id="bulkTag" placeholder="Add tag…" aria-label="Tag to add to selected notes"/>' +
      '<button class="btn-soft small" data-action="bulk-tag">Add tag</button>' +
      '<button class="btn-danger small" data-action="bulk-delete">Delete selected</button>' +
      '<button class="btn-soft small" data-action="bulk-clear">Clear</button>' +
      '</div>' : '') +
    (state.notes.length ? '<label class="inline-check" style="margin-bottom:10px"><input type="checkbox" id="selectAll" ' + (allChecked ? 'checked' : '') + '/> Select all shown</label>' : '') +
    '<div id="libList">' + renderLibraryRows() + '</div>' +
  '</section>';
}

export function renderOrphans() {
  if (!state.orphans.length) {
    return '<section class="card"><div class="card-head"><h2>Orphaned folders</h2></div>' +
      '<div class="empty"><div class="empty-title">No orphaned folders</div><p>Every noted folder still exists at its recorded path.</p></div></section>';
  }
  const rows = state.orphans.map((o, i) =>
    '<div class="folder-row"><div class="folder-info">' +
      '<div class="folder-title">Missing folder</div>' +
      '<div class="folder-sub mono">' + esc(o.path) + '</div>' +
      '<div class="row" style="margin-top:8px"><input id="orphan-' + i + '" placeholder="New path, e.g. /Users/you/Desktop/' + esc(o.path.split('/').filter(Boolean).pop() || 'Folder') + '"/></div>' +
    '</div>' +
    '<div class="row-actions"><button class="btn-warm small" data-action="relink" data-index="' + i + '">Relink</button></div></div>'
  ).join('');
  return '<section class="card"><div class="card-head"><h2>Orphaned folders</h2><span class="pill">' + state.orphans.length + '</span></div>' +
    '<p class="hint">These noted folders no longer exist at their recorded path. Enter the new location to relink them.</p>' + rows + '</section>';
}

export function renderLicense() {
  const lic = state.license || {};
  const box = lic.activated
    ? '<div class="status-box ok"><span class="dot good"></span>License #' + esc(lic.serial) + ' is active on this machine.</div>'
    : '<div class="status-box warn"><span class="dot bad"></span>No license activated yet — paste your key below to verify it offline.</div>';
  return '<div class="stack">' +
    '<section class="card">' +
      '<div class="card-head"><h2>Your user number</h2></div>' +
      '<div class="user-hero">You are user #' + state.userNumber + '</div>' +
      '<p class="hint" style="margin:8px 0 0">Early access member — this number moves up by 1–2 every time you open FolderNote.</p>' +
    '</section>' +
    '<section class="card">' +
      '<div class="card-head"><h2>Offline License</h2><span class="pill">Ed25519</span></div>' +
      '<p class="hint">Enter your license key to verify and activate it locally. Verification runs entirely offline — nothing is sent over the network.</p>' +
      box +
      '<div class="row"><input id="licInput" placeholder="Paste your license key" autocomplete="off" spellcheck="false" aria-label="License key"/><button class="btn-dark" data-action="activate-license">Verify &amp; Activate</button></div>' +
    '</section>' +
    '<section class="card">' +
      '<div class="card-head"><h2>AI Prompt-Injection Guard</h2></div>' +
      '<p class="hint">Draft assist reads only sanitized filenames and extensions — never file contents — and wraps them in untrusted tags before generating a one-line summary.</p>' +
      '<div class="row"><input id="draftPath" placeholder="/path/to/folder"/><button class="btn-soft" data-action="draft-assist">Draft Summary</button></div>' +
      '<div class="detail" id="draftResult"></div>' +
    '</section>' +
    '<section class="card">' +
      '<div class="card-head"><h2>Privacy rules</h2></div>' +
      '<p class="hint" style="margin:0">Private notes are never written to the FTS index, .foldernote.md sidecars, desktop.ini, Finder Comments, or plaintext exports. desktop.ini is never written inside .git folders. Shell extension IPC is capped at 100 ms and backups keep the latest 14 daily snapshots.</p>' +
    '</section>' +
  '</div>';
}

export function renderExport() {
  let result = '';
  if (state.exportResult) {
    result = '<div style="margin-top:14px"><textarea id="expOut" class="export-out" readonly>' + esc(state.exportResult.content) + '</textarea>' +
      '<div class="row"><button class="btn-soft" data-action="copy-export">Copy</button><button class="btn-soft" data-action="download-export" data-format="' + esc(state.exportResult.format) + '">Download</button></div></div>';
  }
  return '<section class="card">' +
    '<div class="card-head"><h2>Export Notes</h2></div>' +
    '<p class="hint">Export your annotated folders as JSON, CSV, Markdown or HTML. Private notes are skipped automatically unless you explicitly include them.</p>' +
    '<div class="row">' +
      '<select id="expFormat"><option value="json">JSON</option><option value="csv">CSV</option><option value="md">Markdown</option><option value="html">HTML</option></select>' +
      '<label class="inline-check"><input type="checkbox" id="expPrivate"/> Include private notes</label>' +
      '<button class="btn-warm" data-action="export">Export</button>' +
    '</div>' + result +
  '</section>';
}

export function renderSettings() {
  const s = state.status || {};
  const current = s.shortcut_trigger || 'always';
  const choices = TRIGGERS.map(t =>
    '<button class="choice ' + (t.id === current ? 'sel' : '') + '" data-action="choose-trigger" data-trigger="' + t.id + '">' +
      '<strong>' + esc(t.label) + '</strong><small>' + esc(t.desc) + '</small></button>'
  ).join('');
  return '<div class="stack">' +
    '<section class="card">' +
      '<div class="card-head"><h2>Finder right-click shortcut</h2><span class="muted">Current: ' + esc(triggerLabel(current)) + '</span></div>' +
      '<p class="hint">The FolderNote item always appears in Finder\'s right-click menu. Pick a hold-key shortcut if you like — while the key is not held, the menu item shows a hint like “Add FolderNote (Q + Right-click)”. Clicking it always works.</p>' +
      '<div class="choice-grid">' + choices + '</div>' +
    '</section>' +
    '<section class="card">' +
      '<div class="card-head"><h2>macOS setup</h2></div>' +
      '<div class="status-box ' + (s.accessibility_trusted ? 'ok' : 'warn') + '"><span class="dot ' + (s.accessibility_trusted ? 'good' : 'bad') + '"></span>' +
        '<div class="perm-info"><strong>Accessibility</strong> · ' + (s.accessibility_trusted ? 'granted' : 'not granted') +
        '<div class="perm-sub">' + (s.accessibility_trusted ? 'Hover Peek Card and folder lookup under the cursor are active.' : 'Needed so FolderNote can detect the folder under your cursor. Click Grant Permission, turn FolderNote ON in System Settings → Privacy &amp; Security → Accessibility, then click Refresh status.') + '</div></div>' +
        '<button class="btn-dark small" data-action="grant-accessibility">Grant Permission</button>' +
        '<button class="btn-soft small" data-action="open-accessibility">Open Settings</button>' +
        '<button class="btn-soft small" data-action="reset-accessibility" title="Clear the saved Accessibility permission and ask macOS again">Reset &amp; Re-grant</button></div>' +
      '<div class="status-box ' + (s.finder_extension_enabled ? 'ok' : 'warn') + '"><span class="dot ' + (s.finder_extension_enabled ? 'good' : 'bad') + '"></span>' +
        '<div class="perm-info"><strong>Finder Sync extension</strong> · ' + (s.finder_extension_enabled ? 'enabled' : 'not enabled') +
        '<div class="perm-sub">Adds “Add FolderNote” / “Edit FolderNote” to Finder right-click menus and folder badges.</div></div>' +
        '<button class="btn-soft small" data-action="enable-extension">Enable</button>' +
        '<button class="btn-soft small" data-action="open-extensions">Settings</button></div>' +
      '<div class="status-box ' + (s.launch_at_login ? 'ok' : 'warn') + '"><span class="dot ' + (s.launch_at_login ? 'good' : 'bad') + '"></span>' +
        '<div class="perm-info"><strong>Launch at Login</strong> · ' + (s.launch_at_login ? 'enabled' : 'off') +
        '<div class="perm-sub">Automatically starts the lightweight <span class="mono">fn-agent</span> background helper when you sign in to macOS so instant hover previews (images, ZIP, HTML, SVG, code &amp; notes) work immediately without opening this window.</div></div>' +
        '<button class="switch-btn ' + (s.launch_at_login ? 'on' : '') + '" role="switch" aria-checked="' + (!!s.launch_at_login) + '" data-action="toggle-launch-login" aria-label="Toggle Launch at Login"><i></i></button></div>' +
      '<div class="row" style="margin-top:12px"><button class="btn-warm" data-action="open-onboarding">Re-run setup guide</button>' +
      '<button class="btn-soft" data-action="refresh">Refresh status</button></div>' +
    '</section>' +
    '<section class="card">' +
      '<div class="card-head"><h2>Stop FolderNote</h2><span class="pill">Full shutdown</span></div>' +
      '<p class="hint">Use this if FolderNote, its background agent or the Finder extension is stuck. It force-quits the FolderNote window, the <span class="mono">fn-agent</span> background daemon and the Finder Sync extension helper process. Your notes stay saved.</p>' +
      '<div class="row"><button class="btn-kill" data-action="quit-app">⏻ Force Quit FolderNote Completely</button></div>' +
    '</section>' +
    '<section class="card">' +
      '<div class="card-head"><h2>About</h2></div>' +
      '<p class="hint" style="margin:0">FolderNote v1.0.0 · Agent ' + (s.agent_ready ? 'connected (v' + esc(s.agent_version || '?') + ')' : 'offline') + ' · IPC endpoint <span class="mono">' + esc(s.endpoint || '/tmp/foldernote.sock') + '</span></p>' +
    '</section>' +
  '</div>';
}

export function renderTooltipPreviewHtml() {
  const c = state.peekConfig;
  const has = id => (c.enabled_widgets || []).includes(id);
  const dark = c.theme === 'dark' || (c.theme === 'auto' && window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches);
  const accent = c.accent_hex || '#D95F1E';
  const secs = [];
  if (has('summary')) secs.push('<div class="bp-sec"><strong>Original Purpose</strong><span>A CRM for small businesses.</span></div>');
  if (has('body')) secs.push('<div class="bp-sec"><strong>Progress</strong><span>Authentication complete. Billing UI in review.</span></div>');
  if (has('checklist')) secs.push('<div class="bp-sec"><strong>Next Steps</strong><span>✓ 2/4 tasks · Finish the billing module.</span></div>');
  if (has('version_family')) secs.push('<div class="bp-sec"><strong style="color:' + esc(accent) + '">Version Family · crm-app (3 items)</strong><span>• crm-app-v1.3  (current)\n  crm-app-v1.3.zip  (zip · 4 MB)\n  crm-app-v1.2</span></div>');
  if (has('review_countdown')) secs.push('<div class="bp-sec"><strong>Review</strong><span>Due in 3 day(s)</span></div>');
  if (has('quick_links')) secs.push('<div class="bp-sec"><strong>Links</strong><span>https://github.com/acme/crm</span></div>');
  if (has('word_count')) secs.push('<div class="bp-sec"><strong>Length</strong><span>42 words</span></div>');
  if (has('last_updated')) secs.push('<div class="bp-sec"><strong>Last Updated</strong><span>2h ago</span></div>');
  state.customWidgets.filter(w => w.enabled).forEach(w => {
    secs.push('<div class="bp-sec"><strong>' + esc((w.icon || '✦') + ' ' + w.label) + '</strong><span>' + esc(w.body.replaceAll('{{title}}', 'CRM Project')) + '</span></div>');
  });
  const foot = [];
  if (has('tags')) foot.push('#client #crm');
  if (has('stats')) foot.push('48 items · 12 MB');
  return '<div id="liveBubble" class="bubble-preview ' + (dark ? 'dark' : '') + '" style="width:' + Math.min(c.width, 460) + 'px;max-height:' + c.max_height + 'px;border-radius:' + c.corner_radius + 'px;font-size:' + (13 * c.font_scale).toFixed(1) + 'px;' + (c.show_arrow ? 'border-left:3px solid ' + esc(accent) + ';' : '') + '">' +
    '<div class="bp-head"><div><strong>Project:</strong> ' + (has('pinned') ? '<span style="color:' + esc(accent) + '">★</span> ' : '') + 'CRM Project</div>' +
      (has('status') ? '<span style="color:' + esc(accent) + ';font-size:.84em;font-weight:600">Active</span>' : '') + '</div>' +
    secs.join('') +
    (foot.length ? '<div class="bp-foot">' + esc(foot.join('  ·  ')) + '</div>' : '') +
  '</div>';
}

export function renderWidgets() {
  const c = state.peekConfig;
  const enabledSet = new Set(c.enabled_widgets || []);
  const tiles = BUILTIN_WIDGETS.map(w => {
    const on = enabledSet.has(w.id);
    return '<div class="widget-tile ' + (on ? 'on' : '') + '">' +
      '<div class="widget-icon">' + esc(w.icon) + '</div>' +
      '<div class="widget-meta"><strong>' + esc(w.name) + '</strong><small>' + esc(w.desc) + '</small></div>' +
      '<button class="switch-btn ' + (on ? 'on' : '') + '" role="switch" aria-checked="' + on + '" data-action="toggle-widget" data-widget="' + w.id + '" aria-label="Toggle ' + esc(w.name) + '"><i></i></button>' +
    '</div>';
  }).join('');

  const customRows = state.customWidgets.length
    ? state.customWidgets.map(w =>
        '<div class="folder-row"><div class="folder-info">' +
          '<div class="folder-title">' + esc((w.icon || '✦') + ' ' + (w.name || w.label)) + (w.scope_tag ? ' <span class="tag">#' + esc(w.scope_tag) + '</span>' : ' <span class="tag">all folders</span>') + '</div>' +
          '<div class="folder-sub">' + esc(w.label) + ' — ' + esc(w.body) + '</div>' +
        '</div>' +
        '<div class="row-actions">' +
          '<button class="switch-btn ' + (w.enabled ? 'on' : '') + '" data-action="toggle-custom-widget" data-wid="' + esc(w.id) + '" aria-label="Toggle custom widget"><i></i></button>' +
          '<button class="btn-soft small" data-action="delete-custom-widget" data-wid="' + esc(w.id) + '">Delete</button>' +
        '</div></div>'
      ).join('')
    : '<div class="empty" style="padding:18px"><div class="empty-title">No custom widgets yet</div><p>Click <strong>+ Build Custom Widget</strong> or ask your AI agent via UTCP (<span class="mono">http://127.0.0.1:47810/utcp</span>) to create unlimited widgets.</p></div>';

  const swatches = ACCENT_PRESETS.map(a =>
    '<button class="swatch ' + (c.accent_hex.toLowerCase() === a.hex.toLowerCase() ? 'sel' : '') + '" style="background:' + a.hex + '" title="' + a.name + '" data-action="peek-accent" data-hex="' + a.hex + '" aria-label="' + a.name + '"></button>'
  ).join('');

  return '<div class="stack">' +
    '<div class="agent-banner">' +
      '<div style="flex:1;min-width:240px">' +
        '<strong>✦ 13 Built-in Widgets + Unlimited Custom Widgets with Your AI Agent</strong>' +
        '<p class="hint" style="margin:5px 0 0">Toggle any built-in widget below, or connect any AI agent to the local UTCP server (<span class="mono">http://127.0.0.1:47810/utcp</span>) using <span class="mono">create_widget</span> to build custom todo trackers, timers, deploy links, client billing cards, git reminders, and anything else straight inside your Finder tooltip.</p>' +
      '</div>' +
      '<div class="row"><button class="btn-soft small" data-action="copy-agent-prompt">Copy Agent Prompt</button><button class="btn-warm small" data-action="new-widget">+ Build Custom Widget</button></div>' +
    '</div>' +

    '<div class="studio-grid">' +
      '<div class="studio-left">' +
        '<section class="card">' +
          '<div class="card-head"><h2>Tooltip Customizer</h2><span class="pill-status">Live</span></div>' +
          '<div class="slider-row"><div class="slider-head"><span>Width</span><span id="lblW">' + Math.round(c.width) + ' px</span></div><input id="slWidth" type="range" min="280" max="560" step="4" value="' + c.width + '"/></div>' +
          '<div class="slider-row"><div class="slider-head"><span>Max height (scrollable past this)</span><span id="lblH">' + Math.round(c.max_height) + ' px</span></div><input id="slHeight" type="range" min="160" max="520" step="4" value="' + c.max_height + '"/></div>' +
          '<div class="slider-row"><div class="slider-head"><span>Font scale</span><span id="lblF">' + Number(c.font_scale).toFixed(2) + '×</span></div><input id="slFont" type="range" min="0.85" max="1.35" step="0.05" value="' + c.font_scale + '"/></div>' +
          '<div class="slider-row"><div class="slider-head"><span>Corner radius</span><span id="lblR">' + Math.round(c.corner_radius) + ' px</span></div><input id="slRadius" type="range" min="6" max="22" step="1" value="' + c.corner_radius + '"/></div>' +
          '<div class="slider-row"><div class="slider-head"><span>Hover delay</span><span id="lblD">' + Math.round(c.dwell_ms) + ' ms</span></div><input id="slDwell" type="range" min="200" max="1500" step="50" value="' + c.dwell_ms + '"/></div>' +
          '<div class="two" style="margin-bottom:12px">' +
            '<div class="field" style="margin:0"><label>Tooltip Theme</label><select id="selPeekTheme">' +
              '<option value="auto" ' + (c.theme === 'auto' ? 'selected' : '') + '>Auto (match macOS)</option>' +
              '<option value="light" ' + (c.theme === 'light' ? 'selected' : '') + '>Light</option>' +
              '<option value="dark" ' + (c.theme === 'dark' ? 'selected' : '') + '>Dark</option>' +
            '</select></div>' +
            '<div class="field" style="margin:0"><label>Speech-bubble arrow</label><div class="checks"><button class="switch-btn ' + (c.show_arrow ? 'on' : '') + '" data-action="toggle-arrow" aria-label="Toggle arrow"><i></i></button><span class="muted">' + (c.show_arrow ? 'Shown' : 'Hidden') + '</span></div></div>' +
          '</div>' +
          '<div class="field"><label>Accent color</label><div class="swatch-row">' + swatches + '</div></div>' +
          '<div class="row"><button class="btn-warm" data-action="save-peek-config">Save &amp; Apply Live</button><button class="btn-soft" data-action="reset-peek-config">Reset defaults</button></div>' +
        '</section>' +
        (enabledSet.has('timer') ? '<section class="card">' +
          '<div class="card-head"><h2>⏱ Focus Timer Widget</h2><span class="muted">' + (state.timerRunning ? 'Running' : 'Paused') + '</span></div>' +
          '<div class="timer-readout" id="timerDisplay">' + fmtTimer(state.timerSecs) + '</div>' +
          '<div class="row">' +
            '<button class="btn-warm small" data-action="timer-toggle">' + (state.timerRunning ? 'Pause' : 'Start') + '</button>' +
            '<button class="btn-soft small" data-action="timer-reset">Reset</button>' +
            '<button class="btn-soft small" data-action="timer-preset" data-mins="5">5m</button>' +
            '<button class="btn-soft small" data-action="timer-preset" data-mins="15">15m</button>' +
            '<button class="btn-soft small" data-action="timer-preset" data-mins="25">25m</button>' +
            '<button class="btn-soft small" data-action="timer-preset" data-mins="50">50m</button>' +
          '</div>' +
        '</section>' : '') +
      '</div>' +

      '<div class="studio-right">' +
        '<section class="card">' +
          '<div class="card-head"><h2>Live Tooltip Preview</h2><span class="muted">Updates as you customize</span></div>' +
          '<div class="preview-stage" id="previewStage"><div class="folder-glyph">📁</div>' + renderTooltipPreviewHtml() + '</div>' +
          '<p class="hint" style="margin:10px 0 0">Drag the sliders on the left to adjust size, font scale, corner roundness, and hover delay. Click <strong>Save &amp; Apply Live</strong> to push instantly to Finder.</p>' +
        '</section>' +
        '<section class="card">' +
          '<div class="card-head"><h2>Your Custom Widgets</h2><button class="btn-soft small" data-action="new-widget">+ New</button></div>' +
          customRows +
        '</section>' +
      '</div>' +
    '</div>' +

    '<section class="card">' +
      '<div class="card-head"><h2>Built-in Widgets (13)</h2><span class="muted">' + enabledSet.size + ' active</span></div>' +
      '<div class="widget-grid">' + tiles + '</div>' +
    '</section>' +
  '</div>';
}

export function renderSnapshotRows(list, emptyText) {
  if (!list.length) {
    return '<div class="empty" style="padding:14px"><p style="margin:0">' + esc(emptyText) + '</p></div>';
  }
  return list.map(sn => {
    const dt = sn.modified_at ? new Date(sn.modified_at * 1000).toLocaleString() : '—';
    const badges = [
      '<span class="pill-status">' + esc(sn.location === 'icloud' ? 'iCloud Drive' : sn.location === 'custom' ? 'Cloud Folder' : 'Local') + '</span>',
      sn.encrypted ? '<span class="tag">E2E Encrypted</span>' : '',
      sn.note_count != null ? '<span class="tag">' + sn.note_count + ' notes</span>' : ''
    ].filter(Boolean).join(' ');
    return '<div class="folder-row">' +
      '<div class="folder-info">' +
        '<div class="folder-title">' + esc(sn.name) + ' ' + badges + '</div>' +
        '<div class="folder-sub mono">' + esc(fmtBytesUi(sn.size_bytes)) + ' · ' + esc(dt) + '</div>' +
      '</div>' +
      '<div class="row-actions">' +
        '<button class="btn-soft small" data-action="reveal-path" data-path="' + esc(sn.path) + '">Reveal</button>' +
        '<button class="btn-dark small" data-action="restore-snapshot" data-path="' + esc(sn.path) + '" data-name="' + esc(sn.name) + '" data-enc="' + (sn.encrypted ? '1' : '0') + '">Restore</button>' +
      '</div>' +
    '</div>';
  }).join('');
}

export function renderSync() {
  const s = state.syncStatus || {
    enabled:false, provider:'off', icloud_available:false,
    icloud_path:'~/Library/Mobile Documents/com~apple~CloudDocs/FolderNote',
    sync_readable:false, sync_writable:false, tcc_restricted:false,
    encrypted:false, has_session_passphrase:false,
    last_backup_at:null, remote_last_backup_at:null, local_last_backup_at:null, last_sync_pull_at:null,
    snapshot_count:0, local_backup_count:0, change_files_synced:0,
    snapshots:[], activity:[], last_error:null
  };
  const remoteLast = s.remote_last_backup_at ? new Date(s.remote_last_backup_at * 1000).toLocaleString() : 'Never';
  const localLast = s.local_last_backup_at ? new Date(s.local_last_backup_at * 1000).toLocaleString() : 'Never';
  const pullText = s.last_sync_pull_at ? new Date(s.last_sync_pull_at * 1000).toLocaleString() : null;
  const allSnaps = Array.isArray(s.snapshots) ? s.snapshots : [];
  const cloudSnaps = allSnaps.filter(x => x.location !== 'local');
  const localSnaps = allSnaps.filter(x => x.location === 'local');
  const targetDir = s.sync_dir || s.icloud_path;

  let statusClass = 'warn', dotClass = 'bad', statusHead = '';
  if (s.enabled && s.last_error) {
    statusClass = 'warn'; dotClass = 'bad';
    statusHead = 'Sync needs attention: ' + s.provider;
  } else if (s.enabled && s.sync_writable && !s.tcc_restricted) {
    statusClass = 'ok'; dotClass = 'good';
    statusHead = 'Connected & verified (' + cloudSnaps.length + ' real file' + (cloudSnaps.length === 1 ? '' : 's') + ' in ' + (s.provider === 'icloud' ? 'iCloud Drive' : 'cloud folder') + ')';
  } else if (s.enabled && s.sync_writable && s.tcc_restricted) {
    statusClass = 'ok'; dotClass = 'good';
    statusHead = 'Connected — direct backups verified (' + cloudSnaps.length + ' file' + (cloudSnaps.length === 1 ? '' : 's') + '), folder listing hidden by macOS TCC';
  } else if (s.enabled) {
    statusClass = 'warn'; dotClass = 'bad';
    statusHead = 'Connected to ' + s.provider + ' (checking permissions…)';
  } else if (s.icloud_available) {
    statusHead = 'iCloud Drive detected on this Mac — ready to connect';
  } else {
    statusHead = 'Local backups only (iCloud Drive not detected yet)';
  }

  const tccHint = s.enabled && s.tcc_restricted
    ? '<div class="banner info" style="display:flex;align-items:center;justify-content:space-between;gap:12px;flex-wrap:wrap">' +
        '<span>macOS hides directory listings (<span class="mono">ls</span> / <span class="mono">readdir</span>) inside iCloud Drive on ad-hoc builds. FolderNote tracks &amp; verifies your real backup files directly via <span class="mono">manifest.json</span>. Grant Full Disk Access to let Finder scans list every file, or pick a custom folder.</span>' +
        '<button class="btn-soft small" data-action="open-fda">Open Full Disk Access</button>' +
      '</div>'
    : '';

  const encHint = s.encrypted && !s.has_session_passphrase
    ? '<div class="banner info">Encryption is enabled for backups, but no passphrase is active in this session yet (it is never saved in plaintext). Re-enter it below to write/decrypt encrypted snapshots &amp; <span class="mono">.fnsync</span> change files.</div>'
    : '';

  const activityRows = (s.activity && s.activity.length)
    ? s.activity.map(line => '<div class="folder-sub mono" style="padding:4px 0;border-bottom:1px solid var(--line-soft)">' + esc(line) + '</div>').join('')
    : '<p class="hint" style="margin:0">No sync events recorded yet. Click <strong>Backup Now</strong> or <strong>Sync Now</strong> to write and verify a real snapshot.</p>';

  return '<div class="stack">' +
    '<section class="card">' +
      '<div class="card-head"><h2>Your Own iCloud Drive Sync</h2><span class="pill-status">' + (s.enabled ? ('Connected · ' + esc(s.provider)) : 'Local only') + '</span></div>' +
      '<p class="hint">Every Mac user connects <strong>their own personal iCloud Drive</strong> (never a developer server). FolderNote writes verified SQLite/encrypted snapshots + <span class="mono">manifest.json</span> to <span class="mono">' + esc(targetDir) + '</span> plus a local 14-day safety mirror.</p>' +
      '<div class="status-box ' + statusClass + '">' +
        '<span class="dot ' + dotClass + '"></span>' +
        '<div class="perm-info"><strong>' + esc(statusHead) + '</strong>' +
        '<div class="perm-sub">Cloud backup: ' + esc(remoteLast) + ' (' + (s.snapshot_count || 0) + ') · Local mirror: ' + esc(localLast) + ' (' + (s.local_backup_count || 0) + ')' +
          (pullText ? ' · Last pull: ' + esc(pullText) : '') +
          (s.change_files_synced ? ' · ' + s.change_files_synced + ' .fnsync pushed' : '') +
          (s.encrypted ? ' · E2E encrypted' : '') +
        '</div></div>' +
      '</div>' +
      (s.last_error ? '<div class="banner error">' + esc(s.last_error) + '</div>' : '') +
      tccHint +
      encHint +
      '<div class="field"><label>Optional End-to-End Encryption Passphrase (ChaCha20-Poly1305 · held in memory only for this session)</label><input id="syncPass" type="password" placeholder="' + (s.has_session_passphrase ? 'Session passphrase active — leave blank to keep' : 'Leave blank for standard SQLite backup, or set a passphrase') + '" autocomplete="new-password"/></div>' +
      '<div class="row">' +
        '<button class="btn-warm" data-action="connect-icloud">☁ Connect My iCloud Drive</button>' +
        '<button class="btn-dark" data-action="sync-now">↻ Sync Now</button>' +
        '<button class="btn-soft" data-action="backup-now">Backup Now</button>' +
        '<button class="btn-soft" data-action="reveal-path" data-path="' + esc(targetDir) + '">Reveal in Finder</button>' +
        '<button class="btn-soft" data-action="restore-latest">Restore Latest</button>' +
        (s.enabled ? '<button class="btn-soft" data-action="disconnect-sync">Disconnect</button>' : '') +
      '</div>' +
    '</section>' +
    '<section class="card">' +
      '<div class="card-head"><h2>Cloud / iCloud Snapshots (' + cloudSnaps.length + ')</h2><button class="btn-soft small" data-action="reveal-path" data-path="' + esc(targetDir) + '">Open Folder</button></div>' +
      renderSnapshotRows(cloudSnaps, s.enabled ? 'No verified cloud snapshots yet — click Backup Now to write one.' : 'Connect iCloud Drive or choose a custom folder to start cloud backups.') +
    '</section>' +
    '<section class="card">' +
      '<div class="card-head"><h2>Local Safety Mirror (' + localSnaps.length + ')</h2><span class="tag">~/Library/Application Support/FolderNote/backups</span></div>' +
      renderSnapshotRows(localSnaps, 'No local backup files yet — click Backup Now to create one.') +
    '</section>' +
    '<section class="card">' +
      '<div class="card-head"><h2>Or Use Any Cloud / Backup Folder</h2><span class="tag">Dropbox · OneDrive · Drive · NAS</span></div>' +
      '<p class="hint">Pick any folder on disk via macOS\'s native folder picker, or paste a path below.</p>' +
      '<div class="row">' +
        '<input id="customSyncDir" value="' + esc(s.provider === 'custom' && s.sync_dir ? s.sync_dir : '') + '" placeholder="/Users/you/Dropbox/FolderNote"/>' +
        '<button class="btn-soft" data-action="pick-sync-folder">Choose Folder…</button>' +
        '<button class="btn-dark" data-action="connect-custom-sync">Connect Folder</button>' +
      '</div>' +
    '</section>' +
    '<section class="card">' +
      '<div class="card-head"><h2>Sync Activity</h2><button class="btn-soft small" data-action="refresh">Refresh</button></div>' +
      activityRows +
    '</section>' +
  '</div>';
}

export function pageMeta() {
  switch (state.page) {
    case 'library': return ['Library', state.notes.length + ' searchable note' + (state.notes.length === 1 ? '' : 's') + ' · private notes stay hidden'];
    case 'widgets': return ['Widgets & Tooltip', 'Customize tooltip size, look, 13 built-in widgets, and unlimited AI-agent widgets'];
    case 'sync': return ['iCloud & Backup', 'Connect your personal iCloud Drive or any cloud folder so you never lose your notes'];
    case 'orphans': return ['Orphans', state.orphans.length ? state.orphans.length + ' noted folder' + (state.orphans.length === 1 ? '' : 's') + ' missing from disk' : 'Every noted folder still exists on disk'];
    case 'license': return ['License & Safety', 'Offline Ed25519 licensing and AI safety'];
    case 'export': return ['Export', 'Export your notes as JSON, CSV, Markdown or HTML'];
    case 'settings': return ['Settings', 'Right-click shortcut, permissions and setup'];
    default: return ['Overview', 'Local-first notes from your folders — live from the agent'];
  }
}

export function render() {
  document.querySelectorAll('#nav button').forEach(b => b.classList.toggle('active', b.dataset.page === state.page));
  const [title, sub] = pageMeta();
  $('pageTitle').textContent = title;
  $('pageSub').textContent = sub;
  let html = '';
  if (state.loading) {
    html = '<div class="empty">Loading…</div>';
  } else {
    html = offlineNotice() + (
      state.page === 'library' ? renderLibrary() :
      state.page === 'widgets' ? renderWidgets() :
      state.page === 'sync' ? renderSync() :
      state.page === 'orphans' ? renderOrphans() :
      state.page === 'license' ? renderLicense() :
      state.page === 'export' ? renderExport() :
      state.page === 'settings' ? renderSettings() :
      renderDashboard()
    );
  }
  $('view').innerHTML = html;
  const viewEl = $('view');
  viewEl.classList.remove('view-enter');
  void viewEl.offsetWidth;
  viewEl.classList.add('view-enter');
  updateNavPill();
  bindMotionPress(viewEl);
  bindStudioControls();
  renderStatus();
  const gs = $('globalSearch');
  if (gs && gs.value !== state.search) gs.value = state.search;
  const libSearch = $('libSearch');
  if (libSearch) {
    libSearch.addEventListener('input', () => {
      state.search = libSearch.value;
      if (gs && gs.value !== state.search) gs.value = state.search;
      $('libList').innerHTML = renderLibraryRows();
      const count = $('libCount');
      if (count) {
        const n = filteredNotes().length;
        count.textContent = n + ' note' + (n === 1 ? '' : 's');
      }
    });
  }
}

export function updateBulkBar() {
  const bar = $('bulkBar');
  if (!bar) return;
  bar.hidden = state.selected.size === 0;
  const count = $('bulkCount');
  if (count) count.textContent = state.selected.size + ' selected';
}
