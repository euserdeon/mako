// Sonari's hand on the films and sounds of a page, for its menus (see `media.rs`). It runs only as a
// menu is about to open, or something is chosen in one, in a world the page's scripts do not see, and
// where what they changed in theirs is not met.
globalThis.sonariMedia ??= (() => {
  // The film or sound the menu is about, and the frame that is where the menu was asked for.
  let it = null;
  const self = { frame: null };
  // Who waits to be told that a film came back from its window, and whether it is Sonari's doing.
  let waits = null;
  let ours = false;
  // The film that did last, unless it was.
  let came = null;

  // Every film and sound of `root`, those in open shadow trees too.
  const all = (root, out = []) => {
    for (const e of root.querySelectorAll('*')) {
      if (e instanceof HTMLMediaElement) out.push(e);
      if (e.shadowRoot) all(e.shadowRoot, out);
    }
    return out;
  };

  // What is at a point, the topmost first, inside open shadow trees too.
  const under = (root, x, y) =>
    root.elementsFromPoint(x, y).flatMap((e) => (e.shadowRoot && e.shadowRoot !== root ? [...under(e.shadowRoot, x, y), e] : [e]));

  const has = (m) => m.readyState > 0 || !!m.srcObject || (!!m.currentSrc && m.networkState !== HTMLMediaElement.NETWORK_NO_SOURCE);
  const film = (m) => m instanceof HTMLVideoElement;
  const seen = (m) => m.checkVisibility({ opacityProperty: true, visibilityProperty: true });
  // A film that goes round behind the words of a page is part of how it looks: it starts by itself
  // and has no sound at all. One that is only muted (a short film of a social site) is not.
  const paper = (m) => film(m) && m.muted && m.loop && m.autoplay && !m.controls && !m.webkitAudioDecodedByteCount;
  const holder = (m) => m.getRootNode();
  const out = (m) => film(m) && holder(m).pictureInPictureElement === m;
  const full = (m) => {
    for (let e = holder(m).fullscreenElement; e; ) {
      if (e === m || e.contains(m)) return true;
      e = e.shadowRoot && e.shadowRoot.fullscreenElement;
    }
    return document.fullscreenElement?.contains(m) ?? false;
  };
  // How far it can be moved through, in seconds.
  const span = (m) => (m.seekable.length ? m.seekable.end(m.seekable.length - 1) - m.seekable.start(0) : 0);
  const spoken = (m) => [...m.textTracks].filter((t) => t.kind === 'subtitles' || t.kind === 'captions');

  // Whether the picture it shows can be read: not that of a protected film, nor of one from a site
  // that did not say it may be.
  const readable = (m) => {
    if (!film(m) || m.mediaKeys || m.readyState < HTMLMediaElement.HAVE_CURRENT_DATA || !m.videoWidth) return false;
    try {
      const canvas = new OffscreenCanvas(1, 1);
      const ink = canvas.getContext('2d');
      ink.drawImage(m, 0, 0, 1, 1);
      ink.getImageData(0, 0, 1, 1);
      return true;
    } catch {
      return false;
    }
  };

  const tell = (m, covered) => ({
    film: film(m),
    covered,
    playing: !m.paused && !m.ended,
    muted: m.muted || m.volume === 0,
    rate: Math.round(m.playbackRate * 100),
    loops: m.loop,
    controls: m.controls,
    live: m.duration === Infinity,
    span: Math.min(span(m), 1e9),
    pip: !film(m) ? 'none' : out(m) ? 'in' : m.disablePictureInPicture || !document.pictureInPictureEnabled ? 'refused' : m.readyState > 0 && m.videoWidth > 0 ? 'can' : 'none',
    full: !film(m) ? 'none' : full(m) ? 'in' : document.fullscreenEnabled ? 'can' : 'none',
    // An address that says something outside this page (not a `blob:` one, made here).
    source: /^https?:/.test(m.currentSrc) ? m.currentSrc : '',
    picture: readable(m),
    tracks: spoken(m).map((t) => ({ name: t.label || t.language, on: t.mode === 'showing' })),
  });

  // What is where the page was clicked: a film or sound, or the frame to look in, and where in it.
  self.at = (x, y) => {
    it = null;
    self.frame = null;
    const there = under(document, x, y);
    // One the mouse goes through is not in what is there.
    const held = (m) => {
      const r = m.getBoundingClientRect();
      return x >= r.left && x < r.right && y >= r.top && y < r.bottom && r.width >= 40 && r.height >= 20;
    };
    const found = all(document).filter((m) => has(m) && (there[0] === m || (held(m) && seen(m) && !paper(m))));
    const place = (m) => (there.includes(m) ? there.indexOf(m) : there.length);
    const size = (m) => m.offsetWidth * m.offsetHeight;
    found.sort((a, b) => place(a) - place(b) || b.paused - a.paused || size(a) - size(b));
    const at = there.findIndex((e) => e.localName === 'iframe' || e.localName === 'frame');
    if (found.length && (at < 0 || place(found[0]) < at)) {
      it = found[0];
      return { media: tell(it, there[0] !== it) };
    }
    if (at < 0) return {};
    self.frame = there[at];
    const r = self.frame.getBoundingClientRect();
    const style = getComputedStyle(self.frame);
    const inside = (from, side, whole, edge, pad) => (from - side) / (whole || 1) - edge - (parseFloat(pad) || 0);
    return {
      inner: [
        inside(x, r.left, r.width / self.frame.offsetWidth, self.frame.clientLeft, style.paddingLeft),
        inside(y, r.top, r.height / self.frame.offsetHeight, self.frame.clientTop, style.paddingTop),
      ],
    };
  };

  // The same, for a point in the window's pixels from the page's corner.
  self.click = (x, y) => {
    const { scale, offsetLeft, offsetTop } = visualViewport;
    return self.at(x / devicePixelRatio / scale + offsetLeft, y / devicePixelRatio / scale + offsetTop);
  };

  // The film or sound this document is most about, and how much it is.
  self.best = () => {
    const worth = (m) => {
      const r = m.getBoundingClientRect();
      const wide = Math.max(0, Math.min(r.right, innerWidth) - Math.max(r.left, 0));
      const tall = Math.max(0, Math.min(r.bottom, innerHeight) - Math.max(r.top, 0));
      const share = Math.min(1, (wide * tall) / Math.max(1, innerWidth * innerHeight));
      const playing = !m.paused && !m.ended;
      return (out(m) ? 1000 : 0) + (playing && !m.muted ? 200 : 0) + (playing ? 50 : 0) + (m.currentTime > 0 ? 20 : 0) + (film(m) ? 10 : 0) + share * 9;
    };
    const found = all(document).filter((m) => has(m) && (out(m) || !paper(m)) && (!film(m) || out(m) || seen(m) || !m.paused));
    it = found.map((m) => [worth(m), m]).sort((a, b) => b[0] - a[0])[0]?.[1] ?? null;
    return it ? { media: tell(it, true), worth: worth(it) } : {};
  };

  const left = (e) => {
    const m = e.composedPath()[0];
    const theirs = !ours && e.isTrusted && m.isConnected;
    came = theirs ? m : null;
    ours = false;
    waits?.(theirs);
    waits = null;
  };
  // The engine closes a film's window as its cross and its way back to the tab are clicked, and tells
  // nobody which: the cross stops the film too, just before or just after it is out.
  self.goesOn = () => came?.isConnected && !came.paused;
  // Answers once a film left its window: whether it was not Sonari's doing. Nothing, to the one who
  // asked before.
  self.back = () => {
    waits?.(null);
    addEventListener('leavepictureinpicture', left, true);
    return new Promise((done) => (waits = done));
  };

  const frameOf = async (m) => {
    const canvas = document.createElement('canvas');
    canvas.width = m.videoWidth;
    canvas.height = m.videoHeight;
    canvas.getContext('2d').drawImage(m, 0, 0);
    // Refused for a film of another site that did not say it may be read.
    const blob = await new Promise((done, no) => canvas.toBlob((b) => (b ? done(b) : no(new Error('empty'))), 'image/png'));
    return new Promise((done, no) => {
      const read = new FileReader();
      read.onload = () => done(read.result);
      read.onerror = () => no(read.error);
      read.readAsDataURL(blob);
    });
  };

  // Does what was chosen to the film or sound the menu was about. True, or what was asked of it.
  self.act = async (what, value) => {
    const m = it;
    if (!m || !m.isConnected) return false;
    switch (what) {
      case 'play':
        if (value) await m.play();
        else m.pause();
        return true;
      case 'mute':
        m.muted = value;
        if (!value && m.volume === 0) m.volume = 1;
        return true;
      case 'rate':
        m.playbackRate = value / 100;
        return true;
      case 'loop':
        m.loop = value;
        return true;
      case 'controls':
        m.controls = value;
        return true;
      case 'skip': {
        const to = m.currentTime + value;
        m.currentTime = m.seekable.length ? Math.max(m.seekable.start(0), Math.min(m.seekable.end(m.seekable.length - 1), to)) : to;
        return true;
      }
      case 'full':
        if (value) await m.requestFullscreen();
        else await document.exitFullscreen();
        return true;
      case 'pip':
        if (value) {
          // In a shadow tree, what happens to it is told no further than there.
          m.addEventListener('leavepictureinpicture', left);
          await m.requestPictureInPicture();
        } else if (out(m)) {
          ours = true;
          await document.exitPictureInPicture();
        }
        return true;
      case 'track':
        spoken(m).forEach((t, n) => (t.mode = n === value ? 'showing' : 'disabled'));
        return true;
      case 'picture':
        return await frameOf(m);
    }
    return false;
  };
  return self;
})();
