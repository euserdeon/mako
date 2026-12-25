// What an app's pages say is new in them (`navigator.setAppBadge`), and their notifications through a
// service worker, which the engine shows nobody: they become the page's own, which Sonari shows.
(() => {
  const view = window.chrome && window.chrome.webview;
  if (window.top !== window || !view) return;
  const say = (count) => {
    try {
      view.postMessage({ sonari: 'badge', count });
    } catch (_) {}
  };
  const give = (name, value) => {
    try {
      Object.defineProperty(Navigator.prototype, name, { configurable: true, writable: true, enumerable: true, value });
    } catch (_) {}
  };
  give('setAppBadge', function setAppBadge(count) {
    if (count === undefined) {
      say(-1);
      return Promise.resolve();
    }
    const n = Number(count);
    if (!Number.isFinite(n) || n < 0 || n > Number.MAX_SAFE_INTEGER) {
      return Promise.reject(new TypeError("Failed to execute 'setAppBadge' on 'Navigator'"));
    }
    say(Math.floor(n));
    return Promise.resolve();
  });
  give('clearAppBadge', function clearAppBadge() {
    say(0);
    return Promise.resolve();
  });
  const Own = window.Notification;
  const Registration = window.ServiceWorkerRegistration;
  if (!Own || !Registration) return;
  const shown = new Set();
  Registration.prototype.showNotification = function showNotification(title, options) {
    if (Own.permission !== 'granted') {
      return Promise.reject(new TypeError('No notification permission has been granted for this origin.'));
    }
    try {
      // A page's own has no buttons.
      const { actions, ...rest } = options || {};
      const one = new Own(title, rest);
      shown.add(one);
      one.addEventListener('close', () => shown.delete(one));
      return Promise.resolve();
    } catch (error) {
      return Promise.reject(error);
    }
  };
  Registration.prototype.getNotifications = function getNotifications(filter) {
    const tag = filter && filter.tag;
    return Promise.resolve([...shown].filter((one) => !tag || one.tag === tag));
  };
})();
