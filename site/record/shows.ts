// What happens on each highlight's card, recorded by `record.ts`.
import type { Rect } from '../src/glass/params.ts';
import { Spring } from '../src/glass/spring.ts';
import { center, dot, grow, type Blob, type Show, type Stage } from './stage.ts';

const NONE = (r: Rect) => dot(r, 0);
const put = (element: HTMLElement, x: number, y: number, scale = 1) => {
  element.style.transform = `translate(${x}px, ${y}px) translate(-50%, -50%) scale(${scale})`;
};
const clamp = (v: number, min = 0, max = 1) => Math.min(Math.max(v, min), max);

/** The Dock's magnification, under a pointer. */
function dock(stage: Stage): Show {
  const [pill] = stage.glass('.dock');
  const icons = stage.glass('.dock i');
  const glyphs = stage.all('.glyphs svg') as unknown as HTMLElement[];
  const arrow = stage.one('.arrow');
  const x = new Spring(0);
  const swell = new Spring(0);
  const at = (i: number) => center(icons[i].home).x;

  return {
    reset() {
      x.jump(at(0) - icons[0].home.w * 1.4);
      swell.jump(0);
    },
    script: [
      [0.5, () => ((swell.target = 1), (x.target = at(icons.length - 1)))],
      [2.7, () => (x.target = at(Math.floor(icons.length / 2)))],
      [4.6, () => (swell.target = 0)],
    ],
    frame(dt) {
      x.step(dt, { stiffness: 9, damping: 5.6 });
      swell.step(dt, { stiffness: 190, damping: 22 });
      const size = icons[0].home.w;
      const more = icons.map((icon) => {
        const away = (center(icon.home).x - x.value) / (size * 2.9);
        return size * 0.85 * swell.value * Math.max(1 - away * away, 0);
      });
      const wanted = more.reduce((sum, by) => sum + by, 0);
      // Never past the card.
      const room = stage.scene.clientWidth * 0.95 - pill.home.w;
      const fit = wanted > 0 ? clamp(room / wanted) : 0;
      const sizes = more.map((by) => size + by * fit);
      const extra = wanted * fit;
      let left = -extra / 2;
      icons.forEach((icon, i) => {
        const { x: from, y, h } = icon.home;
        const rect = { x: from + left, y: y + h - sizes[i], w: sizes[i], h: sizes[i] };
        left += sizes[i] - size;
        icon.jump(() => rect);
        put(glyphs[i], center(rect).x, center(rect).y, sizes[i] / size);
      });
      const { home } = pill;
      pill.jump(() => ({ ...home, x: home.x - extra / 2, w: home.w + extra }));
      put(arrow, x.value, center(home).y);
      arrow.style.opacity = String(clamp(swell.value));
      // With the Dock flat again, where the pointer is no longer shows.
      return !swell.settled || (swell.value > 0 && !x.settled);
    },
  };
}

/** A drop that moves between `stops`. */
function picker(stage: Stage, drop: Blob, stops: HTMLElement[], by: () => number, chosen?: (i: number) => void) {
  const pick = (i: number) => {
    const stop = stops[i];
    stops.forEach((each) => each.toggleAttribute('data-on', each === stop));
    drop.go(() => grow(placeOf(stage, stop), by()));
    chosen?.(i);
  };
  return pick;
}
function placeOf(stage: Stage, element: HTMLElement): Rect {
  const blob = stage.blobs.find((each) => each.element === element);
  if (blob) return blob.home;
  const [box, origin] = [element.getBoundingClientRect(), stage.scene.getBoundingClientRect()];
  return { x: box.x - origin.x, y: box.y - origin.y, w: box.width, h: box.height };
}

/** A drop opens into the search field, and the results pour out of it. */
function spotlight(stage: Stage): Show {
  const [field] = stage.glass('.field');
  const [panel] = stage.glass('.results');
  const [drop] = stage.glass('.drop');
  const query = stage.one('.query');
  const text = query.dataset.text!;
  const rows = stage.all('.row');
  const pick = picker(stage, drop, rows, () => 0);
  const type = (n: number) => () => (query.textContent = text.slice(0, n));
  return {
    reset() {
      stage.scene.classList.remove('open', 'found');
      type(0)();
      field.jump(() => dot(field.home, field.home.h * 0.2));
      panel.jump(() => NONE(field.home));
      drop.jump(() => NONE(field.home));
    },
    script: [
      [0.15, () => field.go(() => dot(field.home, field.home.h))],
      [0.5, () => (field.go(() => field.home), stage.scene.classList.add('open'))],
      ...[...text].map((_, i): [number, () => void] => [1.05 + i * 0.16, type(i + 1)]),
      [1.6, () => panel.jump(() => field.home)],
      [1.61, () => (panel.go(() => panel.home), field.knock(160))],
      [1.85, () => stage.scene.classList.add('found')],
      [1.95, () => (drop.jump(() => dot(placeOf(stage, rows[0]), 8)), pick(0))],
      [2.9, () => pick(1)],
      [3.5, () => pick(2)],
      [4.2, () => pick(0)],
    ],
  };
}

