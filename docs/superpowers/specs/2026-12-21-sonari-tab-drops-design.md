# Sonari: tabs as Drops (design)

Approved in conversation on 2026-12-21 ("Pode fazer"). Short design: what was agreed, plus
the calls the builder made, marked *(call)*.

## Intent

Sonari's tabs copy Safari's: a full-width row of equal tabs (Separate) or tabs in the toolbar
(Compact). The user wants something of Mako's own, "muito diferenciado". The Drops layout
borrows the Dock's language: a glass island of round drops, magnification, and the desktop's
stacks. It also shows the RAM work: you can see which tabs are asleep.

## What the user sees

- **The island.** Under the toolbar, in the tab row, a Liquid Glass capsule sized to its
  contents and centred in the row, as the Dock is in its band. It is not full width.
- **The front tab** is a wide pill inside the island: favicon, title, the close ×, and the
  audio button when playing. Every other tab is a round **drop** with its site's icon.
- **Stacks.** Tabs of the same site join one drop with a count badge. A stack sits where its
  first tab is, and its tabs keep their order.
  - The stack holding the front tab is the pill, with the badge on the pill.
  - Clicking a stack's drop brings back the tab of that stack seen last.
- **Hover.**
  - Drops swell with the Dock's cos² curve: neighbours move apart, and it settles back when the
    pointer leaves.
  - After a short dwell, a glass card opens under the drop with the title, the address and a
    thumbnail of the page. It follows the pointer from drop to drop without closing between them.
  - On a stack, the card fans out the stack: one row per tab with its thumbnail. A click picks
    that tab.
- **Sleeping tabs** are drawn translucent: those Memory Saver put to sleep, and those restored
  but not yet loaded. Their card says the tab is asleep and saving memory.
- **Pinned tabs** are drops at the island's start, after a short divider, as the Dock's apps
  sit before its separator. Pinned tabs never stack.
- **Dragging.**
  - Dragging a drop along the island reorders it.
  - Dropping it on another drop stacks the two.
  - Dragging a row out of a stack's card takes that tab out of the stack, and it stays apart
    from then on.
- **Settings.** Ajustes › Abas › Disposição gets a third choice, "Gotas". It becomes the
  default. Separate and Compact stay.
- **Existing users are moved to Drops once** *(call)*. A choice made later is kept.

## Rules

- **Site** means `site_key` (host without `www.`) *(call: no public-suffix list, so `en.` and
  `pt.wikipedia.org` stack apart)*.
- **Each tab has a stack mark** *(call)*:
  - `Auto` (default): stacks with the site's other `Auto` tabs.
  - `Alone`: was taken out of a stack, and never stacks again.
  - `With(n)`: stacked by hand.
- **Manual stacks and `Alone` survive a restart** *(call)*. The session keeps each tab's mark
  beside its address, and old session files, which list addresses only, still load.
- **Crowding** *(call)*: drops shrink from 26 to 18 DIP and the gaps tighten. If they still do
  not fit, the last drop becomes "+N", which opens the tab overview.
- **Thumbnails:**
  - A tab's picture is taken when it leaves the front, at the 480 px the overview already uses.
  - A tab put to sleep keeps its last picture.
  - A tab with no picture yet shows its icon large *(call)*.
- **Context menu:** the tab menu works on drops as it does on tabs. It gains "Remove from
  Stack" on a stacked tab *(call)*.
- **Keyboard:** Ctrl+Tab, Ctrl+1…9 and Ctrl+W keep working by tab order. Stacks do not change
  that order.

## Constraints

- **0% GPU at idle.**
  - Magnification and the card run on springs and stop when settled.
  - The island's glass is drawn into the cached still part, like the toolbar's capsules.
- **Drawn on the CPU canvas** like the rest of the chrome. The card is a `TopLayer` panel with
  glass, like the menus.
- **All text through i18n** (en_us and pt_br).
- **Light, dark, private and page-tinted toolbars;** 100–200% scale.
- **Unit tests** for the grouping, crowding and drop-slot logic, and for the session marks'
  round trip. Snapshots in both themes.

## Approaches considered

1. **Drops as a new `TabLayout`, in the existing tab row** *(picked)*. It keeps the address
   field and toolbar as they are, and reuses the row, its slide-in animation and its hit
   testing.
2. **Drops inside the toolbar, replacing the address field like Compact.** It loses the
   always-visible address field, and magnification has no vertical room in the toolbar.
3. **A vertical rail of drops at the window's side.** It costs page width, and it is the Arc
   look rather than Mako's Dock.

## Not in this version

- **Named or coloured stacks.**
- **Moving stacks between windows.**
- **Keyboard focus on drops:** Safari's tab bar has none either.
