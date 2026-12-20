// Pure formatting and date helpers.
import { state } from './store.js';

export function matches(n, q) {
  if (!q) return true;
  const tokens = q.split(/\s+/).filter(Boolean);
  const tags = (n.tags || []).map(t => t.toLowerCase());
  const title = (n.title || '').toLowerCase();
  const summary = (n.summary || '').toLowerCase();
  const path = (n.path || '').toLowerCase();
  const status = (n.status || '').toLowerCase();
  return tokens.every(tok => {
    if (tok.startsWith('tag:')) return tags.some(t => t.includes(tok.slice(4)));
    if (tok.startsWith('status:')) return status.includes(tok.slice(7));
    if (tok.startsWith('path:')) return path.includes(tok.slice(5));
    return title.includes(tok) || summary.includes(tok) || path.includes(tok) || tags.some(t => t.includes(tok));
  });
}

export function last14Days() {
  const map = new Map((state.activity.active_days || []).map(([d, c]) => [d, c]));
  const days = [];
  const now = new Date();
  for (let i = 13; i >= 0; i--) {
    const dt = new Date(now.getFullYear(), now.getMonth(), now.getDate() - i);
    const key = dt.getFullYear() + '-' + String(dt.getMonth() + 1).padStart(2, '0') + '-' + String(dt.getDate()).padStart(2, '0');
    days.push({ key, count: map.get(key) || 0 });
  }
  return days;
}

export function fmtTimer(s) {
  const m = Math.floor(s / 60), sec = s % 60;
  return String(m).padStart(2, '0') + ':' + String(sec).padStart(2, '0');
}

export function fmtBytesUi(b) {
  if (!b && b !== 0) return '—';
  if (b >= 1073741824) return (b / 1073741824).toFixed(1) + ' GB';
  if (b >= 1048576) return (b / 1048576).toFixed(1) + ' MB';
  if (b >= 1024) return Math.round(b / 1024) + ' KB';
  return b + ' B';
}
