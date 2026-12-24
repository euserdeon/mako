//! WinRT System Media Transport Controls (SMTC) publisher for Mako Media (`mako-media.exe`).
//!
//! Exposes live playback state, metadata (title/artist/album/media kind), and timeline position
//! to Windows 11 (Lock Screen, Volume Flyout, hardware media keys) as well as Mako's own
//! Dynamic Island, Control Center Now Playing, Menu Bar, and Launcher via
//! `ISystemMediaTransportControlsInterop::GetForWindow`.
//!
//! All WinRT updates are deduplicated/throttled so 120 Hz video rendering and idle paused states
//! incur zero redundant COM/WinRT traffic.

use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs,
    SystemMediaTransportControls, SystemMediaTransportControlsButton,
    SystemMediaTransportControlsButtonPressedEventArgs,
    SystemMediaTransportControlsTimelineProperties,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::core::{HSTRING, factory};

use crate::app_window::AppWakeHandle;

/// Minimum interval between routine timeline publishes while playing.
const TIMELINE_REFRESH_INTERVAL: Duration = Duration::from_secs(5);
/// Position jump threshold (2 s) that forces an immediate timeline publish.
const TIMELINE_DRIFT_THRESHOLD_US: i64 = 2_000_000;

/// Incoming transport command delivered by Windows SMTC (media keys, Dynamic Island, Control Center).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtcCommand {
    Play,
    Pause,
    Stop,
    Next,
    Previous,
    FastForward,
    Rewind,
    SeekUs(i64),
}

/// High-level playback state published to SMTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtcPlaybackState {
    Closed,
    Stopped,
    Paused,
    Playing,
}

/// Playlist navigation capability flags published to SMTC.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SmtcNavCaps {
    pub can_next: bool,
    pub can_prev: bool,
}

/// Display metadata published to SMTC.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SmtcMetadata {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub has_video: bool,
}

/// Snapshot of a published timeline used to deduplicate routine updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TimelineStamp {
    position_us: i64,
    duration_us: i64,
    sent_at: Instant,
}

/// Converts media microseconds into WinRT `TimeSpan` 100-nanosecond ticks without overflow.
#[inline]
pub fn us_to_winrt_ticks(us: i64) -> i64 {
    us.max(0).saturating_mul(10)
}

/// Converts WinRT `TimeSpan` 100-nanosecond ticks back into media microseconds.
#[inline]
pub fn winrt_ticks_to_us(ticks: i64) -> i64 {
    ticks.max(0) / 10
}

/// Maps a WinRT SMTC button press to an internal [`SmtcCommand`].
pub fn map_smtc_button(button: SystemMediaTransportControlsButton) -> Option<SmtcCommand> {
    match button {
        SystemMediaTransportControlsButton::Play => Some(SmtcCommand::Play),
        SystemMediaTransportControlsButton::Pause => Some(SmtcCommand::Pause),
        SystemMediaTransportControlsButton::Stop => Some(SmtcCommand::Stop),
        SystemMediaTransportControlsButton::Next => Some(SmtcCommand::Next),
        SystemMediaTransportControlsButton::Previous => Some(SmtcCommand::Previous),
        SystemMediaTransportControlsButton::FastForward => Some(SmtcCommand::FastForward),
        SystemMediaTransportControlsButton::Rewind => Some(SmtcCommand::Rewind),
        _ => None,
    }
}

/// Decides whether a new timeline snapshot should be pushed to SMTC.
fn should_publish_timeline(
    last: Option<TimelineStamp>,
    position_us: i64,
    duration_us: i64,
    is_playing: bool,
    force: bool,
    now: Instant,
) -> bool {
    if duration_us <= 0 {
        return false;
    }
    if force {
        return true;
    }
    let Some(prev) = last else {
        return true;
    };
    if prev.duration_us != duration_us {
        return true;
    }
    let elapsed = now.saturating_duration_since(prev.sent_at);
    if elapsed >= TIMELINE_REFRESH_INTERVAL && (is_playing || position_us != prev.position_us) {
        return true;
    }
    let expected = if is_playing {
        prev.position_us.saturating_add(elapsed.as_micros() as i64)
    } else {
        prev.position_us
    };
    (position_us - expected).abs() >= TIMELINE_DRIFT_THRESHOLD_US
}

/// Owns a window-bound WinRT `SystemMediaTransportControls` instance and its event subscriptions.
pub struct MediaSmtcPublisher {
    controls: SystemMediaTransportControls,
    button_token: Option<i64>,
    position_token: Option<i64>,
    last_state: Option<SmtcPlaybackState>,
    last_nav: Option<SmtcNavCaps>,
    last_meta: Option<SmtcMetadata>,
    last_timeline: Option<TimelineStamp>,
}

