// The tabs in front of their windows that the extension sees, so its popup can be told which one
// is the page: each page is a window of its own to the engine, and the popup one more. Each
// comes as its id, its address (empty when the extension may not read it) and whether its
// window had the focus last, which the page in front does.
(async () => {
  try {
    if (!self.chrome || !chrome.tabs) return [];
    const ask = (call) => new Promise((done) => { try { call(done); } catch (e) { done(null); } });
    const windows = chrome.windows || {};
    const own = windows.getCurrent ? await ask((done) => windows.getCurrent({}, done)) : null;
    const focused = windows.getLastFocused ? await ask((done) => windows.getLastFocused({}, done)) : null;
    const tabs = (await ask((done) => chrome.tabs.query({ active: true }, done))) || [];
    return tabs
      .filter((t) => !own || t.windowId !== own.id)
      .filter((t) => !(t.url || '').startsWith('chrome-extension:'))
      .map((t) => [t.id, t.url || '', !!focused && t.windowId === focused.id]);
  } catch (e) {
    return [];
  }
})()
