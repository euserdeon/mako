import type { MakoGlass } from '../glass/mako-glass.ts';
import '../glass/mako-glass.ts';
import { hero } from './hero.ts';
import { highlights } from './highlights.ts';
import { turn } from './turn.ts';

hero(document.querySelector<MakoGlass>('.hero')!);
turn(document.querySelector<MakoGlass>('.sea')!);
highlights(document.querySelector<HTMLElement>('.highlights')!);
