// Motion helpers, nav pill indicator and theme handling.
import { $ } from './dom.js';

export const motionReduced = () => window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)').matches;

export const springState = new WeakMap();

export function springScale(el, from, to, k = 430, c = 26) {
  if (!el) return;
  const prev = springState.get(el);
  if (prev) { from = prev.x; cancelAnimationFrame(prev.raf); }
  if (motionReduced()) { el.style.scale = String(to); springState.delete(el); return; }
  const st = { x: from, v: 0, last: performance.now(), raf: 0 };
  springState.set(el, st);
  const tick = now => {
    if (!el.isConnected) { springState.delete(el); return; }
    const dt = Math.min(0.032, (now - st.last) / 1000);
    st.last = now;
    const steps = Math.max(1, Math.ceil(dt / 0.006));
    const h = dt / steps;
    for (let i = 0; i < steps; i++) {
      st.v += (k * (to - st.x) - c * st.v) * h;
      st.x += st.v * h;
    }
    el.style.scale = st.x.toFixed(4);
    if (Math.abs(to - st.x) < 0.002 && Math.abs(st.v) < 0.04) {
      el.style.scale = '';
      springState.delete(el);
      return;
    }
    st.raf = requestAnimationFrame(tick);
  };
  st.raf = requestAnimationFrame(tick);
}

export function bindMotionPress(root = document) {
  root.querySelectorAll('button.btn-warm,button.btn-soft,button.btn-dark,button.btn-danger,button.btn-kill,button.btn-quit,button.choice,button.icon-btn,nav button').forEach(b => {
    if (b.dataset.motionBound) return;
    b.dataset.motionBound = '1';
    if (!b.querySelector('.shine') && !b.classList.contains('icon-btn')) {
      const sh = document.createElement('i');
      sh.className = 'shine';
      b.appendChild(sh);
    }
    const downScale = b.classList.contains('icon-btn') ? 0.91 : 0.975;
    let active = false;
    const release = () => {
      if (!active) return;
      active = false;
      b.classList.remove('pressed');
      springScale(b, downScale, 1, 430, 26);
    };
    b.addEventListener('pointerdown', e => {
      if (b.disabled || e.button !== 0) return;
      active = true;
      const r = b.getBoundingClientRect();
      b.style.setProperty('--px', ((e.clientX - r.left) / Math.max(1, r.width) * 100) + '%');
      b.style.setProperty('--py', ((e.clientY - r.top) / Math.max(1, r.height) * 100) + '%');
      b.classList.add('pressed');
      springScale(b, 1, downScale, 650, 37);
    });
    b.addEventListener('pointerleave', release);
    b.addEventListener('pointercancel', release);
    window.addEventListener('pointerup', release);
  });
}

export function updateNavPill() {
  const nav = $('nav');
  if (!nav) return;
  const pill = nav.querySelector('.nav-pill');
  const active = nav.querySelector('button.active');
  if (!pill || !active) { if (pill) pill.style.opacity = '0'; return; }
  pill.style.opacity = '1';
  pill.style.height = active.offsetHeight + 'px';
  pill.style.transform = 'translateY(' + active.offsetTop + 'px)';
}

export function applyTheme(mode) {
  const valid = ['auto', 'light', 'dark'].includes(mode) ? mode : 'auto';
  if (valid === 'auto') document.documentElement.removeAttribute('data-theme');
  else document.documentElement.setAttribute('data-theme', valid);
  localStorage.setItem('fn_theme', valid);
  document.querySelectorAll('#themeSeg button').forEach(b => {
    b.classList.toggle('active', b.dataset.themeSet === valid);
  });
}
