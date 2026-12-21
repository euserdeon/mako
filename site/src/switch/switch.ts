// A MacBook opens, turns around and comes back as an Acer running Mako. It plays when the section
// comes into view, once, and nothing is drawn after that.
import {
  ACESFilmicToneMapping,
  BackSide,
  BoxGeometry,
  Color,
  DirectionalLight,
  Mesh,
  MeshBasicMaterial,
  MeshStandardMaterial,
  PerspectiveCamera,
  PMREMGenerator,
  Scene,
  WebGLRenderer,
} from 'three';
import { acer, macbook, SILVER, STEEL } from './laptops.ts';
import { ease, END, poseAt, TURN } from './timeline.ts';

const FOV = 15;
const LEAN = 3.5;
/** How much wider the Acer is. */
const WIDER = 32.28 / 31.26 - 1;
/** The most positions blended into one frame of the turn. */
const BLUR = 10;

async function picture(url: string) {
  const answer = await fetch(url);
  if (!answer.ok) throw new Error(`${url}: ${answer.status}`);
  return createImageBitmap(await answer.blob());
}

/** Puts the laptops on `stage`. `arrived` is called when the PC comes around. */
export async function start(stage: HTMLElement, arrived: () => void) {
  const [macos, mako] = await Promise.all([
    picture('/screens/macos.webp'),
    picture(stage.querySelector('img')!.src),
  ]);

  const renderer = new WebGLRenderer({ antialias: true, alpha: true });
  renderer.toneMapping = ACESFilmicToneMapping;
  const scene = new Scene();
  const studio = room();
  const light = new PMREMGenerator(renderer);
  scene.environment = light.fromScene(studio, 0.015).texture;
  light.dispose();
  const key = new DirectionalLight(0xffffff, 1.1);
  key.position.set(-18, 40, 30);
  scene.add(key);

  const mac = macbook(macos);
  const pc = acer(mako);
  scene.add(mac.group, pc.group);
  // `envMapIntensity` only counts for a material's own map, not for the scene's.
  scene.traverse((child) => {
    if (child instanceof Mesh && child.material instanceof MeshStandardMaterial) {
      if (child.material.envMapIntensity !== 1) child.material.envMap = scene.environment;
    }
  });
  const camera = new PerspectiveCamera(FOV, 1, 40, 900);

  const still = matchMedia('(prefers-reduced-motion: reduce)');
  const silver = new Color(SILVER);
  const steel = new Color(STEEL);
  /** Seconds into the animation. */
  let time = 0;
  let last = 0;
  let started = false;
  let there = false;

  // What the page shows. Frames are blended here, so the fast turn is blurred as a camera would.
  const shown = document.createElement('canvas');
  const output = shown.getContext('2d')!;

  /** Draws the moment `time`, blurred over the `span` seconds before it in `steps` positions. */
  const draw = (span = 0, steps = 1) => {
    output.clearRect(0, 0, shown.width, shown.height);
    output.globalCompositeOperation = 'lighter';
    output.globalAlpha = 1 / steps;
    for (let step = steps - 1; step >= 0; step--) {
      render(time - (span * step) / steps);
      output.drawImage(renderer.domElement, 0, 0);
    }
  };
  const render = (moment: number) => {
    const pose = poseAt(moment);
    const round = pose.yaw / TURN;
    mac.group.visible = round < 0.5;
    pc.group.visible = !mac.group.visible;
    const laptop = mac.group.visible ? mac : pc;
    laptop.open(pose.open);
    laptop.group.rotation.y = pose.yaw;
    // It turns about the middle of the open laptop: the lid leans back past the base.
    laptop.group.position.set(
      Math.sin(pose.yaw) * LEAN,
      -9 * pose.rise,
      Math.cos(pose.yaw) * LEAN,
    );
    shown.style.opacity = String(1 - ease(pose.rise, 0.3, 1));
    laptop.screen.color.setScalar(ease(pose.open, 0.25, 0.8));
    // The colour, width and logo go on changing from one to the other, so the trade has no seam.
    const melt = ease(round, 0.22, 0.8);
    laptop.metal.color.lerpColors(silver, steel, melt);
    mac.group.scale.x = 1 + WIDER * melt;
    pc.group.scale.x = (1 + WIDER * melt) / (1 + WIDER);
    mac.badge.opacity = 1 - ease(round, 0.38, 0.5);
    pc.badge.opacity = ease(round, 0.5, 0.62);
    if (round > 0.74 && started && !there) {
      there = true;
      arrived();
    }

    const ratio = stage.clientWidth / Math.max(stage.clientHeight, 1);
    const tan = Math.tan((FOV * Math.PI) / 360);
    // Seen from the corner a laptop is wider, so the camera steps back for the turn.
    const corner = Math.sin(Math.min(Math.max(round, 0), 1) * Math.PI) ** 2;
    const distance = Math.max(33 / (2 * tan), (41 + 3 * corner) / (2 * tan * ratio));
    const middle = 8.4;
    camera.position.set(
      0,
      middle + Math.sin(pose.pitch) * distance,
      Math.cos(pose.pitch) * distance,
    );
    camera.lookAt(0, middle, 0);
    renderer.render(scene, camera);
  };
  const tick = (now: number) => {
    // A frame that comes late must not skip the animation.
    const late = last ? (now - last) / 1000 : 0;
    const span = Math.min(late, 0.05);
    time = Math.min(time + span, END);
    last = now;
    const turned = Math.abs(poseAt(time).yaw - poseAt(time - span).yaw);
    // One position every degree and a half, or fewer where the device cannot keep up.
    const most = late > 0.024 ? BLUR / 2 : BLUR;
    draw(span, Math.min(Math.max(Math.ceil(turned / 0.026), 1), most));
    if (time < END) requestAnimationFrame(tick);
    else fit();
  };
  await renderer.compileAsync(scene, camera);
  // Each is drawn once out of sight, so its shapes and pictures are already up when it turns.
  for (time of [END, 0]) draw();
  if (still.matches) {
    time = END;
    started = true;
  }
  stage.prepend(shown);
  const fit = () => {
    // Still, it is drawn once, so it can have twice the pixels; turning, every frame counts.
    renderer.setPixelRatio(time < END ? Math.min(devicePixelRatio || 1, 2) : 2);
    // The canvas is wider than the stage (see the CSS), so a swinging lid is not cut off.
    const { clientWidth, clientHeight } = shown;
    renderer.setSize(clientWidth, clientHeight, false);
    shown.width = renderer.domElement.width;
    shown.height = renderer.domElement.height;
    camera.aspect = clientWidth / Math.max(clientHeight, 1);
    camera.updateProjectionMatrix();
    draw();
  };
  new ResizeObserver(fit).observe(stage);
  renderer.domElement.addEventListener('webglcontextrestored', () => draw());
  if (still.matches) return;
  // Plays once, when half of it shows.
  const seen = new IntersectionObserver(
    ([{ intersectionRatio }]) => {
      if (intersectionRatio < 0.5) return;
      seen.disconnect();
      started = true;
      requestAnimationFrame(tick);
    },
    { threshold: [0, 0.5] },
  );
  seen.observe(stage);
}

