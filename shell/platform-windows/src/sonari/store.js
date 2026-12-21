// The Chrome Web Store's own buttons, in Sonari: the store calls `chrome.webstorePrivate` and
// `chrome.management`, which Chrome gives its pages and the engine does not. These hand each call
// to Sonari, which installs the way it does from its own Add button and answers back.
(() => {
  if (location.hostname !== "chromewebstore.google.com" || window.__sonariStore) return;
  const view = window.chrome && window.chrome.webview;
  if (!view) return;
  window.__sonariStore = true;
  // In Chrome no extension reaches the store; in the engine an ad blocker does, and cuts the
  // store's own logging, which its Add button waits for. Its logging is answered here, as sent,
  // and goes nowhere.
  const isLog = (url) => /^https:\/\/play\.google\.com\/log(\?|$)/.test(String(url));
  const logged = "[]";
  const fetch = window.fetch;
  window.fetch = function (input, init) {
    if (isLog((input && input.url) || input)) {
      return Promise.resolve(new Response(logged, { status: 200, headers: { "Content-Type": "application/json" } }));
    }
    return fetch.apply(this, arguments);
  };
  const open = XMLHttpRequest.prototype.open;
  const send = XMLHttpRequest.prototype.send;
  XMLHttpRequest.prototype.open = function (method, url) {
    this.__sonariLog = isLog(url);
    return this.__sonariLog ? undefined : open.apply(this, arguments);
  };
  XMLHttpRequest.prototype.send = function () {
    if (!this.__sonariLog) return send.apply(this, arguments);
    const xhr = this;
    for (const [key, value] of [["readyState", 4], ["status", 200], ["statusText", "OK"], ["responseText", logged], ["response", logged]]) {
      Object.defineProperty(xhr, key, { configurable: true, get: () => value });
    }
    setTimeout(() => {
      for (const type of ["readystatechange", "load", "loadend"]) {
        const handler = xhr["on" + type];
        if (typeof handler === "function") handler.call(xhr, new Event(type));
        xhr.dispatchEvent(new Event(type));
      }
    }, 0);
  };
  XMLHttpRequest.prototype.setRequestHeader = new Proxy(XMLHttpRequest.prototype.setRequestHeader, {
    apply: (target, xhr, args) => (xhr.__sonariLog ? undefined : Reflect.apply(target, xhr, args)),
  });
  if (navigator.sendBeacon) {
    const beacon = navigator.sendBeacon.bind(navigator);
    navigator.sendBeacon = (url, data) => (isLog(url) ? true : beacon(url, data));
  }
  let next = 0;
  const waiting = new Map();
  // What the store hands over goes as plain data: a value that cannot be copied (the store's
  // details are not always plain) would stop the message, and the store would wait forever.
  const plain = (value) => {
    try {
      return JSON.parse(JSON.stringify(value === undefined ? null : value));
    } catch (_) {
      return null;
    }
  };
  const ask = (op, data) =>
    new Promise((resolve) => {
      const id = ++next;
      waiting.set(id, resolve);
      try {
        view.postMessage(plain(Object.assign({ sonari: "store", op, id }, data || {})));
      } catch (e) {
        waiting.delete(id);
        resolve({ result: undefined, error: String((e && e.message) || e) });
      }
    });
  const listeners = { installed: new Set(), uninstalled: new Set(), enabled: new Set(), disabled: new Set() };
  const event = (set) => ({
    addListener: (f) => set.add(f),
    removeListener: (f) => set.delete(f),
    hasListener: (f) => set.has(f),
  });
  let lastError;
  const answer = (callback, value, error) => {
    lastError = error ? { message: error } : undefined;
    try {
      if (typeof callback === "function") callback(value);
    } finally {
      lastError = undefined;
    }
    return value;
  };
  view.addEventListener("message", (e) => {
    const m = e.data;
    if (!m || m.sonari !== "store") return;
    if (m.reply) {
      const resolve = waiting.get(m.reply);
      waiting.delete(m.reply);
      if (resolve) resolve(m);
    }
    if (m.event) {
      for (const f of listeners[m.event] || []) {
        try {
          f(m.info);
        } catch (_) {}
      }
    }
  });
  const call = (op, data, callback, pick) =>
    ask(op, data).then((m) => answer(callback, pick ? pick(m) : m.result, m.error));
  const now = (callback, value) => Promise.resolve(answer(callback, value));
  // The item whose state the store asked last, when it could be added, and whether its install
  // began.
  let asked = null;
  let begun = null;
  let watch = null;
  const webstorePrivate = {
    beginInstallWithManifest3: (details, callback) => {
      begun = details && details.id;
      clearTimeout(watch);
      return call("begin", { details }, callback);
    },
    completeInstall: (id, callback) => call("complete", { ext: id }, callback, () => undefined),
    getExtensionStatus: (id, manifest, callback) =>
      ask("status", { ext: id }).then((m) => {
        asked = m.result === "installable" ? { id, at: Date.now() } : asked;
        return answer(typeof manifest === "function" ? manifest : callback, m.result, m.error);
      }),
    getFullChromeVersion: (callback) => call("version", {}, callback, (m) => ({ version_number: m.result })),
    isInIncognitoMode: (callback) => now(callback, false),
    getReferrerChain: (callback) => now(callback, "EgIIAA=="),
    getBrowserLogin: (callback) => now(callback, { login: "" }),
    getStoreLogin: (callback) => now(callback, ""),
    setStoreLogin: (_, callback) => now(callback),
    getWebGLStatus: (callback) => now(callback, "webgl_allowed"),
    getMV2DeprecationStatus: (callback) => now(callback, "inactive"),
    isPendingCustodianApproval: (_, callback) => now(callback, false),
    getIsLauncherEnabled: (callback) => now(callback, false),
    enableAppLauncher: (callback) => now(callback),
    shouldShowEnterprisePromotionBanner: (callback) => now(callback, false),
    logEnterprisePromoShown: () => {},
    onEnterprisePromoClick: () => {},
  };
  const management = {
    getAll: (callback) => call("all", {}, callback),
    get: (id, callback) => call("all", {}, callback, (m) => (m.result || []).find((x) => x.id === id)),
    uninstall: (id, options, callback) =>
      call("uninstall", { ext: id }, typeof options === "function" ? options : callback, () => undefined),
    uninstallSelf: (_, callback) => now(callback),
    setEnabled: (id, on, callback) => call("enable", { ext: id, enabled: !!on }, callback, () => undefined),
    onInstalled: event(listeners.installed),
    onUninstalled: event(listeners.uninstalled),
    onEnabled: event(listeners.enabled),
    onDisabled: event(listeners.disabled),
  };
  const chrome = window.chrome;
  // The store reaches for its install call once its Add button is pressed. With an ad blocker
  // in the page, the store waits on its analytics before the call, and they never answer (in
  // Chrome no extension reaches the store). When the call does not follow, Sonari adds the
  // item the store had just asked about, and tells the store when it is in.
  chrome.webstorePrivate = new Proxy(webstorePrivate, {
    get: (target, key) => {
      if (key === "beginInstallWithManifest3" && asked && Date.now() - asked.at < 4000 && begun !== asked.id) {
        const item = asked.id;
        clearTimeout(watch);
        watch = setTimeout(() => {
          if (begun === item) return;
          begun = item;
          call("begin", { details: { id: item } }, () => {});
        }, 1500);
      }
      return target[key];
    },
  });
  chrome.management = Object.assign(chrome.management || {}, management);
  for (const name of ["runtime", "extension"]) {
    chrome[name] = chrome[name] || {};
    Object.defineProperty(chrome[name], "lastError", { get: () => lastError, configurable: true });
  }
})();
