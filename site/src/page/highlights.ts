// The highlights: wide cards that pass by themselves, each with a short film of Mako's glass made
// by `record/`. The bar that fills in the current dot is the clock: pausing it, or scrolling away,
// stops the film too.
//
// Nothing here works on each frame: the browser plays the film and moves the cards by itself. The
// controls are CSS for the same reason. As lenses they read the film back from the GPU, which
// takes Firefox longer than a frame.
import { Spring } from '../glass/spring.ts';

const still = matchMedia('(prefers-reduced-motion: reduce)');
/** The cards of narrow screens are tall, and so are their films. */
const tall = matchMedia('(max-width: 52rem)');
const TYPE = document.createElement('video').canPlayType('video/webm; codecs="vp9"') ? 'webm' : 'mp4';

/** Lets go fast, runs a touch past its place and settles. */
const GLIDE = { stiffness: 95, damping: 15.5 };
const GLIDE_TIME = 1;
const GLIDE_EASING = (() => {
  const spring = new Spring(0);
  spring.target = 1;
  const points = [0];
  for (let i = 0; i < 60; i++) {
    spring.step(GLIDE_TIME / 60, GLIDE);
    points.push(+spring.value.toFixed(4));
  }
  points[60] = 1;
  return `linear(${points})`;
})();

/** A card's film. Until it can play, the card shows its picture. */
class Film {
  readonly video: HTMLVideoElement;
  private card: HTMLElement;

  constructor(card: HTMLElement) {
    this.card = card;
    this.video = card.querySelector('video')!;
    const { video } = this;
    video.addEventListener('playing', () => (card.dataset.ready = ''));
    tall.addEventListener('change', () => {
      if (!video.src) return;
      const playing = !video.paused;
      delete card.dataset.ready;
      video.removeAttribute('src');
      if (playing) this.start();
      else this.load();
    });
  }

  load() {
    if (this.video.src) return;
    this.video.preload = 'auto';
    this.video.src = `/media/${this.card.dataset.show}${tall.matches ? '-tall' : ''}.${TYPE}`;
  }

  start() {
    this.load();
    this.video.currentTime = 0;
    this.resume();
  }

  resume() {
    // A phone saving power may refuse: the picture stays.
    if (!this.video.ended) this.video.play().catch(() => {});
  }
}

