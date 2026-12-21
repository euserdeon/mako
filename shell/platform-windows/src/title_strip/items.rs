//! What can be pressed in another app's title bar, through UI Automation: where each thing is
//! and its name, to light it up under the pointer, and pressing it in apps that take no mouse
//! messages. Runs on a thread of its own, as it waits for the app.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use shell_core::ScreenRect;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, ExpandCollapseState_Collapsed, IUIAutomation, IUIAutomation2, IUIAutomationCacheRequest,
    IUIAutomationElement, IUIAutomationExpandCollapsePattern,
    IUIAutomationInvokePattern, IUIAutomationSelectionItemPattern, IUIAutomationTogglePattern,
    IUIAutomationTreeWalker,
    TreeScope_Children, UIA_BoundingRectanglePropertyId, UIA_ExpandCollapsePatternId,
    UIA_InvokePatternId, UIA_IsControlElementPropertyId, UIA_IsOffscreenPropertyId,
    UIA_IsExpandCollapsePatternAvailablePropertyId,
    UIA_IsInvokePatternAvailablePropertyId, UIA_IsSelectionItemPatternAvailablePropertyId,
    UIA_IsTogglePatternAvailablePropertyId, UIA_NamePropertyId, UIA_PATTERN_ID,
    UIA_ScrollVerticallyScrollablePropertyId, UIA_SelectionItemPatternId, UIA_TogglePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, IsWindowVisible};
use windows::core::{BOOL, Interface};

use crate::window_query::window_rect;

/// How long the app may take to answer.
const ANSWER_MS: u32 = 1500;
/// How long what was found is taken for what is there, without asking for all of it again.
const KNOWN_FOR: Duration = Duration::from_secs(20);

/// Something in the bar that can be pressed, from the bar's top left corner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Item {
    pub rect: ScreenRect,
    pub name: String,
    /// One of several to choose between, as tabs are.
    pub tab: bool,
}

/// What a drag of something in the bar is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Dragged {
    /// The window: the only tab there is, or the bar.
    Window,
    /// A tab among others, for the app to move: where it is in the bar, if that is known.
    Tab(Option<ScreenRect>),
    /// A button: it only misses its press.
    Nothing,
}

/// What is dragged from a place of the bar. `tabs` is how many there were when last counted.
pub(super) fn dragged(items: Option<&[Item]>, tabs: usize, x: i32, y: i32) -> Dragged {
    let Some(items) = items else {
        return if tabs > 1 { Dragged::Tab(None) } else { Dragged::Window };
    };
    match item_at(items, x, y) {
        None => Dragged::Window,
        Some(item) if !item.tab => Dragged::Nothing,
        Some(_) if count_tabs(items) < 2 => Dragged::Window,
        Some(item) => Dragged::Tab(Some(item.rect)),
    }
}

pub(super) fn count_tabs(items: &[Item]) -> usize {
    items.iter().filter(|item| item.tab).count()
}

/// Where to take hold of a tab, for an app to drag it: as near as can be to `x`, where the pointer
/// is, past what is `covered` at the left end and clear of the cross that closes it.
pub(super) fn hold_of(tab: ScreenRect, covered: i32, x: i32, scale: f32) -> Option<i32> {
    let px = |dip: f32| (dip * scale).round() as i32;
    let (from, to) = ((tab.x + px(8.0)).max(covered + px(4.0)), tab.right() - px(40.0));
    (from <= to).then(|| x.clamp(from, to))
}

/// The smallest of `items` at a place of the bar.
pub(super) fn item_at(items: &[Item], x: i32, y: i32) -> Option<&Item> {
    items
        .iter()
        .filter(|item| item.rect.contains(x, y))
        .min_by_key(|item| i64::from(item.rect.width) * i64::from(item.rect.height))
}

/// Whether something this big can be one thing of a bar `height` tall, rather than what holds
/// all of them.
fn is_one_thing(rect: ScreenRect, height: i32, scale: f32) -> bool {
    let px = |dip: f32| (dip * scale).round() as i32;
    rect.width >= px(8.0)
        && rect.width <= px(340.0)
        && rect.height <= height + px(14.0)
        && rect.y <= height - px(8.0)
        && rect.bottom() >= px(6.0)
}