impl MediaSmtcPublisher {
    /// Attaches a WinRT SMTC publisher to `hwnd` and returns `(publisher, command_rx)`.
    ///
    /// Returns `None` gracefully on systems or test harnesses where WinRT SMTC interop is
    /// unavailable so media playback continues unaffected.
    pub fn new(hwnd: HWND, wake: AppWakeHandle) -> Option<(Self, Receiver<SmtcCommand>)> {
        if hwnd.is_invalid() {
            return None;
        }
        let interop: ISystemMediaTransportControlsInterop =
            factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>().ok()?;
        // SAFETY: `hwnd` is a valid top-level window owned by the calling UI thread.
        let controls: SystemMediaTransportControls = unsafe { interop.GetForWindow(hwnd) }.ok()?;

        let _ = controls.SetIsEnabled(false);
        let _ = controls.SetIsPlayEnabled(true);
        let _ = controls.SetIsPauseEnabled(true);
        let _ = controls.SetIsStopEnabled(true);
        let _ = controls.SetIsFastForwardEnabled(true);
        let _ = controls.SetIsRewindEnabled(true);
        let _ = controls.SetIsNextEnabled(false);
        let _ = controls.SetIsPreviousEnabled(false);
        let _ = controls.SetPlaybackStatus(MediaPlaybackStatus::Closed);

        let (tx, rx) = mpsc::channel();

        let tx_btn = tx.clone();
        let button_token = controls
            .ButtonPressed(&TypedEventHandler::<
                SystemMediaTransportControls,
                SystemMediaTransportControlsButtonPressedEventArgs,
            >::new(move |_, args| {
                if let Some(args) = args.as_ref()
                    && let Ok(btn) = args.Button()
                    && let Some(cmd) = map_smtc_button(btn)
                {
                    let _ = tx_btn.send(cmd);
                    wake.wake();
                }
                Ok(())
            }))
            .ok();

        let tx_pos = tx;
        let position_token = controls
            .PlaybackPositionChangeRequested(&TypedEventHandler::<
                SystemMediaTransportControls,
                PlaybackPositionChangeRequestedEventArgs,
            >::new(move |_, args| {
                if let Some(args) = args.as_ref()
                    && let Ok(ts) = args.RequestedPlaybackPosition()
                {
                    let _ = tx_pos.send(SmtcCommand::SeekUs(winrt_ticks_to_us(ts.duration)));
                    wake.wake();
                }
                Ok(())
            }))
            .ok();

        Some((
            Self {
                controls,
                button_token,
                position_token,
                last_state: Some(SmtcPlaybackState::Closed),
                last_nav: Some(SmtcNavCaps::default()),
                last_meta: None,
                last_timeline: None,
            },
            rx,
        ))
    }

    /// Updates playback status and next/previous button availability when changed.
    pub fn sync_state(&mut self, state: SmtcPlaybackState, nav: SmtcNavCaps) {
        if self.last_state != Some(state) {
            let enabled = state != SmtcPlaybackState::Closed;
            let _ = self.controls.SetIsEnabled(enabled);
            let status = match state {
                SmtcPlaybackState::Closed => MediaPlaybackStatus::Closed,
                SmtcPlaybackState::Stopped => MediaPlaybackStatus::Stopped,
                SmtcPlaybackState::Paused => MediaPlaybackStatus::Paused,
                SmtcPlaybackState::Playing => MediaPlaybackStatus::Playing,
            };
            let _ = self.controls.SetPlaybackStatus(status);
            self.last_state = Some(state);
        }
        if self.last_nav != Some(nav) {
            let _ = self.controls.SetIsNextEnabled(nav.can_next);
            let _ = self.controls.SetIsPreviousEnabled(nav.can_prev);
            self.last_nav = Some(nav);
        }
    }

    /// Updates title, artist, album, and media type in the OS Now Playing display when changed.
    pub fn sync_metadata(&mut self, meta: &SmtcMetadata) {
        if self.last_meta.as_ref() == Some(meta) {
            return;
        }
        let Ok(updater) = self.controls.DisplayUpdater() else {
            return;
        };
        let kind = if meta.has_video {
            MediaPlaybackType::Video
        } else {
            MediaPlaybackType::Music
        };
        let _ = updater.SetType(kind);
        if meta.has_video {
            if let Ok(props) = updater.VideoProperties() {
                let _ = props.SetTitle(&HSTRING::from(meta.title.as_str()));
                let _ = props.SetSubtitle(&HSTRING::from(meta.artist.as_str()));
            }
        } else if let Ok(props) = updater.MusicProperties() {
            let _ = props.SetTitle(&HSTRING::from(meta.title.as_str()));
            let _ = props.SetArtist(&HSTRING::from(meta.artist.as_str()));
            let _ = props.SetAlbumTitle(&HSTRING::from(meta.album.as_str()));
        }
        let _ = updater.Update();
        self.last_meta = Some(meta.clone());
    }