export function highlights(section: HTMLElement) {
  const strip = section.querySelector<HTMLElement>('.cards')!;
  const reel = strip.querySelector<HTMLElement>('.reel')!;
  const cards = [...reel.children] as HTMLElement[];
  const list = section.querySelector<HTMLElement>('.dots')!;
  const toggle = section.querySelector<HTMLButtonElement>('.toggle')!;
  const films = cards.map((card) => new Film(card));
  let current = -1;

  let move: Animation | null = null;

  const dots = cards.map((card, index) => {
    const dot = document.createElement('button');
    dot.ariaLabel = card.querySelector('h3')!.textContent;
    const bar = dot.appendChild(document.createElement('span'));
    bar.appendChild(document.createElement('i'));
    bar.addEventListener('animationend', () => go((index + 1) % cards.length));
    dot.addEventListener('click', () => go(index));
    list.append(dot);
    return dot;
  });

  const placeOf = (card: HTMLElement) =>
    card.offsetLeft - (strip.clientWidth - card.offsetWidth) / 2;

  const show = () => {
    if (!still.matches || section.hasAttribute('data-playing')) films[current].start();
    films[(current + 1) % films.length].load();
  };
  const mark = (index: number) => {
    if (index === current) return;
    films[current]?.video.pause();
    current = index;
    if (section.hasAttribute('data-seen')) show();
    cards.forEach((card, i) => card.toggleAttribute('data-on', i === index));
    const bars = dots.map((dot) => dot.firstElementChild!);
    const before = bars.map((bar) => bar.getBoundingClientRect());
    dots.forEach((dot, i) => (dot.ariaCurrent = i === index ? 'true' : null));
    if (still.matches || !before[0].width) return;
    // The dots are in their new places already; they slide and stretch from the old ones.
    const after = bars.map((bar) => bar.getBoundingClientRect());
    bars.forEach((bar, i) => {
      const [a, b] = [before[i], after[i]];
      const away = a.x + a.width / 2 - b.x - b.width / 2;
      const stretch = a.width / b.width;
      if (Math.abs(away) < 0.5 && Math.abs(stretch - 1) < 0.01) return;
      bar.animate(
        { transform: [`translateX(${away}px) scaleX(${stretch})`, 'none'] },
        { duration: 450, easing: 'cubic-bezier(0.2, 1.2, 0.4, 1)' },
      );
    });
  };

  const nearest = () => {
    const off = cards.map((card) => Math.abs(placeOf(card) - strip.scrollLeft));
    mark(off.indexOf(Math.min(...off)));
  };

  /** Stops the cards where they are. Returns how far that is from their place. */
  const halt = () => {
    if (!move) return 0;
    const away = new DOMMatrix(getComputedStyle(reel).transform).e;
    move.cancel();
    move = null;
    return away;
  };
  const go = (index: number) => {
    const from = strip.scrollLeft - halt();
    mark(index);
    // Snapping follows the moving cards, which would undo the move.
    strip.style.scrollSnapType = 'none';
    strip.scrollTo({ left: placeOf(cards[index]), behavior: 'instant' });
    // The strip is there already; the cards catch up.
    const away = strip.scrollLeft - from;
    if (still.matches || Math.abs(away) < 1) {
      strip.style.scrollSnapType = '';
      return;
    }
    const mine = reel.animate(
      { transform: [`translateX(${away}px)`, 'none'] },
      { duration: GLIDE_TIME * 1000, easing: GLIDE_EASING },
    );
    move = mine;
    mine.onfinish = () => {
      if (move !== mine) return;
      move = null;
      strip.style.scrollSnapType = '';
      // A finger may have dragged the strip meanwhile.
      nearest();
    };
  };

  strip.addEventListener('scroll', () => move || nearest(), { passive: true });
  strip.addEventListener('keydown', (event) => {
    const step = { ArrowRight: 1, ArrowLeft: -1 }[event.key];
    if (!step) return;
    event.preventDefault();
    go(Math.min(Math.max(current + step, 0), cards.length - 1));
  });
  cards.forEach((card, index) => {
    card.addEventListener('click', () => index !== current && go(index));
  });

  const play = (on: boolean) => {
    section.toggleAttribute('data-playing', on);
    toggle.ariaLabel = (on ? toggle.dataset.pause : toggle.dataset.play)!;
  };
  toggle.addEventListener('click', () => {
    const on = !section.hasAttribute('data-playing');
    play(on);
    if (on) films[current].resume();
    else films[current].video.pause();
  });
  play(!still.matches);

  let begun = false;
  new IntersectionObserver(
    ([{ intersectionRatio }]) => {
      const seen = intersectionRatio >= 0.5;
      if (seen === section.hasAttribute('data-seen')) return;
      section.toggleAttribute('data-seen', seen);
      if (!seen) films[current].video.pause();
      else if (!begun) show();
      else if (section.hasAttribute('data-playing')) films[current].resume();
      begun ||= seen;
    },
    { threshold: [0, 0.5] },
  ).observe(strip);
  // The first film waits until the section is near.
  const near = new IntersectionObserver(
    ([{ isIntersecting }]) => {
      if (!isIntersecting) return;
      near.disconnect();
      if (!still.matches) films[current].load();
    },
    { rootMargin: '1200px' },
  );
  near.observe(section);
  new ResizeObserver(() => {
    halt();
    strip.style.scrollSnapType = '';
    strip.scrollLeft = placeOf(cards[Math.max(current, 0)]);
  }).observe(strip);
  mark(0);
  section.dataset.live = '';
}
