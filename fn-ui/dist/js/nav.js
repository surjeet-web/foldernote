// Sidebar navigation builder.
import { PAGES } from './constants.js';
import { $ } from './dom.js';
import { state } from './store.js';
import { render } from './views.js';
import { bindMotionPress } from './motion.js';

export function buildNav() {
  $('nav').innerHTML = '<i class="nav-pill" aria-hidden="true"></i>' + PAGES.map(p =>
    '<button data-page="' + p.id + '" title="' + p.label + '"><span class="nav-icon">' + p.icon + '</span><span class="nav-label">' + p.label + '</span></button>'
  ).join('');
  $('nav').querySelectorAll('button').forEach(b => b.addEventListener('click', () => {
    state.page = b.dataset.page;
    state.heatDetail = '';
    render();
  }));
  bindMotionPress($('nav'));
}