    /// Updates SMTC seek/timeline bounds, throttled during steady playback to avoid WinRT spam.
    pub fn sync_timeline(
        &mut self,
        position_us: i64,
        duration_us: i64,
        is_playing: bool,
        force: bool,
    ) {
        let now = Instant::now();
        if !should_publish_timeline(
            self.last_timeline,
            position_us,
            duration_us,
            is_playing,
            force,
            now,
        ) {
            return;
        }
        let clamped_pos = position_us.clamp(0, duration_us.max(0));
        let Ok(timeline) = SystemMediaTransportControlsTimelineProperties::new() else {
            return;
        };
        let zero = TimeSpan { duration: 0 };
        let end = TimeSpan {
            duration: us_to_winrt_ticks(duration_us),
        };
        let pos = TimeSpan {
            duration: us_to_winrt_ticks(clamped_pos),
        };
        let _ = timeline.SetStartTime(zero);
        let _ = timeline.SetMinSeekTime(zero);
        let _ = timeline.SetEndTime(end);
        let _ = timeline.SetMaxSeekTime(end);
        let _ = timeline.SetPosition(pos);
        let _ = self.controls.UpdateTimelineProperties(&timeline);
        self.last_timeline = Some(TimelineStamp {
            position_us: clamped_pos,
            duration_us,
            sent_at: now,
        });
    }

    /// Clears Now Playing metadata and hides the SMTC session.
    pub fn clear(&mut self) {
        if let Ok(updater) = self.controls.DisplayUpdater() {
            let _ = updater.ClearAll();
            let _ = updater.Update();
        }
        self.last_meta = None;
        self.last_timeline = None;
        self.sync_state(SmtcPlaybackState::Closed, SmtcNavCaps::default());
    }
}

impl Drop for MediaSmtcPublisher {
    fn drop(&mut self) {
        if let Some(tok) = self.button_token.take() {
            let _ = self.controls.RemoveButtonPressed(tok);
        }
        if let Some(tok) = self.position_token.take() {
            let _ = self.controls.RemovePlaybackPositionChangeRequested(tok);
        }
        let _ = self.controls.SetPlaybackStatus(MediaPlaybackStatus::Closed);
        let _ = self.controls.SetIsEnabled(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winrt_tick_conversion_roundtrips_and_clamps_negatives() {
        assert_eq!(us_to_winrt_ticks(-500), 0);
        assert_eq!(winrt_ticks_to_us(-9_999), 0);
        assert_eq!(us_to_winrt_ticks(1_000_000), 10_000_000);
        assert_eq!(winrt_ticks_to_us(10_000_000), 1_000_000);
        // Saturates cleanly without panic on extreme timestamps.
        assert_eq!(us_to_winrt_ticks(i64::MAX), i64::MAX);
    }

    #[test]
    fn smtc_button_mapping_covers_transport_controls() {
        assert_eq!(
            map_smtc_button(SystemMediaTransportControlsButton::Play),
            Some(SmtcCommand::Play)
        );
        assert_eq!(
            map_smtc_button(SystemMediaTransportControlsButton::Pause),
            Some(SmtcCommand::Pause)
        );
        assert_eq!(
            map_smtc_button(SystemMediaTransportControlsButton::Stop),
            Some(SmtcCommand::Stop)
        );
        assert_eq!(
            map_smtc_button(SystemMediaTransportControlsButton::Next),
            Some(SmtcCommand::Next)
        );
        assert_eq!(
            map_smtc_button(SystemMediaTransportControlsButton::Previous),
            Some(SmtcCommand::Previous)
        );
        assert_eq!(
            map_smtc_button(SystemMediaTransportControlsButton::FastForward),
            Some(SmtcCommand::FastForward)
        );
        assert_eq!(
            map_smtc_button(SystemMediaTransportControlsButton::Rewind),
            Some(SmtcCommand::Rewind)
        );
        assert_eq!(
            map_smtc_button(SystemMediaTransportControlsButton::Record),
            None
        );
    }

    #[test]
    fn timeline_throttling_deduplicates_steady_playback_and_publishes_on_seek_or_interval() {
        let t0 = Instant::now();
        // Zero duration never publishes.
        assert!(!should_publish_timeline(None, 0, 0, true, false, t0));
        // First valid timeline publishes immediately.
        assert!(should_publish_timeline(
            None, 1_000_000, 60_000_000, true, false, t0
        ));

        let stamp = TimelineStamp {
            position_us: 1_000_000,
            duration_us: 60_000_000,
            sent_at: t0,
        };
        // Normal 120 Hz frame advancement (8 ms later) is skipped.
        assert!(!should_publish_timeline(
            Some(stamp),
            1_008_000,
            60_000_000,
            true,
            false,
            t0 + Duration::from_millis(8)
        ));
        // Paused at idle never publishes even after 10 seconds if position didn't move.
        assert!(!should_publish_timeline(
            Some(stamp),
            1_000_000,
            60_000_000,
            false,
            false,
            t0 + Duration::from_secs(10)
        ));
        // Seek jump > 2 seconds publishes immediately.
        assert!(should_publish_timeline(
            Some(stamp),
            15_000_000,
            60_000_000,
            true,
            false,
            t0 + Duration::from_millis(50)
        ));
        // Steady playback refreshes once every 5 seconds.
        assert!(should_publish_timeline(
            Some(stamp),
            6_000_000,
            60_000_000,
            true,
            false,
            t0 + TIMELINE_REFRESH_INTERVAL
        ));
        // Forced update (state transition / explicit seek) always publishes.
        assert!(should_publish_timeline(
            Some(stamp),
            1_000_000,
            60_000_000,
            false,
            true,
            t0 + Duration::from_millis(1)
        ));
    }
}