/** The same files as icons, a list and columns. */
function finder(stage: Stage): Show {
  const [panel] = stage.glass('.window');
  const [drop] = stage.glass('.drop');
  const files = stage.glass('.file');
  const names = stage.all('.name');
  const glyphs = stage.all('.glyphs svg') as unknown as HTMLElement[];
  const area = stage.one('.files');
  const beside = new Spring(0);
  let view = 0;
  const spot = (i: number): Rect => {
    const { x, y, w, h } = placeOf(stage, area);
    const em = stage.em;
    if (view === 0) {
      const size = 4.2 * em;
      const [cw, ch] = [w / 4, h / 2];
      return { x: x + (i % 4) * cw + (cw - size) / 2, y: y + Math.floor(i / 4) * ch + (ch - size) / 2 - em * 0.8, w: size, h: size };
    }
    const size = (view === 1 ? 1.75 : 2.3) * em;
    if (view === 1) return { x: x + em, y: y + (i * h) / 8 + (h / 8 - size) / 2, w: size, h: size };
    return { x: x + em * 0.6 + (Math.floor(i / 3) * w) / 3, y: y + ((i % 3) * h) / 3.4 + em, w: size, h: size };
  };
  const pick = picker(stage, drop, stage.all('.view'), () => 0, (i) => {
    view = i;
    stage.scene.dataset.view = String(i);
    beside.target = i ? 1 : 0;
    files.forEach((file, n) => file.go(() => spot(n)));
  });
  return {
    reset() {
      stage.scene.classList.remove('open');
      view = 0;
      beside.jump(0);
      panel.jump(() => dot(panel.home, panel.home.h * 0.3));
      drop.jump(() => NONE(placeOf(stage, stage.all('.view')[0])));
      for (const file of files) file.jump(() => NONE(panel.home));
    },
    script: [
      [0.15, () => panel.go(() => panel.home)],
      [0.45, () => (stage.scene.classList.add('open'), pick(0))],
      [1.9, () => pick(1)],
      [3.2, () => pick(2)],
    ],
    frame(dt) {
      beside.step(dt, { stiffness: 170, damping: 22 });
      const em = stage.em;
      const full = 4.2 * em;
      files.forEach((file, i) => {
        const { x, y } = center(file.rect);
        const { w, h } = file.rect;
        const scale = Math.min(w, h) / full;
        put(glyphs[i], x, y, scale);
        const half = names[i].offsetWidth / 2;
        const b = beside.value;
        put(names[i], x + b * (w / 2 + half + 0.7 * em), y + (1 - b) * (h / 2 + 1.1 * em));
      });
      return !beside.settled;
    },
  };
}

/** Control Center's modules drip from the menu bar. */
function menubar(stage: Stage): Show {
  const [bar] = stage.glass('.strip');
  const modules = stage.glass('.module');
  const knobs = stage.glass('.knob');
  const tracks = stage.all('.track');
  const corner = () => dot(placeOf(stage, stage.one('.center')), stage.em * 1.2);
  const slide = (i: number, level: number) => {
    knobs[i].go(() => {
      const track = placeOf(stage, tracks[i]);
      const { w, h } = knobs[i].home;
      return { x: track.x + level * (track.w - w), y: center(track).y - h / 2, w, h };
    });
  };
  return {
    reset() {
      stage.scene.classList.remove('open');
      bar.jump(() => bar.home);
      for (const each of [...modules, ...knobs]) each.jump(() => NONE(corner()));
    },
    script: [
      [0.4, () => bar.knock(90)],
      ...modules.map((module, i): [number, () => void] => [
        0.45 + i * 0.1,
        () => (module.jump(corner), module.go(() => module.home)),
      ]),
      [
        0.95,
        () => {
          stage.scene.classList.add('open');
          knobs.forEach((knob, i) => {
            knob.jump(() => {
              const { x, y, h } = placeOf(stage, tracks[i]);
              return { x: x + h, y: y + h / 2, w: 0, h: 0 };
            });
          });
        },
      ],
      [1.1, () => (slide(0, 0.25), slide(1, 0.8))],
      [2.1, () => slide(0, 0.9)],
      [3.1, () => slide(1, 0.35)],
      [4.0, () => slide(0, 0.6)],
    ],
    frame() {
      tracks.forEach((track, i) => {
        const { x, w } = knobs[i].rect;
        const from = Math.max(x - placeOf(stage, track).x, 0);
        track.style.setProperty('--from', `${from}px`);
        track.style.setProperty('--to', `${from + w}px`);
      });
      return false;
    },
  };
}