/** A dark photo studio: what the metal reflects. Cold light on the left, blue on the right. */
function room() {
  const scene = new Scene();
  const box = new BoxGeometry();
  const panel = (color: number, power: number, at: number[], size: number[]) => {
    const material = new MeshBasicMaterial({ color });
    material.color.multiplyScalar(power);
    const mesh = new Mesh(box, material);
    mesh.position.set(at[0], at[1], at[2]);
    mesh.scale.set(size[0], size[1], size[2]);
    scene.add(mesh);
  };
  const walls = new Mesh(box, new MeshBasicMaterial({ color: 0x28313b, side: BackSide }));
  walls.scale.setScalar(40);
  scene.add(walls);
  panel(0xffffff, 7, [0, 18, 2], [22, 0.5, 12]);
  panel(0xffffff, 3, [0, 16, 19], [26, 4, 0.5]);
  // Below and in front: what the back of a lid leaning towards the camera sees.
  panel(0xdfeaf5, 2.6, [0, -19, 5], [39, 0.5, 28]);
  panel(0xffffff, 0.8, [0, -4, 19], [30, 6, 0.5]);
  panel(0x8fe0f2, 8, [-19, 6, 2], [0.5, 12, 8]);
  panel(0x6f9dff, 8, [19, 6, 0], [0.5, 12, 8]);
  panel(0xffffff, 5, [0, 12, -19], [24, 4, 0.5]);
  return scene;
}
