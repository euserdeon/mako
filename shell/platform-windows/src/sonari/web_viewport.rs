//! The viewport a page has in Responsive Design Mode: where it goes in the room there is, and the
//! screen the page is told it is on.

use std::cell::Cell;

use shell_core::sonari::responsive::Viewport;

use super::{Bounds, Web, devtools, read_tint};
use crate::sonari::responsive::fit;

/// What the page of a viewport was last told: its size, the pixels to one of its own, and how large
/// it is drawn.
type Told = ((i32, i32), u8, f32);

pub(super) struct Fitted {
    viewport: Viewport,
    told: Cell<Option<Told>>,
}

impl Web {
    /// The viewport page `id` is in, if it is in one.
    pub(in crate::sonari) fn viewport(&self, id: u64) -> Option<Viewport> {
        self.viewports.get(&id).map(|fitted| fitted.viewport)
    }

    /// Puts page `id` in `viewport`, or gives it all the room again.
    pub(in crate::sonari) fn set_viewport(&mut self, id: u64, viewport: Option<Viewport>) {
        match viewport {
            Some(viewport) => {
                let told = self.viewports.get(&id).and_then(|fitted| fitted.told.get());
                self.viewports.insert(id, Fitted { viewport, told: Cell::new(told) });
            }
            None if self.viewports.remove(&id).is_some() => self.free(id),
            None => return,
        }
        self.place();
    }

    /// Page `id` fills the display, or none does: it is in no viewport meanwhile.
    pub(in crate::sonari) fn fills_display(&mut self, id: Option<u64>) {
        if self.whole == id {
            return;
        }
        self.whole = id;
        if let Some((id, fitted)) = id.and_then(|id| Some((id, self.viewports.get(&id)?))) {
            fitted.told.set(None);
            self.free(id);
        }
        self.place();
    }

    /// The page in front, in a viewport: the room there is for it, in the window, and how it is.
    pub(in crate::sonari) fn front_viewport(&self) -> Option<(Bounds, Viewport)> {
        let id = self.front.filter(|id| self.whole != Some(*id))?;
        Some((self.split(id).0, self.viewport(id)?))
    }

    /// How many of the window's pixels go to one of those page `id` counts in.
    pub(in crate::sonari) fn dot(&self, id: u64) -> f32 {
        match self.viewports.get(&id).filter(|_| self.whole != Some(id)) {
            Some(fitted) => fit(self.split(id).0, &fitted.viewport, self.scale).1 * self.scale / f32::from(fitted.viewport.ratio),
            None => 1.0,
        }
    }

    pub(in crate::sonari) fn front_dot(&self) -> f32 {
        self.front.map_or(1.0, |id| self.dot(id))
    }

    /// Where page `id` goes in `room`.
    pub(super) fn fitted(&self, id: u64, room: Bounds) -> Bounds {
        match self.viewports.get(&id).filter(|_| self.whole != Some(id)) {
            Some(fitted) => fit(room, &fitted.viewport, self.scale).0,
            None => room,
        }
    }

    /// Tells page `id` of the screen its viewport has, when that is news to it.
    pub(super) fn tell_viewport(&self, id: u64) {
        let Some((fitted, view)) = self.viewports.get(&id).filter(|_| self.whole != Some(id)).zip(self.view(id)) else {
            return;
        };
        let zoom = fit(self.split(id).0, &fitted.viewport, self.scale).1;
        let news = (fitted.viewport.size(), fitted.viewport.ratio, zoom);
        if fitted.told.replace(Some(news)) == Some(news) {
            return;
        }
        let ((width, height), ratio, zoom) = news;
        let screen = serde_json::json!({"width": width, "height": height, "deviceScaleFactor": ratio, "scale": zoom, "mobile": false});
        devtools(view, "Emulation.setDeviceMetricsOverride", &screen.to_string(), self.looks_again(id));
    }

    /// A new page stands for tab `id`: it has not heard of its viewport.
    pub(super) fn forget_told(&self, id: u64) {
        if let Some(fitted) = self.viewports.get(&id) {
            fitted.told.set(None);
        }
    }

    /// Page `id` is on the screen it really is on.
    fn free(&self, id: u64) {
        if let Some(view) = self.view(id) {
            devtools(view, "Emulation.clearDeviceMetricsOverride", "{}", self.looks_again(id));
        }
    }

    /// What reads the colour of page `id` again: a page may have another at another size, and the
    /// toolbar would keep the one from before.
    fn looks_again(&self, id: u64) -> impl FnOnce() + 'static + use<> {
        let (view, tell) = (self.view(id).cloned(), self.teller_of(id));
        move || {
            if let Some(view) = view {
                read_tint(&view, tell, id, false);
            }
        }
    }
}
