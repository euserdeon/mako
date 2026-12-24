// Sonari's AutoFill and sign-in, inside the page. It tells the window which field has the
// keyboard, what that field is and where it is; fills what the window's list picks; hands the
// window what a form sends; and gives the window the passkey and identity requests the engine
// would answer with its own plain lists. Only the top document takes part.
(() => {
  const view = window.chrome && window.chrome.webview;
  if (window.top !== window || !view) return;
  const send = view.postMessage.bind(view);
  const post = (m) => {
    try {
      send(Object.assign({ sonari: 'af' }, m));
    } catch (_) {}
  };

  // Fields, by a number the window can name them with.
  const ids = new WeakMap();
  const byId = new Map();
  let nextField = 1;
  const idOf = (el) => {
    let id = ids.get(el);
    if (!id) {
      id = nextField++;
      ids.set(el, id);
      byId.set(id, new WeakRef(el));
    }
    return id;
  };
  const fieldOf = (id) => {
    const ref = byId.get(id);
    return ref && ref.deref();
  };
  const TYPES = new Set(['text', 'email', 'tel', 'url', 'search', 'password']);
  // A field with its own list (`<datalist>`) keeps the engine's, which shows that list.
  const takesText = (el) => el instanceof HTMLInputElement && TYPES.has(el.type) && !el.readOnly && !el.disabled && !el.list;
  const labelOf = (el) => {
    const parts = [];
    if (el.labels) for (const l of el.labels) parts.push(l.textContent || '');
    parts.push(el.getAttribute('aria-label') || '', el.placeholder || '');
    return parts.join(' ').replace(/\s+/g, ' ').trim().slice(0, 120);
  };
  const formOf = (el) => el.form || el.closest('form');
  const besidePassword = (el) => !!(formOf(el) || document).querySelector('input[type=password]');
  const rectOf = (el) => {
    const r = el.getBoundingClientRect();
    return [r.left, r.top, r.width, r.height];
  };
  const about = (el) => ({
    f: idOf(el),
    t: el.type,
    ac: (el.getAttribute('autocomplete') || '').toLowerCase(),
    n: el.name || el.id || '',
    l: labelOf(el),
    v: el.value,
    pw: besidePassword(el),
    r: rectOf(el),
    dpr: window.devicePixelRatio,
  });
  const target = (e) => (e.composedPath ? e.composedPath()[0] : e.target);

  // The field with the keyboard, and whether the window's list is up under it.
  let current = null;
  let open = false;
  let chosen = false;
  let pressed = null;
  const edited = new WeakSet();

  document.addEventListener('pointerdown', (e) => {
    pressed = target(e);
    // A click on the field that already has the keyboard asks for the list again.
    if (pressed === current && takesText(pressed)) post(Object.assign({ k: 'focus', click: true }, about(pressed)));
  }, true);
  // The window is left: as it comes back, the field has the keyboard again without a click.
  window.addEventListener('blur', (e) => {
    if (e.target === window) pressed = null;
  }, true);
  document.addEventListener('focusin', (e) => {
    const el = target(e);
    if (!takesText(el)) return;
    current = el;
    post(Object.assign({ k: 'focus', click: pressed === el }, about(el)));
  }, true);
  document.addEventListener('focusout', (e) => {
    if (target(e) !== current) return;
    current = null;
    post({ k: 'blur' });
  }, true);
  document.addEventListener('input', (e) => {
    const el = target(e);
    if (e.isTrusted && takesText(el)) edited.add(el);
    if (el !== current) return;
    post({ k: 'input', f: idOf(el), v: el.value, r: rectOf(el), dpr: window.devicePixelRatio });
  }, true);
  const moved = () => {
    if (open) post({ k: 'hide' });
  };
  window.addEventListener('scroll', moved, { capture: true, passive: true });
  window.addEventListener('resize', moved, { passive: true });

  // While the list is up, its keys are the list's.
  window.addEventListener('keydown', (e) => {
    if (!current || target(e) !== current || e.isComposing) return;
    const k = e.key;
    const listKeys = k === 'ArrowDown' || k === 'ArrowUp' || k === 'PageDown' || k === 'PageUp' || k === 'Escape' || (k === 'Delete' && e.shiftKey) || (k === 'Enter' && chosen);
    if (open && listKeys) {
      e.preventDefault();
      e.stopImmediatePropagation();
      post({ k: 'key', key: k.toLowerCase(), shift: e.shiftKey });
      return;
    }
    if (k === 'ArrowDown' && !e.altKey && !e.ctrlKey) post({ k: 'key', key: 'arrowdown', shift: false });
    if (k === 'Tab' && open) post({ k: 'key', key: 'tab', shift: e.shiftKey });
    if (k === 'Enter') sent(formOf(current), true);
  }, true);

  // What a form sends: the fields typed into (or filled) with something in them.
  let lastSent = '';
  const sent = (root, sure) => {
    const fields = [...(root || document).querySelectorAll('input')]
      .filter((el) => takesText(el) && el.value && edited.has(el))
      .map((el) => ({ t: el.type, ac: (el.getAttribute('autocomplete') || '').toLowerCase(), n: el.name || el.id || '', l: labelOf(el), v: el.value, pw: besidePassword(el) }));
    if (!fields.length) return;
    const key = JSON.stringify(fields.map((f) => f.v)) + sure;
    if (key === lastSent) return;
    lastSent = key;
    post({ k: 'submit', fields, sure });
  };
  document.addEventListener('submit', (e) => sent(e.target, true), true);
  document.addEventListener('click', (e) => {
    const button = e.composedPath().find((n) => n instanceof Element && n.matches('button, input[type=submit], input[type=image], [role=button]'));
    if (!button) return;
    const form = button.form || button.closest('form');
    sent(form, button.type === 'submit' || button.type === 'image');
  }, true);

  // Filling, as typing would: the page's own handlers hear it.
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
  const put = (el, value) => {
    if (!el || !el.isConnected) return;
    setter.call(el, value);
    edited.add(el);
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
  };
  const loginFields = (el) => {
    const root = formOf(el) || document;
    const all = [...root.querySelectorAll('input')].filter(takesText);
    if (el.type === 'password') {
      const before = all.slice(0, all.indexOf(el)).filter((f) => f.type !== 'password');
      return [before[before.length - 1], el];
    }
    return [el, all.find((f) => f.type === 'password')];
  };

  // Passkeys: a request that waits for a pick from the field's list (conditional mediation) is
  // held here; the window's Passkey line opens Windows' own dialog for it.
  const realGet = CredentialsContainer.prototype.get;
  let held = null;
  const aborted = (signal) => (signal.reason !== undefined ? signal.reason : new DOMException('signal is aborted without reason', 'AbortError'));
  const settle = (h, ok, value) => {
    if (h.done) return;
    h.done = true;
    if (held === h) {
      held = null;
      post({ k: 'pk', on: false });
    }
    (ok ? h.resolve : h.reject)(value);
  };
  const holdPasskey = (container, options) => new Promise((resolve, reject) => {
    const signal = options.signal;
    if (signal && signal.aborted) return reject(aborted(signal));
    if (held) settle(held, false, new DOMException('A newer request took its place.', 'AbortError'));
    const h = { container, options, resolve, reject, done: false };
    held = h;
    if (signal) signal.addEventListener('abort', () => settle(h, false, aborted(signal)), { once: true });
    post({ k: 'pk', on: true });
  });
  const usePasskey = () => {
    const h = held;
    if (!h) return;
    const options = Object.assign({}, h.options);
    delete options.mediation;
    // A dialog closed without a pick leaves the page waiting, as the engine's list does.
    realGet.call(h.container, options).then((c) => settle(h, true, c), () => {});
  };
  const passkeyToEngine = () => {
    const h = held;
    if (!h) return;
    held = null;
    realGet.call(h.container, h.options).then((c) => settle(h, true, c), (e) => settle(h, false, e));
  };

  // Identity (FedCM): the window finds the accounts and draws the list; when it cannot, the
  // engine answers as it always did.
  const asks = new Map();
  let nextAsk = 1;
  const askIdentity = (container, options) => new Promise((resolve, reject) => {
    const signal = options.signal;
    if (signal && signal.aborted) return reject(aborted(signal));
    const engine = () => realGet.call(container, options).then(resolve, reject);
    let req;
    try {
      req = JSON.parse(JSON.stringify({ mediation: options.mediation, identity: options.identity }));
    } catch (_) {
      return engine();
    }
    const id = nextAsk++;
    asks.set(id, { resolve, reject, engine });
    if (signal) {
      signal.addEventListener('abort', () => {
        if (!asks.delete(id)) return;
        post({ k: 'id-abort', id });
        reject(aborted(signal));
      }, { once: true });
    }
    post({ k: 'id', id, req });
  });
  const credential = (token, configURL) => {
    const proto = typeof IdentityCredential === 'function' ? IdentityCredential.prototype : Object.prototype;
    return Object.create(proto, {
      token: { value: token, enumerable: true },
      isAutoSelected: { value: false, enumerable: true },
      configURL: { value: configURL, enumerable: true },
      id: { value: '', enumerable: true },
      type: { value: 'identity', enumerable: true },
    });
  };

  CredentialsContainer.prototype.get = function (options) {
    if (this === navigator.credentials && options && typeof options === 'object') {
      if (options.mediation === 'conditional' && options.publicKey) return holdPasskey(this, options);
      const identity = options.identity;
      if (identity && Array.isArray(identity.providers) && identity.providers.length) return askIdentity(this, options);
    }
    return realGet.call(this, options);
  };

  view.addEventListener('message', (e) => {
    const m = e.data;
    if (!m || m.sonari !== 'af') return;
    switch (m.k) {
      case 'open':
        open = !!m.on;
        chosen = !!m.sel;
        break;
      case 'fill': {
        const el = fieldOf(m.f);
        put(el, m.v);
        break;
      }
      case 'login': {
        const el = fieldOf(m.f);
        if (!el) break;
        const [user, pass] = loginFields(el);
        if (user && m.user) put(user, m.user);
        if (pass && m.pass) put(pass, m.pass);
        break;
      }
      case 'passkey':
        usePasskey();
        break;
      case 'pk-engine':
        passkeyToEngine();
        break;
      case 'id': {
        const a = asks.get(m.id);
        if (!a) break;
        asks.delete(m.id);
        if (m.engine) a.engine();
        else if (typeof m.token === 'string') a.resolve(credential(m.token, m.configURL || ''));
        else a.reject(new DOMException('Error retrieving a token.', 'NetworkError'));
        break;
      }
    }
  });
})();
