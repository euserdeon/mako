// Asked by Sonari while the page hides the mouse and it moves: says whether what is under it now
// shows a cursor, once the page has answered the move. What is in a frame is for the frame to say.
(() => {
  const view = window.chrome && window.chrome.webview;
  if (!view) return;
  const say = () => {
    let root = document;
    let at = null;
    while (root) {
      const under = root.querySelectorAll(':hover');
      if (!under.length) break;
      at = under[under.length - 1];
      root = at.shadowRoot;
    }
    if (!at) return;
    if (at.localName === 'iframe' || at.localName === 'frame') {
      if (window.top === window) view.postMessage({ sonari: 'cursor-frame' });
    } else if (getComputedStyle(at).cursor !== 'none') {
      view.postMessage({ sonari: 'cursor' });
    }
  };
  requestAnimationFrame(() => setTimeout(say, 0));
})();
