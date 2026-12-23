//! How busy the computer is. Read only while the island shows it.

use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::FILETIME;
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, MIB_IF_TABLE2,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhOpenQueryW,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::core::w;

/// How many past readings are drawn.
pub(super) const HISTORY: usize = 40;

/// How long what is shown takes to go from one reading to the next.
const GLIDES: Duration = Duration::from_millis(600);
/// After this long with none, the past before it is not drawn as if it were right before.
const FORGETS_AFTER: Duration = Duration::from_secs(10);
/// How long the first reading counts.
const FIRST_COUNTS: Duration = Duration::from_millis(250);

/// One reading. Shares are `0..=1`, speeds in bytes a second.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Stats {
    pub cpu: f32,
    pub memory: f32,
    pub video: f32,
    pub down: f64,
    pub up: f64,
}

/// The readings as they are shown: each gives way to the next little by little.
#[derive(Clone, Debug, Default)]
pub(super) struct Gauges {
    pub shown: Stats,
    /// The shares of the past, with one more than fits, which goes out as the last comes in.
    pub history: [Vec<f32>; 3],
    /// How much of the last reading still has to come: 1 to 0.
    pub coming: f32,
    from: Stats,
    to: Stats,
    read: Option<Instant>,
}

impl Gauges {
    /// Whether there is anything to show yet.
    pub fn known(&self) -> bool {
        self.read.is_some()
    }

    /// Goes to `stats` from what is shown now, or is there at once.
    pub fn take(&mut self, stats: Stats, now: Instant, glides: bool) {
        if self.read.replace(now).is_some_and(|at| now.duration_since(at) > FORGETS_AFTER) {
            self.history = Default::default();
        }
        for (past, value) in self.history.iter_mut().zip([stats.cpu, stats.memory, stats.video]) {
            if past.len() > HISTORY {
                past.remove(0);
            }
            past.push(value);
        }
        (self.from, self.to, self.coming) = (self.shown, stats, 1.0);
        if !glides {
            (self.shown, self.coming) = (stats, 0.0);
        }
    }

    /// Whether it is on its way to the last reading.
    pub fn glides(&self) -> bool {
        self.coming > 0.0
    }

    /// What is shown at `now`. Returns whether it changed.
    pub fn step(&mut self, now: Instant) -> bool {
        let Some(read) = self.read.filter(|_| self.glides()) else {
            return false;
        };
        let t = now.duration_since(read).as_secs_f32() / GLIDES.as_secs_f32();
        if t >= 1.0 {
            (self.shown, self.coming) = (self.to, 0.0);
            return true;
        }
        let part = t * t * (3.0 - 2.0 * t);
        let share = |from: f32, to: f32| from + (to - from) * part;
        let speed = |from: f64, to: f64| from + (to - from) * f64::from(part);
        let (from, to) = (&self.from, &self.to);
        self.shown = Stats {
            cpu: share(from.cpu, to.cpu),
            memory: share(from.memory, to.memory),
            video: share(from.video, to.video),
            down: speed(from.down, to.down),
            up: speed(from.up, to.up),
        };
        self.coming = 1.0 - part;
        true
    }
}

/// Reads on a thread of its own, which ends with this: Windows takes up to a second to begin, and
/// now and then long to answer, and the island is not to stand still for it.
pub(super) struct Readings(SyncSender<()>);

impl Readings {
    /// `told` hears the first one as soon as there is one, then one each time it is asked for.
    pub fn start(told: impl Fn(Stats) + Send + 'static) -> Self {
        let (ask, asked) = sync_channel(1);
        crate::island::off_thread("mako-island-stats", move || {
            let mut reader = Reader::new();
            reader.read();
            std::thread::sleep(FIRST_COUNTS);
            loop {
                if let Some(stats) = reader.read() {
                    told(stats);
                }
                if asked.recv().is_err() {
                    return;
                }
            }
        });
        Self(ask)
    }

    /// Asks for another; not while one is still waited for.
    pub fn ask(&self) {
        let _ = self.0.try_send(());
    }
}

struct Reader {
    times: Option<(u64, u64)>,
    traffic: Option<(u64, u64, Instant)>,
    video: Option<Video>,
    stats: Stats,
    begun: bool,
}

impl Reader {
    pub fn new() -> Self {
        Self { times: None, traffic: None, video: Video::open(), stats: Stats::default(), begun: false }
    }

