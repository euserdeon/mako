// Sizes an extension's popup as Chrome does: to its page's own size (its widest line, its full
// height), again whenever the page changes, between 25 and 800 by 600 pixels. Sonari learns each
// new size by a message; the first comes back as this script's result.
(() => {
  const measure = () => {
    const d = document.documentElement, b = document.body;
    if (!b) return [0, 0];
    const set = (el, key, value) => {
      const old = [el.style.getPropertyValue(key), el.style.getPropertyPriority(key)];
      el.style.setProperty(key, value, 'important');
      return () => el.style.setProperty(key, old[0], old[1]);
    };
    const undo = [
      set(d, 'width', 'max-content'), set(d, 'height', 'auto'), set(d, 'min-height', '0'),
      set(b, 'height', 'auto'), set(b, 'min-height', '0'),
    ];
    const r = d.getBoundingClientRect();
    const size = [Math.ceil(Math.max(r.width, b.scrollWidth)), Math.ceil(Math.max(r.height, b.getBoundingClientRect().height))];
    undo.reverse().forEach((f) => f());
    return size;
  };
  if (!window.__sonariFit) {
    window.__sonariFit = true;
    let queued = false, last = measure().join('x');
    let watcher = null;
    const tell = () => {
      queued = false;
      const size = measure();
      // What measuring wrote is no change of the page's own.
      if (watcher) watcher.takeRecords();
      const key = size.join('x');
      if (key !== last && window.chrome && chrome.webview) {
        last = key;
        chrome.webview.postMessage({ sonari: 'popup-size', width: size[0], height: size[1] });
      }
    };
    const soon = () => {
      if (!queued) {
        queued = true;
        requestAnimationFrame(tell);
      }
    };
    watcher = new MutationObserver(soon);
    watcher.observe(document, { subtree: true, childList: true, attributes: true, characterData: true });
    if (document.body) new ResizeObserver(soon).observe(document.body);
    if (document.fonts) document.fonts.ready.then(soon);
  }
  return measure();
})()
