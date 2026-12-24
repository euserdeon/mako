//! Pages ready made, to start from.

use super::{ClockFace, Kind, Material, Place, StartBoard, Widget, WidgetId, WidgetKind, WidgetLook};
use crate::calendar::date::Date;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Template {
    /// The Start Page as Sonari lays it out by itself.
    Classic,
    /// The time and the search field.
    Minimal,
    /// What there is to do.
    Focus,
    /// A bit of everything.
    Dashboard,
    /// Pages to read and to come back to.
    Reader,
}

impl Template {
    pub const ALL: [Self; 5] = [Self::Classic, Self::Minimal, Self::Focus, Self::Dashboard, Self::Reader];

    /// Its page, with widgets numbered from `next`.
    pub fn page(self, next: WidgetId, today: Date) -> StartBoard {
        let mut widgets: Vec<Widget> = Vec::new();
        let mut put = |kind: WidgetKind, x: i32, y: i32, w: i32, h: i32| {
            widgets.push(Widget::new(next + widgets.len() as u64, kind, Place::new(x, y, w, h)));
        };
        let of = |kind: Kind| WidgetKind::new(kind, today);
        match self {
            Self::Classic => {
                put(of(Kind::Search), -300, 56, 600, 46);
                put(of(Kind::Monitor), -398, 128, 796, 80);
                put(of(Kind::Favorites), -398, 230, 796, 168);
                put(of(Kind::Frequent), -398, 414, 796, 266);
                put(of(Kind::Closed), -398, 696, 796, 200);
            }
            Self::Minimal => {
                put(WidgetKind::Clock { face: ClockFace::Digital, seconds: false }, -262, 150, 524, 150);
                put(of(Kind::Search), -300, 324, 600, 50);
                put(of(Kind::Favorites), -300, 398, 600, 168);
            }
            Self::Focus => {
                put(of(Kind::Search), -262, 56, 524, 46);
                put(of(Kind::Timer), -262, 126, 254, 254);
                put(of(Kind::Todos), 8, 126, 254, 344);
                put(of(Kind::Note), -262, 396, 254, 254);
                put(of(Kind::Date), 8, 486, 254, 164);
            }
            Self::Dashboard => {
                put(of(Kind::Search), -300, 40, 600, 46);
                put(WidgetKind::Clock { face: ClockFace::Hands, seconds: false }, -524, 110, 164, 164);
                put(of(Kind::Date), -524, 290, 164, 164);
                put(of(Kind::Calendar), -344, 110, 344, 344);
                put(of(Kind::Favorites), 16, 110, 508, 168);
                put(of(Kind::Todos), 16, 294, 246, 160);
                put(of(Kind::Media), 278, 294, 246, 160);
                put(of(Kind::Frequent), -524, 470, 688, 266);
                put(of(Kind::Computer), 180, 470, 344, 125);
                put(of(Kind::Note), 180, 611, 344, 125);
            }
            Self::Reader => {
                put(of(Kind::Search), -300, 56, 600, 46);
                put(of(Kind::Reading), -398, 126, 390, 420);
                put(of(Kind::Closed), 8, 126, 390, 202);
                put(of(Kind::Tabs), 8, 344, 390, 202);
                put(of(Kind::Favorites), -398, 562, 796, 168);
            }
        }
        for widget in &mut widgets {
            let kind = widget.kind.kind();
            widget.grows = match self {
                Self::Classic => kind.grows(),
                Self::Reader => kind == Kind::Favorites,
                _ => false,
            };
            if self == Self::Minimal && kind != Kind::Search {
                widget.look = WidgetLook { material: Some(Material::Bare), ..WidgetLook::default() };
                widget.title = false;
            }
        }
        StartBoard { widgets, ..StartBoard::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sonari::start::layout::{Bounds, fit};

    #[test]
    fn every_page_has_its_widgets_apart_and_large_enough() {
        for template in Template::ALL {
            let page = template.page(10, Date::new(2026, 12, 22));
            let places: Vec<Place> = page.widgets.iter().map(|w| w.place).collect();
            assert_eq!(fit(&places, Bounds::of(1200, 24)), places, "{template:?}");
            for widget in &page.widgets {
                let (kind, place) = (widget.kind.kind(), widget.place);
                let (least, most) = (kind.least(), kind.most());
                assert!(place.w >= least.0 && place.h >= least.1 && place.w <= most.0 && place.h <= most.1, "{template:?} {kind:?} {place:?}");
            }
            assert_eq!(page.widgets.iter().map(|w| w.id).collect::<Vec<_>>(), (10..10 + page.widgets.len() as u64).collect::<Vec<_>>());
        }
    }
}