    /// A reading of now. The first only begins the count: it knows no share of the processors,
    /// nor any speed, and what it would say is no reading at all.
    pub fn read(&mut self) -> Option<Stats> {
        if let Some((idle, total)) = cpu_times()
            && let Some((idle_before, total_before)) = self.times.replace((idle, total))
        {
            let passed = total - total_before.min(total);
            self.stats.cpu = share_busy(idle - idle_before.min(idle), passed);
        }
        if let Some(used) = memory_used() {
            self.stats.memory = used;
        }
        self.stats.video = self.video.as_mut().map_or(0.0, Video::read);
        if let Some((down, up)) = traffic() {
            let now = Instant::now();
            if let Some((down_before, up_before, at)) = self.traffic.replace((down, up, now)) {
                let seconds = now.duration_since(at).as_secs_f64().max(0.1);
                self.stats.down = down.saturating_sub(down_before) as f64 / seconds;
                self.stats.up = up.saturating_sub(up_before) as f64 / seconds;
            }
        }
        std::mem::replace(&mut self.begun, true).then_some(self.stats)
    }
}

pub(crate) fn share_busy(idle: u64, total: u64) -> f32 {
    if total == 0 { 0.0 } else { (1.0 - idle as f32 / total as f32).clamp(0.0, 1.0) }
}

/// How much of the computer's memory is used, `0..=1`.
pub(crate) fn memory_used() -> Option<f32> {
    let mut memory = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: Fills the struct, whose size it was told.
    unsafe { GlobalMemoryStatusEx(&mut memory) }.ok()?;
    Some(memory.dwMemoryLoad.min(100) as f32 / 100.0)
}

/// How long the processors were idle, and altogether (the time idle is part of the kernel's).
pub(crate) fn cpu_times() -> Option<(u64, u64)> {
    let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: Fills the three times.
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    let whole = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    Some((whole(idle), whole(kernel) + whole(user)))
}

/// Bytes received and sent by every adapter that is a real one.
fn traffic() -> Option<(u64, u64)> {
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    // SAFETY: Allocates the table, let go of below.
    if unsafe { GetIfTable2(&mut table) }.is_err() || table.is_null() {
        return None;
    }
    // SAFETY: The table has as many rows as it says, after its first.
    let (down, up) = unsafe {
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        rows.iter()
            // The first bit: there is hardware behind it, not another adapter.
            .filter(|row| row.InterfaceAndOperStatusFlags._bitfield & 1 != 0)
            .filter(|row| row.OperStatus == IfOperStatusUp)
            .fold((0, 0), |(down, up), row| (down + row.InOctets, up + row.OutOctets))
    };
    // SAFETY: Allocated above.
    unsafe { FreeMibTable(table.cast()) };
    Some((down, up))
}

/// How busy the graphics card is drawing: what Task Manager calls 3D, over every program.
struct Video {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}

impl Video {
    fn open() -> Option<Self> {
        let mut query = PDH_HQUERY::default();
        // SAFETY: A query of its own, closed with it.
        if unsafe { PdhOpenQueryW(None, 0, &mut query) } != 0 {
            return None;
        }
        // Closed with it from here on, whatever comes of the counter.
        let mut video = Self { query, counter: PDH_HCOUNTER::default() };
        let path = w!("\\GPU Engine(*engtype_3D)\\Utilization Percentage");
        // SAFETY: As above.
        if unsafe { PdhAddEnglishCounterW(query, path, 0, &mut video.counter) } != 0 {
            return None;
        }
        // SAFETY: The first collection only starts the count.
        unsafe { PdhCollectQueryData(query) };
        Some(video)
    }

    fn read(&mut self) -> f32 {
        // SAFETY: The first call asks how much room the values take, the second fills it.
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return 0.0;
            }
            let (mut bytes, mut count) = (0u32, 0u32);
            let asked =
                PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, None);
            if asked != PDH_MORE_DATA || bytes == 0 {
                return 0.0;
            }
            let item = size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            let mut room =
                vec![PDH_FMT_COUNTERVALUE_ITEM_W::default(); (bytes as usize).div_ceil(item)];
            let items = Some(room.as_mut_ptr());
            if PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, items) != 0 {
                return 0.0;
            }
            let sum: f64 = room
                .iter()
                .take(count as usize)
                .filter(|item| item.FmtValue.CStatus == 0)
                .map(|item| item.FmtValue.Anonymous.doubleValue)
                .sum();
            (sum / 100.0).clamp(0.0, 1.0) as f32
        }
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        // SAFETY: Opened with it.
        unsafe { PdhCloseQuery(self.query) };
    }
}