struct Com;

impl Com {
    fn enter() -> Option<Self> {
        // SAFETY: Paired with `CoUninitialize` when dropped, on this thread.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .is_ok()
            .then_some(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: See `enter`.
        unsafe { CoUninitialize() };
    }
}

fn automation() -> Option<IUIAutomation> {
    // SAFETY: Creates the system's automation client; the timeouts bound every call after.
    unsafe {
        let uia: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
        if let Ok(uia) = uia.cast::<IUIAutomation2>() {
            let _ = uia.SetConnectionTimeout(ANSWER_MS);
            let _ = uia.SetTransactionTimeout(ANSWER_MS);
        }
        Some(uia)
    }
}

/// Whether something inside of `area`, which scrolls, is of the page and not of the bar: a list
/// goes on under the bar as it scrolls, and the app does not show it there. An area as wide as the
/// window may have the bar in it as well, and tells nothing.
fn is_of_the_page(area: ScreenRect, bar: ScreenRect, window: i32, scale: f32) -> bool {
    area.bottom() > bar.height + (14.0 * scale).round() as i32
        && area.width < window - (4.0 * scale).round() as i32
}

/// Whether something in the window scrolls with a part of it that goes on below the bar.
///
/// # Safety
///
/// Calls on live interfaces, bounded by their timeouts.
unsafe fn scrolls(
    walker: &IUIAutomationTreeWalker,
    cache: &IUIAutomationCacheRequest,
    element: &IUIAutomationElement,
    of_the_page: impl Fn(ScreenRect) -> bool,
) -> bool {
    let mut inner = element.clone();
    for _ in 0..24 {
        // SAFETY: As the caller says.
        let Ok(outer) = (unsafe { walker.GetParentElementBuildCache(&inner, cache) }) else {
            return false;
        };
        // SAFETY: As above.
        let (moves, at) = unsafe {
            (
                outer.GetCachedPropertyValue(UIA_ScrollVerticallyScrollablePropertyId),
                outer.CachedBoundingRectangle(),
            )
        };
        let moves = moves.is_ok_and(|value| bool::try_from(&value).unwrap_or(false));
        if moves
            && let Ok(at) = at
            && of_the_page(ScreenRect::new(
                at.left,
                at.top,
                at.right - at.left,
                at.bottom - at.top,
            ))
        {
            return true;
        }
        inner = outer;
    }
    false
}

/// Whether two places have any of it in common.
fn overlap(a: ScreenRect, b: ScreenRect) -> bool {
    a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
}

/// How many parts of a window are looked through at most for what is in its bar.
const MOST_LOOKED_AT: usize = 3000;

/// What the parts of a window are asked for as they are gone through.
fn walk_cache(uia: &IUIAutomation) -> Option<IUIAutomationCacheRequest> {
    // SAFETY: COM calls on a live interface.
    unsafe {
        let cache = uia.CreateCacheRequest().ok()?;
        for property in [
            UIA_BoundingRectanglePropertyId,
            UIA_NamePropertyId,
            UIA_IsOffscreenPropertyId,
            UIA_IsControlElementPropertyId,
            UIA_IsInvokePatternAvailablePropertyId,
            UIA_IsSelectionItemPatternAvailablePropertyId,
            UIA_IsExpandCollapsePatternAvailablePropertyId,
            UIA_IsTogglePatternAvailablePropertyId,
            UIA_ScrollVerticallyScrollablePropertyId,
        ] {
            cache.AddProperty(property).ok()?;
        }
        // What scrolls may be there for layout alone, which the usual view leaves out.
        cache.SetTreeFilter(&uia.RawViewCondition().ok()?).ok()?;
        Some(cache)
    }
}

/// Whether something of a window at `at` may hold what is in `bar`: what reaches its rows. Not only
/// what reaches its columns: what holds the bar of a window may say it starts after the icon in it.
/// One that says it is nowhere may hold anything.
fn may_hold(at: RECT, bar: ScreenRect) -> bool {
    let nowhere = at.right <= at.left || at.bottom <= at.top;
    nowhere || (at.top < bar.bottom() && at.bottom > bar.y)
}

/// Whether an element the cache has is one thing that can be pressed, selected, opened or switched.
///
/// # Safety
///
/// Reads what the cache holds of a live element.
unsafe fn is_pressable(element: &IUIAutomationElement) -> bool {
    let has = |property| {
        // SAFETY: As the caller says.
        unsafe { element.GetCachedPropertyValue(property) }
            .is_ok_and(|value| bool::try_from(&value).unwrap_or(false))
    };
    has(UIA_IsControlElementPropertyId)
        && [
            UIA_IsInvokePatternAvailablePropertyId,
            UIA_IsSelectionItemPatternAvailablePropertyId,
            UIA_IsExpandCollapsePatternAvailablePropertyId,
            UIA_IsTogglePatternAvailablePropertyId,
        ]
        .into_iter()
        .any(has)
}

/// What can be pressed in `bar` under `root`, and where the parts that scroll are. Only what may
/// hold some of the bar is gone into: a browser has all of its page in its window, many times what
/// is in its bar, and the app answers for each bit of it with nothing else done meanwhile. Asked
/// for all of it, one was held up for seconds.
///
/// # Safety
///
/// COM calls on live interfaces, bounded by their timeouts.
unsafe fn in_bar(
    uia: &IUIAutomation,
    root: IUIAutomationElement,
    bar: ScreenRect,
    cache: &IUIAutomationCacheRequest,
) -> (Vec<IUIAutomationElement>, Vec<RECT>) {
    let (mut pressable, mut parts) = (Vec::new(), Vec::new());
    // SAFETY: As the caller says.
    let Ok(all) = (unsafe { uia.CreateTrueCondition() }) else {
        return (pressable, parts);
    };
    let (mut left, mut looked) = (vec![root], 0);
    while let Some(element) = left.pop() {
        looked += 1;
        if looked > MOST_LOOKED_AT {
            break;
        }
        // SAFETY: As the caller says.
        let Ok(inside) = (unsafe { element.FindAllBuildCache(TreeScope_Children, &all, cache) })
        else {
            continue;
        };
        // SAFETY: As above.
        for n in 0..unsafe { inside.Length() }.unwrap_or(0) {
            // SAFETY: As above.
            let Ok(part) = (unsafe { inside.GetElement(n) }) else {
                continue;
            };
            // SAFETY: As above.
            let Ok(at) = (unsafe { part.CachedBoundingRectangle() }) else {
                continue;
            };
            if !may_hold(at, bar) {
                continue;
            }
            let scrolling = UIA_ScrollVerticallyScrollablePropertyId;
            // SAFETY: As above.
            let scrolls = unsafe { part.GetCachedPropertyValue(scrolling) }
                .is_ok_and(|value| bool::try_from(&value).unwrap_or(false));
            if scrolls {
                parts.push(at);
            }
            // SAFETY: As above.
            if unsafe { is_pressable(&part) } {
                pressable.push(part.clone());
            }
            left.push(part);
        }
    }
    (pressable, parts)
}

/// The windows inside `hwnd` that reach `area`, the smallest first, then itself.
fn windows_at(hwnd: HWND, area: ScreenRect) -> Vec<HWND> {
    unsafe extern "system" fn add(child: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the vector below, alive for the whole enumeration.
        unsafe {
            if IsWindowVisible(child).as_bool() {
                (*(found.0 as *mut Vec<HWND>)).push(child);
            }
        }
        true.into()
    }
    let mut found: Vec<HWND> = Vec::new();
    // SAFETY: See `add`.
    let _ = unsafe { EnumChildWindows(Some(hwnd), Some(add), LPARAM(&raw mut found as isize)) };
    let mut reaching: Vec<(i64, HWND)> = found
        .into_iter()
        .filter_map(|child| {
            let rect = window_rect(child)?;
            let reaches = rect.x < area.right()
                && rect.right() > area.x
                && rect.y < area.bottom()
                && rect.bottom() > area.y;
            reaches.then(|| (i64::from(rect.width) * i64::from(rect.height), child))
        })
        .collect();
    reaching.sort_by_key(|(size, _)| *size);
    reaching.truncate(2);
    reaching
        .into_iter()
        .map(|(_, child)| child)
        .chain([hwnd])
        .collect()
}

/// Everything pressable in `bar`, a rectangle of the screen, with its element.
fn find(
    uia: &IUIAutomation,
    hwnd: HWND,
    bar: ScreenRect,
    scale: f32,
) -> Vec<(Item, IUIAutomationElement)> {
    let search = || -> Option<Vec<(Item, IUIAutomationElement)>> {
        let cache = walk_cache(uia)?;
        // SAFETY: COM calls on live interfaces; every one is bounded by the timeouts.
        unsafe {
            let around = uia.CreateCacheRequest().ok()?;
            around.AddProperty(UIA_BoundingRectanglePropertyId).ok()?;
            around.AddProperty(UIA_ScrollVerticallyScrollablePropertyId).ok()?;
            let walker = uia.RawViewWalker().ok()?;
            around.SetTreeFilter(&uia.RawViewCondition().ok()?).ok()?;
            let wide = window_rect(hwnd)?.width;
            let of_the_page = |area: ScreenRect| {
                let area = ScreenRect::new(area.x - bar.x, area.y - bar.y, area.width, area.height);
                is_of_the_page(area, bar, wide, scale)
            };
            for window in windows_at(hwnd, bar) {
                let Ok(root) = uia.ElementFromHandleBuildCache(window, &cache) else {
                    continue;
                };
                let (all, parts) = in_bar(uia, root, bar, &cache);
                let mut found: Vec<_> = all
                    .into_iter()
                    .filter_map(|element| {
                        let at = element.CachedBoundingRectangle().ok()?;
                        let rect = ScreenRect::new(
                            at.left - bar.x,
                            at.top - bar.y,
                            at.right - at.left,
                            at.bottom - at.top,
                        );
                        let name = element
                            .CachedName()
                            .map(|n| String::from_utf16_lossy(&n))
                            .unwrap_or_default();
                        let has = |property| {
                            element
                                .GetCachedPropertyValue(property)
                                .is_ok_and(|value| bool::try_from(&value).unwrap_or(false))
                        };
                        let tab = has(UIA_IsSelectionItemPatternAvailablePropertyId);
                        (rect.x < bar.width && is_one_thing(rect, bar.height, scale))
                            .then_some((Item { rect, name, tab }, element))
                    })
                    .collect();
                // Scrolled out of sight, it still has a place, and that may be in the bar. An app
                // that says so of all it has does not know.
                let seen = |element: &IUIAutomationElement| {
                    !element.CachedIsOffscreen().is_ok_and(|hidden| hidden.as_bool())
                };
                if found.iter().any(|(_, element)| seen(element)) {
                    found.retain(|(_, element)| seen(element));
                }
                // Asked of the app at once, and one by one only for what lies over such a part.
                let parts: Vec<ScreenRect> = parts
                    .into_iter()
                    .map(|at| {
                        let (w, h) = (at.right - at.left, at.bottom - at.top);
                        ScreenRect::new(at.left - bar.x, at.top - bar.y, w, h)
                    })
                    .collect();
                found.retain(|(item, element)| {
                    !parts.iter().any(|part| overlap(*part, item.rect))
                        || !scrolls(&walker, &around, element, of_the_page)
                });
                if !found.is_empty() {
                    return Some(found);
                }
            }
        }
        None
    };
    search().unwrap_or_default()
}

/// What was found in the bar of a window, and when.
struct Found {
    hwnd: isize,
    bar: ScreenRect,
    at: Instant,
    items: Vec<(Item, IUIAutomationElement)>,
}

impl Found {
    /// The smallest thing at a place of the bar, if it is still where it was found.
    fn at(&self, x: i32, y: i32) -> Option<&IUIAutomationElement> {
        let (item, element) = self
            .items
            .iter()
            .filter(|(item, _)| item.rect.contains(x, y))
            .min_by_key(|(item, _)| i64::from(item.rect.width) * i64::from(item.rect.height))?;
        // SAFETY: A COM call on a live element.
        let now = unsafe { element.CurrentBoundingRectangle() }.ok()?;
        let same = (now.left - self.bar.x - item.rect.x).abs() <= 2
            && (now.right - self.bar.x - item.rect.right()).abs() <= 2
            && (now.top - self.bar.y - item.rect.y).abs() <= 2;
        same.then_some(element)
    }
}

/// Something to find out about the bar of an app, or to do in it.
pub(super) enum Ask {
    /// Lists what is in `bar`, the part of the bar of a window that is moved.
    List(isize, ScreenRect, f32),
    /// Presses what is at a place of it.
    Press(isize, ScreenRect, f32, i32, i32),
}

/// Tells what came of it: what is there, or whether something was pressed.
pub(super) enum Answer {
    Listed(isize, Vec<Item>),
    Pressed(isize, bool),
}

/// The thread that asks apps through UI Automation, for all of them. Finding things takes an app a
/// third of a second: what was found as the pointer came is at hand when it presses.
pub(super) fn start(answer: impl Fn(Answer) + Send + 'static) -> Sender<Ask> {
    let (tx, rx) = channel();
    let _ = std::thread::Builder::new()
        .name("mako-title-items".into())
        .spawn(move || serve(&rx, &answer));
    tx
}

fn serve(asked: &Receiver<Ask>, answer: &impl Fn(Answer)) {
    let Some(_com) = Com::enter() else {
        return;
    };
    let mut uia: Option<IUIAutomation> = None;
    let mut last: Option<Found> = None;
    for ask in asked {
        if uia.is_none() {
            uia = automation();
        }
        let look = |hwnd: isize, bar: ScreenRect, scale: f32| Found {
            hwnd,
            bar,
            at: Instant::now(),
            items: uia
                .as_ref()
                .map(|uia| find(uia, HWND(hwnd as *mut _), bar, scale))
                .unwrap_or_default(),
        };
        match ask {
            Ask::List(hwnd, bar, scale) => {
                let found = look(hwnd, bar, scale);
                let items = found.items.iter().map(|(item, _)| item.clone()).collect();
                last = Some(found);
                answer(Answer::Listed(hwnd, items));
            }
            Ask::Press(hwnd, bar, scale, x, y) => {
                let known = last
                    .as_ref()
                    .filter(|found| found.hwnd == hwnd && found.bar == bar)
                    .filter(|found| found.at.elapsed() < KNOWN_FOR)
                    .and_then(|found| found.at(x, y))
                    .is_some_and(act);
                let done = known || {
                    let found = look(hwnd, bar, scale);
                    let done = found.at(x, y).is_some_and(act);
                    last = Some(found);
                    done
                };
                answer(Answer::Pressed(hwnd, done));
            }
        }
    }
}

fn act(element: &IUIAutomationElement) -> bool {
    fn pattern<T: Interface>(element: &IUIAutomationElement, id: UIA_PATTERN_ID) -> Option<T> {
        // SAFETY: A COM call on a live element.
        unsafe { element.GetCurrentPatternAs::<T>(id) }.ok()
    }
    // SAFETY: COM calls on live patterns.
    unsafe {
        if let Some(tab) =
            pattern::<IUIAutomationSelectionItemPattern>(element, UIA_SelectionItemPatternId)
        {
            return tab.Select().is_ok();
        }
        if let Some(button) = pattern::<IUIAutomationInvokePattern>(element, UIA_InvokePatternId) {
            return button.Invoke().is_ok();
        }
        if let Some(switch) = pattern::<IUIAutomationTogglePattern>(element, UIA_TogglePatternId) {
            return switch.Toggle().is_ok();
        }
        if let Some(menu) =
            pattern::<IUIAutomationExpandCollapsePattern>(element, UIA_ExpandCollapsePatternId)
        {
            return match menu.CurrentExpandCollapseState() {
                Ok(state) if state == ExpandCollapseState_Collapsed => menu.Expand(),
                _ => menu.Collapse(),
            }
            .is_ok();
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(x: i32, width: i32, name: &str) -> Item {
        Item {
            rect: ScreenRect::new(x, 4, width, 30),
            name: name.to_string(),
            tab: name == "tab",
        }
    }

    #[test]
    fn only_what_reaches_the_rows_of_the_bar_is_gone_into() {
        let bar = ScreenRect::new(100, 50, 600, 40);
        let rect = |left, top, right, bottom| RECT { left, top, right, bottom };
        // The page of a browser, under its bar: all of it is left out at once.
        assert!(!may_hold(rect(100, 130, 900, 1000), bar));
        assert!(!may_hold(rect(100, 0, 900, 50), bar), "what ends where the bar starts");
        assert!(may_hold(rect(100, 50, 900, 1000), bar), "the window, which holds the bar");
        // What holds the bar of a window may say it starts right of its icon.
        assert!(may_hold(rect(800, 52, 900, 80), bar));
        assert!(may_hold(rect(0, 0, 0, 0), bar), "one that says it is nowhere");
    }

    #[test]
    fn the_only_tab_drags_the_window_and_one_of_several_is_the_apps() {
        let one = [item(0, 240, "tab"), item(210, 24, "close"), item(240, 30, "new")];
        assert_eq!(dragged(Some(&one), 1, 100, 18), Dragged::Window);
        assert_eq!(dragged(Some(&one), 1, 600, 18), Dragged::Window, "the bar");
        assert_eq!(dragged(Some(&one), 1, 215, 18), Dragged::Nothing);
        assert_eq!(dragged(Some(&one), 1, 250, 18), Dragged::Nothing);
        let two = [item(0, 240, "tab"), item(240, 240, "tab")];
        assert_eq!(dragged(Some(&two), 2, 300, 18), Dragged::Tab(Some(two[1].rect)));
        // Not looked at since the last change.
        assert_eq!(dragged(None, 2, 300, 18), Dragged::Tab(None));
        assert_eq!(dragged(None, 1, 300, 18), Dragged::Window);
        assert_eq!(dragged(None, 0, 300, 18), Dragged::Window);
    }

    #[test]
    fn a_tab_is_taken_hold_of_where_the_pointer_is() {
        let tab = ScreenRect::new(8, 8, 240, 32);
        assert_eq!(hold_of(tab, 70, 150, 1.0), Some(150));
        assert_eq!(hold_of(tab, 70, 72, 1.0), Some(74), "past the lights");
        assert_eq!(hold_of(tab, 70, 300, 1.0), Some(208), "clear of its cross");
        assert_eq!(hold_of(ScreenRect::new(8, 8, 60, 32), 70, 40, 1.0), None);
    }

    #[test]
    fn a_close_button_wins_over_the_tab_it_is_in() {
        let items = [
            item(0, 240, "tab"),
            item(210, 24, "close"),
            item(240, 30, "new"),
        ];
        let at = |x| item_at(&items, x, 18).map(|item| item.name.as_str());
        assert_eq!(at(100), Some("tab"));
        assert_eq!(at(215), Some("close"));
        assert_eq!(at(250), Some("new"));
        assert_eq!(at(400), None);
    }

    #[test]
    fn what_holds_the_tabs_is_not_one_of_them() {
        let one = |width, height, y| is_one_thing(ScreenRect::new(0, y, width, height), 40, 1.0);
        assert!(one(240, 32, 8));
        assert!(!one(900, 40, 0), "the row of tabs");
        assert!(!one(300, 600, 0), "a whole page");
        assert!(!one(120, 30, 44), "what is under the bar");
    }

    /// The list at the side of the Claude app goes on under the bar as it scrolls.
    #[test]
    fn what_scrolls_under_the_bar_is_not_in_it() {
        let bar = ScreenRect::new(0, 0, 200, 44);
        let page = |x, y, width, height| {
            is_of_the_page(ScreenRect::new(x, y, width, height), bar, 1000, 1.0)
        };
        // One that shows a pixel below the bar is asked about, one that ends with it is not.
        let list = ScreenRect::new(0, 48, 260, 700);
        assert!(overlap(list, ScreenRect::new(230, 26, 24, 23)));
        assert!(!overlap(list, ScreenRect::new(230, 8, 24, 40)));
        assert!(page(0, 44, 260, 700), "it starts where the bar ends");
        assert!(page(0, 0, 260, 744), "the bar lies over it");
        assert!(!page(40, 0, 600, 44), "a row of tabs that scrolls");
        assert!(!page(0, 0, 1000, 744), "all of the window, bar and all");
    }
}
