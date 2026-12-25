//! What a website was set to apart from the rest, as the lists of Sonari's settings tell it: the
//! kinds of setting a site can have of its own, which of them it has, and the site a typed address
//! names.

use std::collections::HashMap;

use super::library::Visit;
use super::settings::{PermissionKind, SiteSettings, site_key};

/// A kind of setting a site can have of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topic {
    Zoom,
    Reader,
    /// Its light pages are darkened.
    Darken,
    AutoPlay,
    PopUps,
    /// The profile its links open in.
    Profile,
    /// It may load ads and trackers.
    Trackers,
    /// Its pages are never translated.
    Translation,
    /// The apps it opens without asking.
    Apps,
    Permission(PermissionKind),
}

impl Topic {
    pub const ALL: [Self; 21] = [
        Self::Reader,
        Self::Trackers,
        Self::AutoPlay,
        Self::Zoom,
        Self::Darken,
        Self::Translation,
        Self::Permission(PermissionKind::Camera),
        Self::Permission(PermissionKind::Microphone),
        Self::Permission(PermissionKind::Screen),
        Self::Permission(PermissionKind::Location),
        Self::Permission(PermissionKind::Downloads),
        Self::Permission(PermissionKind::Notifications),
        Self::PopUps,
        Self::Profile,
        Self::Apps,
        Self::Permission(PermissionKind::Sensors),
        Self::Permission(PermissionKind::FileEditing),
        Self::Permission(PermissionKind::Clipboard),
        Self::Permission(PermissionKind::LocalFonts),
        Self::Permission(PermissionKind::Midi),
        Self::Permission(PermissionKind::WindowManagement),
    ];

    /// Its part of the address: `mako://settings/content/camera`, with Chrome's names where it has
    /// one, in lower case.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Zoom => "zoomlevels",
            Self::Reader => "reader",
            Self::Darken => "darkmode",
            Self::AutoPlay => "autoplay",
            Self::PopUps => "popups",
            Self::Trackers => "trackers",
            Self::Translation => "translation",
            Self::Profile => "openinprofile",
            Self::Apps => "handlers",
            Self::Permission(kind) => match kind {
                PermissionKind::Camera => "camera",
                PermissionKind::Microphone => "microphone",
                PermissionKind::Location => "location",
                PermissionKind::Notifications => "notifications",
                PermissionKind::Sensors => "sensors",
                PermissionKind::Downloads => "automaticdownloads",
                PermissionKind::FileEditing => "filesystem",
                PermissionKind::Clipboard => "clipboard",
                PermissionKind::LocalFonts => "localfonts",
                PermissionKind::Midi => "mididevices",
                PermissionKind::WindowManagement => "windowmanagement",
                PermissionKind::Screen => "screencapture",
            },
        }
    }

    pub fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|topic| topic.slug().eq_ignore_ascii_case(slug))
    }
}

impl SiteSettings {
    /// Whether the site has a setting of its own of this kind.
    pub fn has(&self, topic: Topic) -> bool {
        match topic {
            Topic::Zoom => self.zoom.is_some(),
            Topic::Reader => self.reader.is_some(),
            Topic::Darken => self.darken.is_some(),
            Topic::AutoPlay => self.auto_play.is_some(),
            Topic::PopUps => self.pop_ups.is_some(),
            Topic::Trackers => self.allow_trackers,
            Topic::Translation => self.keep_language,
            Topic::Profile => self.opens_in.is_some(),
            Topic::Apps => !self.apps.is_empty(),
            Topic::Permission(kind) => self.permission(kind).is_some(),
        }
    }

    /// Goes back to what every other site has, in this one kind.
    pub fn forget(&mut self, topic: Topic) {
        match topic {
            Topic::Zoom => self.zoom = None,
            Topic::Reader => self.reader = None,
            Topic::Darken => self.darken = None,
            Topic::AutoPlay => self.auto_play = None,
            Topic::PopUps => self.pop_ups = None,
            Topic::Trackers => self.allow_trackers = false,
            Topic::Translation => self.keep_language = false,
            Topic::Profile => self.opens_in = None,
            Topic::Apps => self.apps.clear(),
            Topic::Permission(kind) => self.set_permission(kind, None),
        }
    }

    /// Every kind the site has a setting of its own of, in the order Settings lists them.
    pub fn own(&self) -> Vec<Topic> {
        Topic::ALL.into_iter().filter(|&topic| self.has(topic)).collect()
    }
}