/** A drop hops from window to window. */
function switcher(stage: Stage): Show {
  const [panel] = stage.glass('.panel');
  const [drop] = stage.glass('.drop');
  const thumbs = stage.glass('.thumb').filter(({ element }) => element.offsetWidth);
  const keys = stage.glass('.key');
  const pick = picker(stage, drop, thumbs.map(({ element }) => element), () => stage.em * 0.55);
  const tab = (i: number) => () => {
    pick(i % thumbs.length);
    keys[1].knock(-190);
  };
  return {
    reset() {
      stage.scene.classList.remove('open');
      panel.jump(() => dot(panel.home, panel.home.h * 0.2));
      for (const each of [drop, ...thumbs]) each.jump(() => NONE(panel.home));
      for (const key of keys) key.jump(() => key.home);
    },
    script: [
      [0.3, () => keys[0].go(() => grow(keys[0].home, -stage.em * 0.22))],
      [0.6, () => (panel.go(() => panel.home), keys[1].knock(-190))],
      [0.75, () => thumbs.forEach((thumb) => thumb.go(() => thumb.home))],
      [0.9, () => (stage.scene.classList.add('open'), drop.jump(() => thumbs[0].home), pick(0))],
      [1.6, tab(1)],
      [2.2, tab(2)],
      [2.8, tab(3)],
      [3.4, tab(4)],
      [4.2, () => keys[0].go(() => keys[0].home)],
    ],
  };
}

/** This month, the time now and a timer. */
function calendar(stage: Stage): Show {
  const now = new Date();
  const [year, month] = [now.getFullYear(), now.getMonth()];
  const name = new Intl.DateTimeFormat('en-US', { month: 'long', year: 'numeric' });
  stage.one('.month-name').textContent = name.format(now);
  const days = stage.one('.days');
  const count = new Date(year, month + 1, 0).getDate();
  for (let day = 1; day <= count; day++) {
    const cell = days.appendChild(document.createElement('span'));
    cell.textContent = String(day);
    if (day === 1) cell.style.gridColumnStart = String(new Date(year, month, 1).getDay() + 1);
  }
  const cells = [...days.children] as HTMLElement[];
  const [page] = stage.glass('.page');
  const [drop] = stage.glass('.drop');
  const [face] = stage.glass('.clock');
  const [timer] = stage.glass('.timer');
  const left = stage.one('.left');
  // Its pill is measured with the time in it.
  left.textContent = '0:00';
  const hands = new Spring(0);
  const pick = picker(stage, drop, cells, () => 0);
  const part = (share: number) => () => pick(Math.round((now.getDate() - 1) * share));
  const tick = (n: number) => () => {
    left.textContent = `0:0${n}`;
    if (!n) timer.knock(150);
  };
  return {
    reset() {
      stage.scene.classList.remove('open');
      hands.jump(0);
      tick(4)();
      page.jump(() => dot(page.home, page.home.h * 0.2));
      drop.jump(() => NONE(page.home));
      face.jump(() => dot(face.home, 0));
      timer.jump(() => dot(timer.home, 0));
    },
    script: [
      [0.15, () => page.go(() => page.home)],
      [0.35, () => face.go(() => face.home)],
      [0.5, () => timer.go(() => timer.home)],
      [0.55, () => (stage.scene.classList.add('open'), (hands.target = 1))],
      [0.9, () => (drop.jump(() => dot(placeOf(stage, cells[0]), 4)), part(0)())],
      [1.4, tick(3)],
      [1.5, part(0.35)],
      [2.0, part(0.7)],
      [2.4, tick(2)],
      [2.5, part(1)],
      [3.4, tick(1)],
      [4.4, tick(0)],
    ],
    frame(dt) {
      hands.step(dt, { stiffness: 26, damping: 7.5 });
      const minutes = now.getHours() * 60 + now.getMinutes();
      stage.one('.hour').style.rotate = `${((minutes % 720) / 2) * hands.value}deg`;
      stage.one('.minute').style.rotate = `${((minutes % 60) * 6 + 360) * hands.value}deg`;
      return !hands.settled;
    },
  };
}

export const shows: Record<string, (stage: Stage) => Show> = {
  dock,
  spotlight,
  finder,
  menubar,
  switcher,
  calendar,
};
