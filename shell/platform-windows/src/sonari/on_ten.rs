//! Sonari on Windows 10, where all of it is an experiment: that is said once for each version, over
//! the first window, and a report of how the glass did is left for who wants to send it
//! ([`crate::windows_ten`]).

use std::sync::Arc;
use std::time::Duration;

use shell_core::i18n::fill;

use super::SonariApp;
use super::dialog::{Ask, AskKind};
use crate::app_window::MakoAppWindow;
use crate::app_window::hosted::Hosted;
use crate::probe_dwm_visual::dwm_visual_capture_supported;
use crate::windows_ten::{REPORT, Report, here};

/// The check of the glass is over by then, or being waited for.
const REPORT_WAITS: Duration = Duration::from_secs(3);

/// Kept while Sonari runs: the report is written again as it ends, with the panels opened since.
pub(super) struct OnTen(Arc<Report>);

impl Drop for OnTen {
    fn drop(&mut self) {
        self.0.write(dwm_visual_capture_supported());
    }
}

/// Says what there is to say on Windows 10, over the first of `windows`. Nothing on Windows 11.
pub(super) fn begin(version: &str, windows: &[Hosted<SonariApp>]) -> Option<OnTen> {
    if !here() {
        return None;
    }
    let composed = windows.first().and_then(|window| window.with(|_, app| app.top_layer.is_some()));
    let report = Arc::new(Report::new(version, composed == Some(true)));
    if report.is_first()
        && let Some(window) = windows.first()
    {
        window.with(|window, app| app.tell_ten(window));
    }
    let early = Arc::clone(&report);
    let _ = std::thread::Builder::new().name("sonari-on-ten".into()).spawn(move || {
        std::thread::sleep(REPORT_WAITS);
        early.write(dwm_visual_capture_supported());
    });
    Some(OnTen(report))
}

impl SonariApp {
    fn tell_ten(&mut self, window: &mut MakoAppWindow) {
        let Some(tab) = self.tabs.active_id() else {
            return;
        };
        let t = self.strings();
        let (origin, message) = (t.ten_title.to_string(), fill(t.ten_text, &[&REPORT]));
        self.ask(window, Ask { request: 0, tab, url: String::new(), origin, kind: AskKind::Help, message });
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use mako_ui::text::TextEngine;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;
    use shell_ports::FontSourcePort;

    use super::super::MIN_SIZE;
    use super::super::dialog::{Sheet, geometry, words};
    use super::*;
    use crate::finder_fonts::Win32FontSource;

    #[test]
    fn that_it_is_an_experiment_is_said_whole_in_every_language() {
        let mut text = TextEngine::from_system_fonts(&Win32FontSource.load_ui_fonts());
        for lang in Language::ALL {
            let t = sonari_strings_in(lang);
            let message = fill(t.ten_text, &[&REPORT]);
            assert!(message.ends_with(REPORT), "{lang:?}: alone on its line, to be copied");
            let ask = Ask { request: 0, tab: 1, url: String::new(), origin: t.ten_title.into(), kind: AskKind::Help, message };
            let (sheet, words) = (Sheet::new(ask.clone(), Instant::now()), words(t, &ask));
            // The page of a window as small as it goes, under its toolbar.
            let least = (MIN_SIZE.0 as f32, MIN_SIZE.1 as f32 - 96.0);
            for scale in [1.0, 1.5, 2.0] {
                for (w, h) in [(1280.0, 720.0), least] {
                    let g = geometry(&mut text, &words, &sheet, w * scale, h * scale, scale);
                    assert!(g.panel.y >= 0.0 && g.primary.bottom() <= h * scale, "{lang:?} {scale} {w}x{h} {:?}", g.panel);
                }
            }
        }
    }
}
