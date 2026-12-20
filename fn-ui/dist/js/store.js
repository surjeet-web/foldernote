// Application state and global toast/banner feedback.
import { $ } from './dom.js';

export const state = {
  page:'dashboard',
  notes:[],
  orphans:[],
  activity:{ total_notes:0, private_notes:0, orphan_folders:0, active_days:[] },
  status:null,
  license:{ activated:false, serial:null, max_licenses:2000 },
  peekConfig:{
    width:384, max_height:316, font_scale:1.0, corner_radius:13, dwell_ms:600,
    show_arrow:true, theme:'auto', accent_hex:'#D95F1E',
    enabled_widgets:['summary','body','checklist','version_family','status','tags','stats','pinned','review_countdown','quick_links','last_updated']
  },
  customWidgets:[],
  syncStatus:null,
  timerSecs:1500,
  timerTotal:1500,
  timerRunning:false,
  loading:true,
  search:'',
  heatDetail:'',
  exportResult:null,
  onboardOpen:false,
  onboardStep:0,
  busy:false,
  userNumber:300,
  selected:new Set()
};

export let bannerTimer = null;

export function showToast(msg, kind = 'info') {
  const stack = $('toastStack');
  if (!stack) return;
  const el = document.createElement('div');
  el.className = 'toast' + (kind === 'error' ? ' error' : kind === 'good' ? ' good' : '');
  const prefix = kind === 'good' ? '✓ ' : kind === 'error' ? '⚠ ' : '';
  el.textContent = prefix + msg;
  stack.appendChild(el);
  requestAnimationFrame(() => el.classList.add('show'));
  const ttl = kind === 'error' ? 5500 : 3200;
  setTimeout(() => {
    el.classList.remove('show');
    setTimeout(() => el.remove(), 220);
  }, ttl);
}

export function showBanner(msg, kind = 'info') {
  const b = $('banner');
  if (b) {
    b.hidden = false;
    b.textContent = msg;
    b.className = 'banner' + (kind === 'error' ? ' error' : kind === 'good' ? ' good' : '');
    clearTimeout(bannerTimer);
    bannerTimer = setTimeout(() => { b.hidden = true; }, kind === 'error' ? 7000 : 4500);
  }
  showToast(msg, kind);
}
