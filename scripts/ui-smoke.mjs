process.on('unhandledRejection', e => { console.error('UNHANDLED', e && e.stack || e); process.exit(1); });
import { JSDOM } from 'jsdom';
import fs from 'fs';
import path from 'path';
import { pathToFileURL } from 'url';
const root = process.cwd();
const dist = path.join(root, 'fn-ui', 'dist');
const html = fs.readFileSync(path.join(dist, 'index.html'), 'utf8');
const dom = new JSDOM(html, { url: 'http://localhost/', pretendToBeVisual: true, runScripts: 'outside-only' });
const { window } = dom;
for (const k of ['window','document','navigator','localStorage','HTMLElement','HTMLDialogElement','CSS','CSSStyleSheet','getComputedStyle','requestAnimationFrame','cancelAnimationFrame','matchMedia','CustomEvent','Event','KeyboardEvent','Node','Element','MutationObserver']) {
  if (k==='window') globalThis.window = window;
  else if (k in window) { try { globalThis[k] = typeof window[k]==='function' && /^(getComputedStyle|requestAnimationFrame|cancelAnimationFrame|matchMedia)$/.test(k) ? window[k].bind(window) : window[k]; } catch(_){} }
}
if (!window.matchMedia) window.matchMedia = () => ({ matches:false, addEventListener(){}, removeEventListener(){} });
globalThis.matchMedia = window.matchMedia;
window.matchMedia = window.matchMedia;
const errors = [];
window.addEventListener('error', e => errors.push('window error: '+e.message));
const fixture = {
  list_notes: [], list_orphans: [], activity_summary: { total_notes:0, private_notes:0, orphan_folders:0, active_days:[] },
  get_app_status: { agent_connected:true, accessibility_trusted:true, agent_pid:123, version:'1.1.0', paused:false },
  get_shortcut_trigger: 'always', get_user_number: 300,
  get_peek_config: { width:384, max_height:316, font_scale:1.0, corner_radius:13, dwell_ms:600, show_arrow:true, theme:'auto', accent_hex:'#D95F1E', enabled_widgets:['summary','body'] },
  list_widgets: { builtin:['summary','body','checklist'], custom:[] },
  get_sync_status: { enabled:false, provider:'local', last_sync:null, activity:[], last_backup_at:null, last_error:null },
  get_license_status: { activated:false, serial:null, max_licenses:2000 },
  take_pending_open: null, get_onboarding_state: { completed:true }
};
window.__TAURI_INTERNALS__ = { invoke: async (cmd, args) => {
  if (cmd in fixture) return fixture[cmd];
  if (cmd === 'get_agent_status') return fixture.get_app_status;
  return null;
} };
try {
  await import(pathToFileURL(path.join(dist, 'js', 'app.js')).href + '?t=' + Date.now());
  await new Promise(r => setTimeout(r, 400));
  const title = window.document.getElementById('pageTitle')?.textContent;
  const viewLen = window.document.getElementById('view')?.innerHTML.length;
  const caps = window.FN_CAPABILITIES;
  console.log(JSON.stringify({ title, viewLen, capsEngine: caps?.engine, errors, hasInvoke: typeof window.__TAURI_INTERNALS__.invoke }, null, 1));
  process.exit(viewLen && !errors.length ? 0 : 1);
} catch (e) { console.error('IMPORT FAIL', e); process.exit(1); }
