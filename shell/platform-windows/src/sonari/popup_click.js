// Tells an extension that has no popup, in its own worker, that its button was clicked with the
// page in front. Says whether it was listening.
(async () => {
  try {
    const page = __SONARI_PAGE__;
    const button = self.chrome && chrome.action;
    if (!button || !chrome.tabs) return false;
    // A worker that has just woken listens once its script ran.
    for (let n = 0; n < 20 && !button.onClicked.hasListeners(); n++) {
      await new Promise((done) => setTimeout(done, 50));
    }
    if (!button.onClicked.hasListeners()) return false;
    const last = chrome.windows && (await chrome.windows.getLastFocused().catch(() => null));
    const tabs = (await chrome.tabs.query({ active: true })).filter((t) => !(t.url || '').startsWith('chrome-extension:'));
    const bare = (url) => (url || '').replace(/\/$/, '');
    const tab =
      tabs.find((t) => t.url && bare(t.url) === bare(page)) ||
      tabs.find((t) => last && t.windowId === last.id) ||
      (tabs.length === 1 ? tabs[0] : null);
    if (tab) button.onClicked.dispatch(tab);
    return true;
  } catch (e) {
    return false;
  }
})()
