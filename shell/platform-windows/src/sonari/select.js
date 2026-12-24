// Sonari's lists for a page's <select>: the window shows its own menu in place of the engine's
// plain one, and the page gets back what was picked. Only the top document takes part, and a list
// longer than the screen holds keeps the engine's, which scrolls.
(() => {
  const view = window.chrome && window.chrome.webview;
  if (window.top !== window || !view) return;
  let open = null;
  const post = (m) => {
    try {
      view.postMessage(Object.assign({ sonari: 'sel' }, m));
    } catch (_) {}
  };
  const listOf = (sel) => {
    const items = [];
    for (const el of sel.children) {
      if (el.tagName === 'OPTGROUP') {
        items.push({ g: el.label || '' });
        for (const o of el.children) {
          if (o.tagName === 'OPTION') items.push({ l: o.label || o.text, i: o.index, d: o.disabled || el.disabled });
        }
      } else if (el.tagName === 'OPTION') {
        items.push({ l: el.label || el.text, i: el.index, d: el.disabled });
      } else if (el.tagName === 'HR') {
        items.push({ hr: true });
      }
    }
    return items;
  };
  const fits = (items) => items.length <= Math.max(12, Math.floor((screen.availHeight - 80) / 30));
  const show = (sel) => {
    if (!(sel instanceof HTMLSelectElement) || sel.multiple || sel.size > 1 || sel.disabled) return false;
    const items = listOf(sel);
    if (!items.length || !fits(items)) return false;
    const r = sel.getBoundingClientRect();
    open = sel;
    post({ k: 'open', r: [r.left, r.top, r.width, r.height], dpr: window.devicePixelRatio, at: sel.selectedIndex, items });
    return true;
  };
  addEventListener(
    'mousedown',
    (e) => {
      if (e.button !== 0) return;
      const path = e.composedPath ? e.composedPath() : [e.target];
      const sel = path.find((el) => el instanceof HTMLSelectElement);
      if (sel && show(sel)) {
        e.preventDefault();
        sel.focus({ preventScroll: true });
      }
    },
    true,
  );
  addEventListener(
    'keydown',
    (e) => {
      const sel = e.target;
      if (!(sel instanceof HTMLSelectElement)) return;
      const opens = (e.altKey && (e.key === 'ArrowDown' || e.key === 'ArrowUp')) || e.key === 'F4' || (e.key === ' ' && !e.repeat);
      if (opens && show(sel)) e.preventDefault();
    },
    true,
  );
  view.addEventListener('message', (e) => {
    const m = e.data;
    if (!m || m.sonari !== 'sel' || m.k !== 'pick') return;
    const sel = open;
    open = null;
    if (!sel || typeof m.i !== 'number' || m.i < 0 || sel.selectedIndex === m.i) return;
    sel.selectedIndex = m.i;
    sel.dispatchEvent(new Event('input', { bubbles: true }));
    sel.dispatchEvent(new Event('change', { bubbles: true }));
  });
})();
