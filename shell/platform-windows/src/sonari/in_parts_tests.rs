//! A site on this computer gives a file as well, or as badly, as real ones do.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use super::*;

const MB: usize = 1 << 20;
const WITHIN: Duration = Duration::from_secs(5);

/// How the site behaves.
#[derive(Clone, Default)]
struct Ways {
    /// All of the file, whatever is asked for.
    whole: bool,
    /// How many it answers at the same time; more are told to come back later.
    most: Option<usize>,
    /// How many of its answers end after this many bytes.
    cut: Option<(usize, usize)>,
    /// From this answer on it gives nothing.
    shuts: Option<usize>,
    /// Between one bit of the file and the next.
    slow: Duration,
    moved: bool,
    /// Before it answers.
    waits: Duration,
}

struct Site {
    port: u16,
    bytes: Arc<Vec<u8>>,
    tag: Arc<Mutex<String>>,
    asked: Arc<Mutex<Vec<String>>>,
    answers: Arc<AtomicUsize>,
    given: Arc<AtomicU64>,
    most_seen: Arc<AtomicUsize>,
}

impl Site {
    fn open(size: usize, ways: Ways) -> Self {
        let mut n = 0x2545_F491_4F6C_DD1Du64;
        let bytes: Vec<u8> = (0..size)
            .map(|_| {
                n ^= n << 13;
                n ^= n >> 7;
                n ^= n << 17;
                n as u8
            })
            .collect();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let site = Self {
            port: listener.local_addr().unwrap().port(),
            bytes: Arc::new(bytes),
            tag: Arc::new(Mutex::new("\"one\"".into())),
            asked: Arc::default(),
            answers: Arc::default(),
            given: Arc::default(),
            most_seen: Arc::default(),
        };
        let now = Arc::new(AtomicUsize::new(0));
        let own = Self { port: site.port, bytes: site.bytes.clone(), tag: site.tag.clone(), asked: site.asked.clone(), answers: site.answers.clone(), given: site.given.clone(), most_seen: site.most_seen.clone() };
        let own = Arc::new(own);
        std::thread::spawn(move || {
            for socket in listener.incoming().flatten() {
                let (own, ways, now) = (own.clone(), ways.clone(), now.clone());
                std::thread::spawn(move || {
                    let here = now.fetch_add(1, Ordering::SeqCst) + 1;
                    own.most_seen.fetch_max(here, Ordering::SeqCst);
                    let _ = own.answer(socket, &ways, here);
                    now.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        site
    }

    fn answer(&self, mut socket: TcpStream, ways: &Ways, here: usize) -> io::Result<()> {
        let mut head = String::new();
        let mut reader = BufReader::new(socket.try_clone()?);
        while reader.read_line(&mut head)? > 2 {}
        let n = self.answers.fetch_add(1, Ordering::SeqCst);
        self.asked.lock().unwrap().push(head.clone());
        std::thread::sleep(ways.waits);
        let mut say = |line: &str| write!(socket, "HTTP/1.1 {line}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        if ways.moved {
            return say("302 Found\r\nLocation: /other");
        }
        if ways.shuts.is_some_and(|from| n >= from) {
            return say("403 Forbidden");
        }
        if ways.most.is_some_and(|most| here > most) {
            return say("503 Service Unavailable");
        }
        let total = self.bytes.len();
        let range = head.lines().find_map(|l| l.strip_prefix("Range: bytes=")).and_then(|r| r.split_once('-'));
        let (first, last) = range.map_or((0, total - 1), |(a, b)| (a.parse().unwrap(), b.parse::<usize>().unwrap()));
        let tag = self.tag.lock().unwrap().clone();
        let same = head.lines().find_map(|l| l.strip_prefix("If-Range: ")).is_none_or(|t| t == tag);
        let part = same && !ways.whole;
        let bytes = if part { &self.bytes[first..=last] } else { &self.bytes[..] };
        let status = if part { format!("206 Partial Content\r\nContent-Range: bytes {first}-{last}/{total}") } else { "200 OK".into() };
        write!(socket, "HTTP/1.1 {status}\r\nETag: {tag}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len())?;
        let end = ways.cut.filter(|(times, _)| n <= *times).map_or(bytes.len(), |(_, after)| after.min(bytes.len()));
        for bit in bytes[..end].chunks(64 << 10) {
            socket.write_all(bit)?;
            self.given.fetch_add(bit.len() as u64, Ordering::SeqCst);
            if !ways.slow.is_zero() {
                std::thread::sleep(ways.slow);
            }
        }
        socket.flush()
    }

    fn ask(&self) -> Ask {
        Ask {
            url: format!("http://127.0.0.1:{}/a%20file.bin?x=1#top", self.port),
            agent: "Sonari test".into(),
            cookies: "who=me; two=2".into(),
            referrer: "http://127.0.0.1/page".into(),
            total: self.bytes.len() as u64,
        }
    }
}

struct Place(PathBuf);

impl Place {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("sonari-parts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }

    fn file(&self) -> PathBuf {
        self.0.join("a file.bin")
    }

    fn notes(&self) -> PathBuf {
        self.0.join("notes")
    }

    /// What is in the folder, notes and all.
    fn names(&self) -> Vec<String> {
        let list = |folder: &Path| {
            let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
            entries.filter(|e| e.path().is_file()).map(|e| e.file_name().to_string_lossy().into_owned()).collect::<Vec<_>>()
        };
        let mut names = list(&self.0);
        names.extend(list(&self.notes()));
        names.sort();
        names
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn start(place: &Place, site: &Site, private: bool) -> (Bringing, Receiver<News>) {
    let (tell, hear) = channel();
    let tell = Mutex::new(tell);
    let mark = Mark::of(Some(&site.tag.lock().unwrap()), None);
    let start = Start { ask: site.ask(), mark, path: place.file(), over: false, private };
    let work = Bringing::start_in(&place.notes(), start, move |news| {
        let _ = tell.lock().unwrap().send(news);
    });
    (work, hear)
}

/// The next news that is not of how much came.
fn end(hear: &Receiver<News>) -> News {
    loop {
        match hear.recv_timeout(Duration::from_secs(40)).expect("it ends") {
            News::Came(_) => {}
            news => return news,
        }
    }
}

fn comes_past(hear: &Receiver<News>, bytes: u64) {
    while !matches!(hear.recv_timeout(Duration::from_secs(20)).expect("it comes"), News::Came(came) if came >= bytes) {}
}

#[test]
fn a_file_comes_whole_over_several_connections() {
    let site = Site::open(24 * MB + 321, Ways { slow: Duration::from_millis(2), ..Ways::default() });
    let place = Place::new("whole");
    let ask = site.ask();
    assert_eq!(offers(&ask, WITHIN), Offer::Parts(Mark::of(Some("\"one\""), None)));
    let (_work, hear) = start(&place, &site, false);
    let News::Done(path) = end(&hear) else { panic!("not whole") };
    assert_eq!(Path::new(&path), place.file());
    assert!(std::fs::read(&path).unwrap() == *site.bytes, "every byte in its place");
    assert_eq!(place.names(), ["a file.bin"], "nothing is left beside it");
    assert!(site.most_seen.load(Ordering::SeqCst) >= 4, "{:?}", site.most_seen);
    // Nothing is brought twice, but for what was on its way when a part was split.
    assert!(site.given.load(Ordering::SeqCst) < 40 * MB as u64, "{:?}", site.given);
    let asked = site.asked.lock().unwrap();
    for head in asked.iter() {
        assert!(head.starts_with("GET /a%20file.bin?x=1 HTTP/1.1"), "{head}");
        for line in ["Cookie: who=me; two=2", "Referer: http://127.0.0.1/page", "User-Agent: Sonari test", "Accept-Encoding: identity"] {
            assert!(head.lines().any(|l| l == line), "{line} in {head}");
        }
    }
    // Windows knows where it came from.
    let mark = std::fs::read_to_string(format!("{path}:Zone.Identifier")).unwrap_or_default();
    assert!(mark.contains("ZoneId=3"), "{mark:?}");
}

#[test]
fn a_site_that_does_not_give_parts_is_the_engines() {
    let whole = Site::open(MB, Ways { whole: true, ..Ways::default() });
    assert_eq!(offers(&whole.ask(), WITHIN), Offer::No);
    let moved = Site::open(MB, Ways { moved: true, ..Ways::default() });
    assert_eq!(offers(&moved.ask(), WITHIN), Offer::No);
    assert_eq!(moved.asked.lock().unwrap().len(), 1, "it does not follow");
    let shut = Site::open(MB, Ways { shuts: Some(0), ..Ways::default() });
    assert_eq!(offers(&shut.ask(), WITHIN), Offer::No);
    let site = Site::open(MB, Ways::default());
    assert_eq!(offers(&Ask { total: 5, ..site.ask() }, WITHIN), Offer::No, "another file than the engine's");
    assert_eq!(offers(&Ask { url: "blob:https://a.com/1".into(), ..site.ask() }, WITHIN), Offer::Silent);
    let slow = Site::open(MB, Ways { waits: Duration::from_millis(600), ..Ways::default() });
    assert_eq!(offers(&slow.ask(), Duration::from_millis(100)), Offer::Silent);
    let busy = Site::open(MB, Ways { most: Some(0), ..Ways::default() });
    assert_eq!(offers(&busy.ask(), WITHIN), Offer::Silent);
}

#[test]
fn a_site_that_gives_few_at_once_is_asked_for_few() {
    let site = Site::open(12 * MB, Ways { most: Some(2), slow: Duration::from_millis(3), ..Ways::default() });
    let place = Place::new("few");
    let (_work, hear) = start(&place, &site, false);
    assert!(matches!(end(&hear), News::Done(_)));
    assert!(std::fs::read(place.file()).unwrap() == *site.bytes);
    // Not again and again.
    assert!(site.answers.load(Ordering::SeqCst) < 40, "{:?}", site.answers);
}

#[test]
fn a_connection_that_is_cut_goes_on_from_there() {
    let site = Site::open(12 * MB, Ways { cut: Some((9, 700_000)), ..Ways::default() });
    let place = Place::new("cut");
    let (_work, hear) = start(&place, &site, false);
    assert!(matches!(end(&hear), News::Done(_)));
    assert!(std::fs::read(place.file()).unwrap() == *site.bytes);
}

#[test]
fn it_rests_and_goes_on_from_where_it_was() {
    let site = Site::open(16 * MB, Ways { slow: Duration::from_millis(15), ..Ways::default() });
    let place = Place::new("rest");
    let (work, hear) = start(&place, &site, false);
    comes_past(&hear, 3 * MB as u64);
    work.pause();
    assert_eq!(end(&hear), News::Paused);
    let there = work.received();
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(work.received(), there, "nothing comes meanwhile");
    // Told twice, and told to rest and go on before it could.
    work.resume();
    work.resume();
    work.pause();
    work.resume();
    comes_past(&hear, there + MB as u64);
    // Sonari closes, and opens another day.
    work.leave();
    work.rests(Instant::now() + Duration::from_secs(5));
    assert_eq!(place.names().len(), 2, "{:?}", place.names());
    let before = read_notes(&place.notes(), &place.file()).expect("written down").received();
    assert!(before >= there + MB as u64, "{before}");
    let given = site.given.load(Ordering::SeqCst);
    let (again, hear) = start(&place, &site, false);
    assert_eq!(again.received(), before);
    assert!(matches!(end(&hear), News::Done(_)));
    assert!(std::fs::read(place.file()).unwrap() == *site.bytes);
    let more = site.given.load(Ordering::SeqCst) - given;
    assert!(more < 16 * MB as u64 - before + 6 * MB as u64, "{more} more for the {} left", 16 * MB as u64 - before);
}

#[test]
fn a_file_that_changed_meanwhile_starts_anew() {
    let site = Site::open(12 * MB, Ways { slow: Duration::from_millis(10), ..Ways::default() });
    let place = Place::new("changed");
    let (work, hear) = start(&place, &site, false);
    comes_past(&hear, 2 * MB as u64);
    work.leave();
    work.rests(Instant::now() + Duration::from_secs(5));
    *site.tag.lock().unwrap() = "\"two\"".into();
    let (again, hear) = start(&place, &site, false);
    assert!(again.received() < 2 * MB as u64);
    assert!(matches!(end(&hear), News::Done(_)));
    assert!(std::fs::read(place.file()).unwrap() == *site.bytes);
}

#[test]
fn a_canceled_file_leaves_nothing() {
    let site = Site::open(12 * MB, Ways { slow: Duration::from_millis(10), ..Ways::default() });
    let place = Place::new("cancel");
    let (work, hear) = start(&place, &site, false);
    comes_past(&hear, MB as u64);
    work.cancel();
    work.rests(Instant::now() + Duration::from_secs(5));
    assert_eq!(place.names(), [""; 0]);
    assert!(hear.try_iter().all(|news| matches!(news, News::Came(_))), "nobody asks how it ended");
    // And one that rested.
    let (work, hear) = start(&place, &site, false);
    comes_past(&hear, MB as u64);
    work.pause();
    assert_eq!(end(&hear), News::Paused);
    work.cancel();
    assert_eq!(place.names(), [""; 0]);
}

#[test]
fn a_site_that_stops_giving_parts_says_so_and_what_came_stays() {
    let site = Site::open(12 * MB, Ways { shuts: Some(5), cut: Some((9, 300_000)), ..Ways::default() });
    let place = Place::new("shuts");
    let (work, hear) = start(&place, &site, false);
    assert_eq!(end(&hear), News::Elsewhere);
    // What came stays, for another address of the same file.
    let came = work.received();
    assert!(came > 0);
    assert_eq!(read_notes(&place.notes(), &place.file()).map(|plan| plan.received()), Some(came));
    let site = Site::open(12 * MB, Ways::default());
    let (again, hear) = start(&place, &site, false);
    assert!(again.received() >= came);
    assert!(matches!(end(&hear), News::Done(_)));
    assert!(std::fs::read(place.file()).unwrap() == *site.bytes);
}

#[test]
fn a_private_windows_file_is_written_down_nowhere() {
    let site = Site::open(12 * MB, Ways { slow: Duration::from_millis(5), ..Ways::default() });
    let place = Place::new("private");
    let (work, hear) = start(&place, &site, true);
    comes_past(&hear, MB as u64);
    work.pause();
    assert_eq!(end(&hear), News::Paused);
    assert_eq!(place.names(), ["a file.bin.sonaripart"]);
    work.resume();
    assert!(matches!(end(&hear), News::Done(_)));
    let mark = std::fs::read_to_string(format!("{}:Zone.Identifier", place.file().display())).unwrap_or_default();
    assert!(mark.contains("ZoneId=3") && !mark.contains("127.0.0.1"), "{mark:?}");
}

#[test]
fn a_name_that_is_taken_gets_a_number() {
    let place = Place::new("names");
    let file = place.file();
    assert_eq!(free_name(&file), file);
    std::fs::write(&file, "x").unwrap();
    std::fs::write(unfinished(&place.0.join("a file (1).bin")), "x").unwrap();
    assert_eq!(free_name(&file), place.0.join("a file (2).bin"));
    let bare = place.0.join("bare");
    std::fs::write(&bare, "x").unwrap();
    assert_eq!(free_name(&bare), place.0.join("bare (1)"));
}

#[test]
fn addresses_are_taken_apart() {
    assert_eq!(split("https://a.com/b?c=d#e"), Some((true, "a.com", 443, "/b?c=d")));
    assert_eq!(split("HTTP://a.com:8080"), Some((false, "a.com", 8080, "/")));
    assert_eq!(split("http://[::1]:81/x"), Some((false, "[::1]", 81, "/x")));
    for odd in ["ftp://a.com/b", "blob:https://a.com/1", "data:,x", "https://me:pw@a.com/b", "https:///b", "https://a.com?x"] {
        assert_eq!(split(odd), None, "{odd}");
    }
}

#[test]
fn no_line_is_added_by_what_a_page_says() {
    let ask = Ask { cookies: "a=1\r\nX-Evil: 1".into(), referrer: "https://a.com/".into(), ..Ask::default() };
    let lines = lines(&ask, 5, 9, Some(&Mark::Tag("\"t\"".into())));
    assert!(lines.contains("Range: bytes=5-9\r\n") && lines.contains("If-Range: \"t\"\r\n"), "{lines}");
    assert!(!lines.contains("Evil") && !lines.contains("Cookie"), "{lines}");
}

#[test]
fn news_wait_for_the_window_they_are_for() {
    let post = Post::default();
    for came in [1, 2, 3] {
        post.put(7, News::Came(came));
    }
    post.put(8, News::Came(5));
    post.put(7, News::Paused);
    assert_eq!(post.take(|key| key == 7), vec![(7, News::Came(3)), (7, News::Paused)]);
    assert_eq!(post.take(|_| true), vec![(8, News::Came(5))]);
    assert!(post.hearer(AppWakeHandle::noop_for_test(), false).is_none(), "no window is open");
    post.window_opens(AppWakeHandle::noop_for_test(), false);
    assert!(post.hearer(AppWakeHandle::noop_for_test(), false).is_some());
    // It is known once, however many times its pages start.
    post.window_opens(AppWakeHandle::noop_for_test(), false);
    post.window_goes(AppWakeHandle::noop_for_test());
    assert!(post.hearer(AppWakeHandle::noop_for_test(), false).is_none());
}
