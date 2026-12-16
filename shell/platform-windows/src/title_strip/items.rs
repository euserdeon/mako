//! What can be pressed in another app's title bar, through UI Automation: where each thing is
//! and its name, to light it up under the pointer, and pressing it in apps that take no mouse
//! messages. Runs on a thread of its own, as it waits for the app.

use shell_core::ScreenRect;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, ExpandCollapseState_Collapsed, IUIAutomation, IUIAutomation2,
    IUIAutomationCondition, IUIAutomationElement, IUIAutomationExpandCollapsePattern,
    IUIAutomationInvokePattern, IUIAutomationSelectionItemPattern, IUIAutomationTogglePattern,
    TreeScope_Descendants, UIA_BoundingRectanglePropertyId, UIA_ExpandCollapsePatternId,
    UIA_InvokePatternId, UIA_IsExpandCollapsePatternAvailablePropertyId,
    UIA_IsInvokePatternAvailablePropertyId, UIA_IsSelectionItemPatternAvailablePropertyId,
    UIA_IsTogglePatternAvailablePropertyId, UIA_NamePropertyId, UIA_PATTERN_ID,
    UIA_SelectionItemPatternId, UIA_TogglePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, IsWindowVisible};
use windows::core::{BOOL, Interface};

use crate::window_query::window_rect;

/// How long the app may take to answer.
const ANSWER_MS: u32 = 1500;

/// Something in the bar that can be pressed, from the bar's top left corner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Item {
    pub rect: ScreenRect,
    pub name: String,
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

/// What can be pressed, selected, opened or switched.
fn pressable(uia: &IUIAutomation) -> Option<IUIAutomationCondition> {
    let conditions: Vec<Option<IUIAutomationCondition>> = [
        UIA_IsInvokePatternAvailablePropertyId,
        UIA_IsSelectionItemPatternAvailablePropertyId,
        UIA_IsExpandCollapsePatternAvailablePropertyId,
        UIA_IsTogglePatternAvailablePropertyId,
    ]
    .into_iter()
    // SAFETY: Creates a condition.
    .map(|property| unsafe { uia.CreatePropertyCondition(property, &VARIANT::from(true)) }.ok())
    .collect();
    // SAFETY: The array is only read.
    unsafe { uia.CreateOrConditionFromNativeArray(&conditions) }.ok()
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
        let condition = pressable(uia)?;
        // SAFETY: COM calls on live interfaces; every one is bounded by the timeouts.
        unsafe {
            let cache = uia.CreateCacheRequest().ok()?;
            cache.AddProperty(UIA_BoundingRectanglePropertyId).ok()?;
            cache.AddProperty(UIA_NamePropertyId).ok()?;
            for window in windows_at(hwnd, bar) {
                let Ok(root) = uia.ElementFromHandle(window) else {
                    continue;
                };
                let Ok(all) = root.FindAllBuildCache(TreeScope_Descendants, &condition, &cache)
                else {
                    continue;
                };
                let found: Vec<_> = (0..all.Length().unwrap_or(0))
                    .filter_map(|n| {
                        let element = all.GetElement(n).ok()?;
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
                        (rect.x < bar.width && is_one_thing(rect, bar.height, scale))
                            .then_some((Item { rect, name }, element))
                    })
                    .collect();
                if !found.is_empty() {
                    return Some(found);
                }
            }
        }
        None
    };
    search().unwrap_or_default()
}

/// What is in `bar`, the part of the bar of `hwnd` that is moved.
pub(super) fn list(hwnd: HWND, bar: ScreenRect, scale: f32) -> Vec<Item> {
    let Some(_com) = Com::enter() else {
        return Vec::new();
    };
    automation()
        .map(|uia| {
            find(&uia, hwnd, bar, scale)
                .into_iter()
                .map(|(item, _)| item)
                .collect()
        })
        .unwrap_or_default()
}

/// Presses what is at a place of `bar`. `false` when nothing there can be pressed this way.
pub(super) fn press(hwnd: HWND, bar: ScreenRect, scale: f32, x: i32, y: i32) -> bool {
    let Some(_com) = Com::enter() else {
        return false;
    };
    let Some(uia) = automation() else {
        return false;
    };
    let found = find(&uia, hwnd, bar, scale);
    let size = |item: &Item| i64::from(item.rect.width) * i64::from(item.rect.height);
    let pressed = found
        .iter()
        .filter(|(item, _)| item.rect.contains(x, y))
        .min_by_key(|(item, _)| size(item));
    pressed.is_some_and(|(_, element)| act(element))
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
        }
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
}