/// `1.4 MB/s`, as short as it says something.
pub(super) fn speed(bytes: f64) -> String {
    match bytes {
        b if b >= 1_000_000.0 => format!("{:.1} MB/s", b / 1_000_000.0),
        b => format!("{:.0} KB/s", b / 1_000.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_and_speeds_stay_within_what_they_can_be() {
        assert_eq!(share_busy(0, 0), 0.0);
        assert_eq!(share_busy(25, 100), 0.75);
        assert_eq!(share_busy(300, 100), 0.0);
        assert_eq!(speed(0.0), "0 KB/s");
        assert_eq!(speed(850_000.0), "850 KB/s");
        assert_eq!(speed(4_250_000.0), "4.2 MB/s");
    }

    #[test]
    fn this_computer_can_be_read() {
        let mut reader = Reader::new();
        assert_eq!(reader.read(), None, "the first knows nothing yet");
        std::thread::sleep(Duration::from_millis(120));
        let stats = reader.read().unwrap();
        assert!((0.0..=1.0).contains(&stats.cpu) && (0.0..=1.0).contains(&stats.video));
        assert!(stats.memory > 0.02, "some memory is always in use");
        assert!(stats.down >= 0.0 && stats.up >= 0.0);
    }

    #[test]
    fn readings_come_when_asked_for_and_stop_with_who_asks() {
        let (tell, told) = std::sync::mpsc::channel();
        let readings = Readings::start(move |stats| {
            let _ = tell.send(stats);
        });
        let soon = Duration::from_secs(20);
        assert!(told.recv_timeout(soon).unwrap().memory > 0.02, "the first by itself");
        readings.ask();
        assert!(told.recv_timeout(soon).is_ok());
        drop(readings);
        let gone = told.recv_timeout(soon);
        assert_eq!(gone, Err(std::sync::mpsc::RecvTimeoutError::Disconnected), "its thread ended");
    }

    #[test]
    fn what_is_shown_goes_from_one_reading_to_the_next_and_rests() {
        let (mut gauges, begun) = (Gauges::default(), Instant::now());
        let at = |ms| begun + Duration::from_millis(ms);
        let busy = |cpu| Stats { cpu, down: f64::from(cpu) * 1000.0, ..Default::default() };
        assert!(!gauges.known() && !gauges.glides());
        gauges.take(busy(0.8), at(0), true);
        let mut before = 0.0;
        for ms in (50..600).step_by(50) {
            assert!(gauges.step(at(ms)));
            assert!(gauges.shown.cpu > before && gauges.shown.cpu < 0.8, "{ms}: {gauges:?}");
            before = gauges.shown.cpu;
        }
        assert!(gauges.step(at(600)) && !gauges.glides(), "there");
        assert_eq!(gauges.shown, busy(0.8));
        assert!(!gauges.step(at(700)), "and at rest");

        // Another one on the way sets out from where it is.
        gauges.take(busy(0.2), at(1000), true);
        gauges.step(at(1300));
        let midway = gauges.shown;
        gauges.take(busy(0.6), at(1300), true);
        gauges.step(at(1300));
        assert_eq!(gauges.shown, midway);
        gauges.take(busy(0.1), at(1400), false);
        assert_eq!((gauges.shown, gauges.glides()), (busy(0.1), false));
    }

    #[test]
    fn the_past_is_as_long_as_is_drawn_and_one_more_and_starts_over_after_a_while() {
        let (mut gauges, begun) = (Gauges::default(), Instant::now());
        for second in 0..60 {
            gauges.take(Stats::default(), begun + Duration::from_secs(second), true);
        }
        assert!(gauges.history.iter().all(|past| past.len() == HISTORY + 1));
        gauges.take(Stats { cpu: 0.7, ..Default::default() }, begun + Duration::from_secs(300), true);
        assert_eq!(gauges.history[0], [0.7]);
        assert!(gauges.known(), "what was last shown is still there to set out from");
    }
}
