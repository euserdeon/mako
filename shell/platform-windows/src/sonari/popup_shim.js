// An extension's popup asks for the tab in front of its window. To the engine the popup is a
// window of its own, so it would find itself: the page it opened over answers instead, as in
// Chrome. Sonari puts that page's tab in place of the mark below.
(() => {
  const TAB = __SONARI_TAB__;
  if (location.protocol !== 'chrome-extension:') return;
  const tabs = self.chrome && chrome.tabs;
  if (!tabs || tabs.__sonari) return;
  const query = tabs.query.bind(tabs);
  const front = (q) => q && q.active === true && (q.currentWindow === true || q.lastFocusedWindow === true);
  const page = (q) => {
    const rest = Object.assign({}, q);
    for (const key of ['active', 'currentWindow', 'lastFocusedWindow', 'windowId']) delete rest[key];
    return new Promise((done) => query(rest, done)).then((all) => {
      const ours = (all || []).filter((t) => t.id === TAB);
      return ours.length ? ours : new Promise((done) => query(q, done));
    });
  };
  try {
    Object.defineProperty(tabs, 'query', {
      configurable: true,
      writable: true,
      value: function (q, done) {
        if (!front(q)) return query.apply(null, arguments);
        const found = page(q);
        if (typeof done === 'function') {
          found.then(done);
          return undefined;
        }
        return found;
      },
    });
    tabs.__sonari = true;
  } catch (e) {}
})();
