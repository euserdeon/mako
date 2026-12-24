// Asked by Sonari once the engine has a tooltip to show: what it says. It finds the words as the
// engine does (`HitTestResult::Title`, then `Element::DefaultToolTip`) and only reads: nothing of
// the page is changed, so its scripts, its observers and screen readers see nothing of this.
//
// A function of the tree to look in (a document, or a closed shadow root); with `bare` it gives the
// element under the mouse itself.
((root, bare) => {
  const SVG = 'http://www.w3.org/2000/svg';
  let at = null;
  while (root) {
    // The mouse's own trail, in document order: the last is the innermost.
    const under = root.querySelectorAll(':hover');
    if (!under.length) break;
    at = under[under.length - 1];
    root = at.shadowRoot;
    if (!root && /^(iframe|frame|object)$/.test(at.localName)) {
      try {
        root = at.contentDocument;
      } catch {
        root = null;
      }
      // Another site's: that frame is asked by itself.
      if (!root && at.localName !== 'object') return bare ? null : { frame: true };
    }
  }
  if (bare) return at;
  if (!at) return { away: true };

  const above = (e) => e.assignedSlot || e.parentElement || e.getRootNode().host || null;
  const own = (e) => {
    if (e.namespaceURI !== SVG) return e.getAttribute('title');
    for (const child of e.children) {
      if (child.localName === 'title' && child.namespaceURI === SVG) return child.textContent;
    }
    return null;
  };
  let text = null;
  // The nearest one counts, an empty one too: it says there is nothing to say.
  for (let e = at; e && text === null; e = above(e)) text = own(e);

  let nofile = false;
  if (text === null) {
    if (at.localName === 'input' && at.type === 'file') {
      text = Array.from(at.files || [], (file) => file.name).join('\n');
      nofile = !text;
    } else if (typeof at.validationMessage === 'string' && !(at.form && at.form.noValidate)) {
      text = at.validationMessage;
    }
  }
  // Only these can hold a shadow tree, and a closed one is not told of here.
  const shut =
    !at.shadowRoot &&
    (at.localName.includes('-') ||
      /^(article|aside|blockquote|body|div|footer|h[1-6]|header|main|nav|p|section|span)$/.test(at.localName));
  // A viewer inside the page (a PDF's) tells nobody what it has.
  const blind = /^(embed|object)$/.test(at.localName);
  return { text, nofile, shut, blind };
})
