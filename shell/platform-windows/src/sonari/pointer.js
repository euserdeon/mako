// Runs in every page and frame: tells Sonari when one takes the mouse for itself (a game that looks
// around with it: Pointer Lock), and when it lets it go. The engine keeps that to itself.
(() => {
  const view = window.chrome && window.chrome.webview;
  if (!view) return;
  let has = false;
  const tell = () => {
    const now = !!document.pointerLockElement;
    if (now === has) return;
    has = now;
    view.postMessage(now ? { sonari: 'pointer-taken' } : { sonari: 'pointer-free' });
  };
  const listen = () => document.addEventListener('pointerlockchange', tell, true);
  listen();
  // A document written anew (`document.write`, as many sites of games do) forgets who listens to it,
  // but not who watches it: its new root is where to listen again. Listening twice is once.
  new MutationObserver(listen).observe(document, { childList: true });
})();