/// The site an address typed by hand names, as settings are kept by it: `example.com`,
/// `https://www.example.com/page` and `localhost:8080` all do. None for what is no address of a
/// site.
pub fn typed_site(typed: &str) -> Option<String> {
    let typed = typed.trim();
    if typed.is_empty() || typed.contains(char::is_whitespace) {
        return None;
    }
    let lower = typed.to_ascii_lowercase();
    let site = if lower.starts_with("http://") || lower.starts_with("https://") {
        site_key(&lower)?
    } else if lower.contains("://") {
        return None;
    } else {
        site_key(&format!("https://{lower}"))?
    };
    let (host, port) = match site.rsplit_once(':') {
        // An IPv6 address has colons of its own, inside brackets.
        Some((host, port)) if !port.ends_with(']') => (host, Some(port)),
        _ => (site.as_str(), None),
    };
    if port.is_some_and(|port| port.is_empty() || port.parse::<u16>().is_err()) {
        return None;
    }
    let bracketed = host.starts_with('[') && host.ends_with(']') && host.len() > 2;
    let named = host == "localhost" || host.contains('.');
    let whole = !host.split('.').any(str::is_empty) && host.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_'));
    (bracketed || (named && whole)).then_some(site)
}

/// How many times each site was visited and when it last was, by the history kept.
pub fn visits_by_site(history: &[Visit]) -> HashMap<String, (u32, i64)> {
    let mut visits = HashMap::new();
    for visit in history {
        if let Some(site) = site_key(&visit.url) {
            let (count, last): &mut (u32, i64) = visits.entry(site).or_default();
            *count = count.saturating_add(visit.count.max(1));
            *last = visit.last.max(*last);
        }
    }
    visits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sonari::settings::{AutoPlay, Permission, PopUps, SonariSettings};

    /// A site with every kind of setting there is.
    fn full() -> SiteSettings {
        let mut site = SiteSettings {
            zoom: Some(1.5),
            reader: Some(true),
            darken: Some(true),
            auto_play: Some(AutoPlay::AllowAll),
            pop_ups: Some(PopUps::Allow),
            allow_trackers: true,
            keep_language: true,
            apps: vec!["mailto".into()],
            opens_in: Some("p1".into()),
            ..SiteSettings::default()
        };
        for kind in PermissionKind::ALL {
            site.set_permission(kind, Some(Permission::Allow));
        }
        site
    }

    /// A kind of setting the lists did not know of would leave a site there with no reason said.
    #[test]
    fn every_setting_a_site_can_have_is_told_and_can_be_taken_back_alone() {
        assert!(SiteSettings::default().own().is_empty());
        let mut site = full();
        assert_eq!(site.own(), Topic::ALL);
        for (n, topic) in Topic::ALL.into_iter().enumerate() {
            site.forget(topic);
            assert!(!site.has(topic), "{topic:?}");
            assert_eq!(site.own().len(), Topic::ALL.len() - n - 1, "only {topic:?} went");
        }
        assert_eq!(site, SiteSettings::default(), "nothing is left that no kind stands for");
    }

    #[test]
    fn each_kind_has_an_address_of_its_own() {
        for topic in Topic::ALL {
            assert_eq!(Topic::from_slug(topic.slug()), Some(topic));
            assert_eq!(topic.slug(), topic.slug().to_ascii_lowercase());
            assert_eq!(Topic::ALL.iter().filter(|t| t.slug() == topic.slug()).count(), 1);
        }
        assert_eq!(Topic::from_slug("all"), None);
        assert_eq!(Topic::from_slug("site"), None);
    }

    #[test]
    fn a_typed_address_names_the_site_its_settings_are_kept_under() {
        for (typed, site) in [
            ("example.com", "example.com"),
            ("  WWW.Example.com/page?q=1 ", "example.com"),
            ("https://user@news.example.com/a", "news.example.com"),
            ("localhost:8080", "localhost:8080"),
            ("192.168.0.1", "192.168.0.1"),
            ("[::1]:3000", "[::1]:3000"),
            ("ação.example", "ação.example"),
        ] {
            assert_eq!(typed_site(typed).as_deref(), Some(site), "{typed}");
        }
        for typed in ["", "   ", "two words.com", "example", "mako://settings", "file:///c:/a.html", "example.com:port", "a..b", ".com", "exa$mple.com"] {
            assert_eq!(typed_site(typed), None, "{typed}");
        }
        // The same key a visit to it finds.
        let mut set = SonariSettings::default();
        set.sites.insert(typed_site("example.com").unwrap(), full());
        assert!(set.site("https://www.example.com/page").is_some());
    }

    #[test]
    fn a_sites_visits_are_those_of_all_its_pages() {
        let visit = |url: &str, count: u32, last: i64| Visit { url: url.into(), count, last, ..Visit::default() };
        let visits = visits_by_site(&[
            visit("https://www.example.com/a", 3, 70),
            visit("https://example.com/b", 2, 40),
            visit("https://other.example/", 0, 10),
            visit("mako://history", 9, 90),
        ]);
        assert_eq!(visits.get("example.com"), Some(&(5, 70)));
        assert_eq!(visits.get("other.example"), Some(&(1, 10)), "one kept was visited at least once");
        assert_eq!(visits.len(), 2);
    }
}
