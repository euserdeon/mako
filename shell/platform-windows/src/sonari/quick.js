// A site's own search, as it is used: the address its form goes to, with a mark where the words
// were. Sonari keeps it, and that site is then searched from the address field. The words
// themselves are not told.
(() => {
  if (window.top !== window || !window.chrome?.webview) return;
  addEventListener("submit", e => {
    try {
      const form = e.target;
      if (!e.isTrusted || !(form instanceof HTMLFormElement) || (form.getAttribute("method") || "get").toLowerCase() !== "get") return;
      if (form.querySelector("input[type=password], textarea[name] ~ textarea[name], input[type=file]")) return;
      const typed = [...form.elements].filter(i => i.name && !i.disabled && i.offsetParent !== null
        && (i.localName === "textarea" || i.localName === "input" && ["text", "search"].includes(i.type)));
      if (typed.length !== 1 || !typed[0].value.trim()) return;
      const to = new URL(form.getAttribute("action") || location.pathname, document.baseURI);
      if (!/^https?:$/.test(to.protocol) || to.host !== location.host) return;
      const parts = [];
      for (const i of form.elements) {
        if (!i.name || i.disabled || parts.length > 8) continue;
        if (i === typed[0]) parts.push(encodeURIComponent(i.name) + "=%s");
        else if (i.type === "hidden" && i.value.length < 40) parts.push(encodeURIComponent(i.name) + "=" + encodeURIComponent(i.value));
      }
      const address = to.origin + to.pathname + "?" + parts.join("&");
      if (address.length < 400) window.chrome.webview.postMessage({ sonari: "quick", address });
    } catch {}
  }, true);
})();
