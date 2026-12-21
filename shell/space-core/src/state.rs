//! Pure UI state helpers: filtering, search, deduplication, and Back/Forward history.

use std::collections::HashMap;

use crate::model::{Launch, LaunchStatusKind};

/// Active filter segment in the Launches toolbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LaunchFilter {
    #[default]
    All,
    Confirmed,
    Reusable,
}

impl LaunchFilter {
    pub const ALL: [Self; 3] = [Self::All, Self::Confirmed, Self::Reusable];
}

/// A route in Mako Space's Back/Forward navigation stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpaceViewRoute {
    List,
    Detail(String),
}

#[derive(Debug, Clone, PartialEq)]
struct HistoryEntry {
    route: SpaceViewRoute,
    scroll_y: f32,
}

/// Browser-like Back/Forward navigation stack with per-route scroll restoration.
#[derive(Debug, Clone)]
pub struct NavHistory {
    entries: Vec<HistoryEntry>,
    cursor: usize,
}

impl Default for NavHistory {
    fn default() -> Self {
        Self {
            entries: vec![HistoryEntry {
                route: SpaceViewRoute::List,
                scroll_y: 0.0,
            }],
            cursor: 0,
        }
    }
}

impl NavHistory {
    pub fn current_route(&self) -> &SpaceViewRoute {
        &self.entries[self.cursor].route
    }

    pub fn current_scroll(&self) -> f32 {
        self.entries[self.cursor].scroll_y
    }

    pub fn set_current_scroll(&mut self, scroll_y: f32) {
        self.entries[self.cursor].scroll_y = scroll_y.max(0.0);
    }

    pub fn can_go_back(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.cursor + 1 < self.entries.len()
    }

    /// Navigates to `route`, saving `current_scroll` and clearing any Forward history.
    pub fn navigate(&mut self, route: SpaceViewRoute, current_scroll: f32) {
        self.set_current_scroll(current_scroll);
        if self.entries[self.cursor].route == route {
            return;
        }
        self.entries.truncate(self.cursor + 1);
        self.entries.push(HistoryEntry {
            route,
            scroll_y: 0.0,
        });
        self.cursor = self.entries.len() - 1;
    }

    /// Moves one step back and returns the restored `(route, scroll_y)`.
    pub fn go_back(&mut self, current_scroll: f32) -> Option<(SpaceViewRoute, f32)> {
        if !self.can_go_back() {
            return None;
        }
        self.set_current_scroll(current_scroll);
        self.cursor -= 1;
        let entry = &self.entries[self.cursor];
        Some((entry.route.clone(), entry.scroll_y))
    }

    /// Moves one step forward and returns the restored `(route, scroll_y)`.
    pub fn go_forward(&mut self, current_scroll: f32) -> Option<(SpaceViewRoute, f32)> {
        if !self.can_go_forward() {
            return None;
        }
        self.set_current_scroll(current_scroll);
        self.cursor += 1;
        let entry = &self.entries[self.cursor];
        Some((entry.route.clone(), entry.scroll_y))
    }
}

/// Merges `incoming` launches into `existing`, deduplicating by `id` and sorting by NET ascending.
pub fn merge_launches(existing: &[Launch], incoming: Vec<Launch>) -> Vec<Launch> {
    let mut map: HashMap<String, Launch> = HashMap::with_capacity(existing.len() + incoming.len());
    for item in existing {
        if !item.id.is_empty() {
            map.insert(item.id.clone(), item.clone());
        }
    }
    for item in incoming {
        if !item.id.is_empty() {
            map.insert(item.id.clone(), item);
        }
    }
    let mut list: Vec<Launch> = map.into_values().collect();
    list.sort_by_key(|l| (l.net_unix_ms.unwrap_or(i64::MAX), l.name.clone()));
    list
}

