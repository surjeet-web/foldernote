// Runtime feature detection. Nothing in the UI hard-depends on a modern CSS or
// Web API: each capability is reported on `<html data-cap-*>` and in
// `window.FN_CAPABILITIES` so styles and behaviour can degrade gracefully.

const supports = (prop, value) => {
  try {
    return typeof CSS !== 'undefined' && typeof CSS.supports === 'function' && CSS.supports(prop, value);
  } catch (_) {
    return false;
  }
};

export function detectCapabilities() {
  const ua = navigator.userAgent || '';
  const isMac = /Macintosh|Mac OS X/.test(ua) && !/Windows/.test(ua);
  const engine = /Edg\//.test(ua)
    ? 'webview2'
    : isMac && /AppleWebKit/.test(ua) && !/Chrome\//.test(ua)
      ? 'wkwebview'
      : /AppleWebKit/.test(ua)
        ? 'webkit'
        : /Gecko\//.test(ua)
          ? 'gecko'
          : 'unknown';

  const caps = {
    engine,
    cssNesting: supports('selector(&)', '') || (() => {
      try {
        const sheet = new CSSStyleSheet();
        sheet.replaceSync('.a { & .b { color: red } }');
        return sheet.cssRules.length > 0;
      } catch (_) {
        return false;
      }
    })(),
    cascadeLayers: typeof CSSLayerBlockRule !== 'undefined' || typeof CSSLayerStatementRule !== 'undefined',
    containerQueries: supports('container-type', 'inline-size') && typeof CSSContainerRule !== 'undefined',
    colorFunctions: supports('color', 'color-mix(in srgb, red 50%, blue)') && supports('color', 'oklch(70% 0.1 50)'),
    scrollDrivenAnimations: supports('animation-timeline', 'scroll()'),
    viewTransitions: typeof document.startViewTransition === 'function',
    dialog: typeof HTMLDialogElement === 'function' && 'showModal' in HTMLDialogElement.prototype,
    popover: typeof HTMLElement !== 'undefined' && 'popover' in HTMLElement.prototype,
    reducedMotion: typeof window.matchMedia === 'function' && window.matchMedia('(prefers-reduced-motion: reduce)').matches,
    darkScheme: typeof window.matchMedia === 'function' && window.matchMedia('(prefers-color-scheme: dark)').matches,
    pointerFine: typeof window.matchMedia === 'function' && window.matchMedia('(pointer: fine)').matches
  };

  const root = document.documentElement;
  for (const [key, value] of Object.entries(caps)) {
    const attr = 'data-cap-' + key.replace(/[A-Z]/g, m => '-' + m.toLowerCase());
    root.setAttribute(attr, String(value));
  }
  root.dataset.engine = engine;
  window.FN_CAPABILITIES = Object.freeze({ ...caps });
  return caps;
}
