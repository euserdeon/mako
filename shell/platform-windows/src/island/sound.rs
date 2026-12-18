//! How loud what plays is. Some players tell Windows late, or never, that they were paused: with no
//! sound left nothing on the island goes on as if there were. Only the level is read, as the volume
//! mixer does, and nothing of the sound itself.

use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};

/// Below that there is nothing to be heard.
const NOTHING: f32 = 0.0008;
/// How long it is quiet before it is taken for over: longer than between two notes.
const QUIET_AFTER: Duration = Duration::from_millis(350);
/// How often the level is read: oftener it shows nothing new, and Windows is asked each time.
const READS_EVERY: Duration = Duration::from_millis(80);
/// With no meter, how long until another is looked for.
const LOOKS_AGAIN: Duration = Duration::from_secs(10);

struct Meter(IAudioMeterInformation);

impl Meter {
    /// Of whatever the sound comes out of now.
    fn open() -> Option<Self> {
        // SAFETY: On a thread with COM; each object is let go of with its last reference.
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let device = devices.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            device.Activate(CLSCTX_ALL, None).ok().map(Self)
        }
    }

    fn peak(&self) -> Option<f32> {
        // SAFETY: Plain read.
        unsafe { self.0.GetPeakValue() }.ok()
    }
}

/// What was heard lately.
#[derive(Default)]
pub(super) struct Hearing {
    meter: Option<Meter>,
    looked: Option<Instant>,
    /// When there last was a sound, since it was last forgotten: without one there is no telling
    /// silence from a sound that goes elsewhere.
    sound: Option<Instant>,
    loud: f32,
    read: Option<Instant>,
}

impl Hearing {
    /// Something else plays, or comes out of something else.
    pub fn forget(&mut self) {
        *self = Self { loud: self.loud, ..Self::default() };
    }

    pub fn listen(&mut self, now: Instant) {
        if self.read.is_some_and(|at| now.duration_since(at) < READS_EVERY) {
            return;
        }
        if self.meter.is_none()
            && self.looked.is_none_or(|at| now.duration_since(at) >= LOOKS_AGAIN)
        {
            self.looked = Some(now);
            self.meter = Meter::open();
        }
        let peak = self.meter.as_ref().and_then(Meter::peak);
        if peak.is_none() {
            (self.meter, self.sound) = (None, None);
        }
        self.hear(peak, now);
    }

    fn hear(&mut self, peak: Option<f32>, now: Instant) {
        let passed = self.read.replace(now).map_or(0.0, |at| now.duration_since(at).as_secs_f32());
        // As if it were somewhat loud, when there is no telling.
        let peak = peak.unwrap_or(0.4);
        if self.meter.is_some() && peak > NOTHING {
            self.sound = Some(now);
        }
        // Up at once and down slowly, as a needle goes.
        let loud = peak.clamp(0.0, 1.0).sqrt();
        self.loud = loud.max(self.loud - passed * 2.2).clamp(0.0, 1.0);
    }

    /// Whether what was heard is over.
    pub fn is_quiet(&self, now: Instant) -> bool {
        self.sound.is_some_and(|at| now.duration_since(at) > QUIET_AFTER)
    }

    /// How long ago there last was a sound, if any was heard.
    pub fn silent_for(&self, now: Instant) -> Duration {
        self.sound.map_or(Duration::ZERO, |at| now.saturating_duration_since(at))
    }

    /// `0..=1`, as it is felt.
    pub const fn loud(&self) -> f32 {
        self.loud
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_meter_it_is_never_taken_for_quiet() {
        let (mut hearing, begun) = (Hearing::default(), Instant::now());
        for second in 0..20 {
            hearing.hear(None, begun + Duration::from_secs(second));
        }
        assert!(!hearing.is_quiet(begun + Duration::from_secs(60)));
        assert!(hearing.loud() > 0.5, "the bars move as they did");
    }

    #[test]
    fn it_is_quiet_a_moment_after_the_last_sound_and_goes_down_slowly() {
        let begun = Instant::now();
        let at = |ms| begun + Duration::from_millis(ms);
        let mut hearing = Hearing { sound: Some(begun), ..Hearing::default() };
        hearing.hear(Some(0.81), at(0));
        assert!((hearing.loud() - 0.9).abs() < 0.001);
        hearing.hear(Some(0.0), at(100));
        assert!((0.6..0.75).contains(&hearing.loud()), "{}", hearing.loud());
        assert!(!hearing.is_quiet(at(300)), "between two notes");
        assert!(hearing.is_quiet(at(500)));
        hearing.forget();
        assert!(!hearing.is_quiet(at(900)), "of another song nothing was heard yet");
    }

    /// Reads the level of whatever plays now, or of nothing. Makes no sound.
    #[test]
    fn the_level_of_this_computer_can_be_read() {
        let _com = crate::ole_drag::OleInitGuard::init();
        // A computer without sound has no meter, and that is all right.
        if let Some(meter) = Meter::open() {
            assert!(meter.peak().is_none_or(|peak| (0.0..=1.0).contains(&peak)));
        }
    }
}