/// Returns indices of launches matching `filter`, optional `agency_filter`, and `query`.
pub fn filter_launches(
    launches: &[Launch],
    filter: LaunchFilter,
    agency_filter: Option<&str>,
    query: &str,
) -> Vec<usize> {
    let q = query.trim().to_ascii_lowercase();
    launches
        .iter()
        .enumerate()
        .filter(|(_, l)| match filter {
            LaunchFilter::All => true,
            LaunchFilter::Confirmed => matches!(
                l.status.kind,
                LaunchStatusKind::Go | LaunchStatusKind::InFlight
            ),
            LaunchFilter::Reusable => l.is_reusable(),
        })
        .filter(|(_, l)| match agency_filter {
            Some(ag) if !ag.is_empty() => l.provider.name.eq_ignore_ascii_case(ag),
            _ => true,
        })
        .filter(|(_, l)| {
            if q.is_empty() {
                return true;
            }
            let mission_name = l.mission.as_ref().map_or("", |m| m.name.as_str());
            let mission_type = l.mission.as_ref().map_or("", |m| m.mission_type.as_str());
            let orbit = l.mission.as_ref().map_or("", |m| m.orbit_name.as_str());
            let orbit_ab = l.mission.as_ref().map_or("", |m| m.orbit_abbrev.as_str());
            [
                l.name.as_str(),
                l.provider.name.as_str(),
                l.provider.abbrev.as_str(),
                l.rocket.configuration.full_name.as_str(),
                l.rocket.configuration.family.as_str(),
                l.pad.name.as_str(),
                l.pad.location_name.as_str(),
                l.pad.country_name.as_str(),
                l.status.name.as_str(),
                mission_name,
                mission_type,
                orbit,
                orbit_ab,
            ]
            .iter()
            .any(|field| field.to_ascii_lowercase().contains(&q))
        })
        .map(|(idx, _)| idx)
        .collect()
}

/// Top agencies by upcoming launch count (for optional sidebar quick-filter rows).
pub fn top_agencies(launches: &[Launch], limit: usize) -> Vec<(String, usize)> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for l in launches {
        if !l.provider.name.is_empty() {
            *counts.entry(l.provider.name.as_str()).or_insert(0) += 1;
        }
    }
    let mut pairs: Vec<(String, usize)> = counts
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    pairs.truncate(limit);
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nav_history_back_forward_restores_scroll_and_clears_forward() {
        let mut nav = NavHistory::default();
        assert!(!nav.can_go_back());
        assert!(!nav.can_go_forward());

        nav.navigate(SpaceViewRoute::Detail("id-1".into()), 240.0);
        assert!(nav.can_go_back());
        assert!(!nav.can_go_forward());
        assert_eq!(nav.current_route(), &SpaceViewRoute::Detail("id-1".into()));

        let (route, scroll) = nav.go_back(120.0).unwrap();
        assert_eq!(route, SpaceViewRoute::List);
        assert!((scroll - 240.0).abs() < 0.01);
        assert!(nav.can_go_forward());

        // Picking a new page clears Forward history.
        nav.navigate(SpaceViewRoute::Detail("id-2".into()), 300.0);
        assert!(!nav.can_go_forward());
        assert!(nav.can_go_back());
    }

    #[test]
    fn filter_and_search_work_together() {
        let mut l1 = Launch {
            id: "1".into(),
            name: "Falcon 9 | Starlink".into(),
            ..Default::default()
        };
        l1.status.kind = LaunchStatusKind::Go;
        l1.provider.name = "SpaceX".into();
        l1.rocket.configuration.reusable = true;

        let mut l2 = Launch {
            id: "2".into(),
            name: "Ariane 62 | MetOp".into(),
            ..Default::default()
        };
        l2.status.kind = LaunchStatusKind::Tbd;
        l2.provider.name = "Arianespace".into();

        let launches = vec![l1, l2];
        assert_eq!(filter_launches(&launches, LaunchFilter::All, None, ""), vec![0, 1]);
        assert_eq!(
            filter_launches(&launches, LaunchFilter::Confirmed, None, ""),
            vec![0]
        );
        assert_eq!(
            filter_launches(&launches, LaunchFilter::All, Some("Arianespace"), ""),
            vec![1]
        );
        assert_eq!(
            filter_launches(&launches, LaunchFilter::All, None, "starlink"),
            vec![0]
        );
    }
}
