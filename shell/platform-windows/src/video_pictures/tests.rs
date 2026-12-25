use super::*;

const SIDE: (u32, u32) = (64, 48);

/// A film with no compression, of one colour a frame, ten frames a second.
fn film(name: &str, frames: &[u32]) -> PathBuf {
    let chunk = |id: &[u8; 4], data: &[u8]| [id.as_slice(), &(data.len() as u32).to_le_bytes(), data].concat();
    let list = |id: &[u8; 4], kind: &[u8; 4], data: &[u8]| chunk(id, &[kind.as_slice(), data].concat());
    let words = |all: &[u32]| all.iter().flat_map(|word| word.to_le_bytes()).collect::<Vec<u8>>();
    let (width, height) = SIDE;
    let (count, bytes) = (frames.len() as u32, width * height * 3);
    let main = chunk(b"avih", &words(&[100_000, bytes * 10, 0, 0x10, count, 0, 1, bytes, width, height, 0, 0, 0, 0]));
    let mut about = b"vidsDIB ".to_vec();
    about.extend(words(&[0, 0, 0, 1, 10, 0, count, bytes, u32::MAX, 0, 0, width | height << 16]));
    let format = words(&[40, width, height, 1 | 24 << 16, 0, bytes, 0, 0, 0, 0]);
    let stream = list(b"LIST", b"strl", &[chunk(b"strh", &about), chunk(b"strf", &format)].concat());
    let (mut pictures, mut index) = (Vec::new(), Vec::new());
    for colour in frames {
        index.extend(b"00db");
        index.extend(words(&[0x10, pictures.len() as u32 + 4, bytes]));
        let [b, g, r, _] = colour.to_le_bytes();
        pictures.extend(chunk(b"00db", &[b, g, r].repeat((width * height) as usize)));
    }
    let all = [
        list(b"LIST", b"hdrl", &[main, stream].concat()),
        list(b"LIST", b"movi", &pictures),
        chunk(b"idx1", &index),
    ];
    let path = std::env::temp_dir().join(format!("mako-film-{}-{name}.avi", std::process::id()));
    std::fs::write(&path, list(b"RIFF", b"AVI ", &all.concat())).expect("a film to test with");
    path
}

/// Whether this Windows has what reads films: some editions do not.
fn has_media() -> bool {
    std::thread::spawn(|| Media::start().is_some()).join().unwrap_or(false)
}

/// The colour in the middle, but for what the conversion rounds.
fn colour(picture: &IconBitmap) -> [bool; 3] {
    let px = picture.bgra_premul[picture.bgra_premul.len() / 2 + picture.width as usize / 2];
    [px >> 16 & 0xFF, px >> 8 & 0xFF, px & 0xFF].map(|channel| channel > 0x80)
}

const RED: u32 = 0xE0_1010;
const GREEN: u32 = 0x10_E010;
const BLUE: u32 = 0x10_10E0;

struct Heard(FilmPlayer, std::sync::mpsc::Receiver<()>);

impl Heard {
    fn new() -> Self {
        let (tell, heard) = std::sync::mpsc::channel();
        let player = FilmPlayer::new(move || {
            let _ = tell.send(());
        });
        Self(player, heard)
    }

    fn next(&self) -> Option<Shown> {
        self.1.recv_timeout(Duration::from_secs(10)).ok()?;
        self.0.take()
    }
}

#[test]
fn the_still_picture_skips_a_black_start_and_has_the_films_shape() {
    if !has_media() {
        return;
    }
    let path = film("still", &[0, 0, 0, 0, GREEN, GREEN, GREEN, GREEN]);
    let still = still(&path, (32, 32)).expect("a film that Windows reads");
    assert_eq!((still.picture.width, still.picture.height), (32, 24));
    assert_eq!(still.natural, SIDE);
    assert_eq!(colour(&still.picture), [false, true, false]);
    std::fs::remove_file(&path).expect("it is let go of");
}

#[test]
fn what_is_not_a_film_has_no_picture() {
    let path = std::env::temp_dir().join(format!("mako-film-{}-none.mp4", std::process::id()));
    for bytes in [&b""[..], b"this is no film at all, whatever its name says"] {
        std::fs::write(&path, bytes).expect("a file to test with");
        assert!(still(&path, (64, 64)).is_none());
    }
    let _ = std::fs::remove_file(&path);
    assert!(still(&path, (64, 64)).is_none(), "nor has one that is gone");
}

#[test]
fn a_film_plays_over_and_over_and_its_file_can_be_moved_meanwhile() {
    if !has_media() {
        return;
    }
    let path = film("plays", &[RED, GREEN, BLUE]);
    let mut player = Heard::new();
    player.0.show(Some(Film { path: path.clone(), most: (64, 64) }));
    let mut seen = Vec::new();
    while seen.len() < 7 {
        match player.next() {
            Some(Shown::Picture(picture)) => seen.push(colour(&picture)),
            Some(Shown::Over) => panic!("it ended after {seen:?}"),
            None => {}
        }
        if seen.len() == 2 {
            let moved = path.with_extension("moved.avi");
            std::fs::rename(&path, &moved).expect("renamed while it plays");
            std::fs::remove_file(&moved).expect("deleted while it plays");
        }
    }
    for lit in [[true, false, false], [false, true, false], [false, false, true]] {
        assert!(seen.contains(&lit), "{lit:?} in {seen:?}");
    }
    assert!(seen.windows(2).all(|two| two[0] != two[1]), "each frame once: {seen:?}");
}

#[test]
fn nothing_comes_of_a_film_that_was_left() {
    if !has_media() {
        return;
    }
    let path = film("left", &[RED, GREEN, BLUE]);
    let mut player = Heard::new();
    let wanted = Film { path: path.clone(), most: (64, 64) };
    player.0.show(Some(wanted.clone()));
    player.0.show(None);
    assert!(player.1.recv_timeout(REST + Duration::from_millis(200)).is_err(), "it was only passed over");

    player.0.show(Some(wanted));
    assert!(matches!(player.next(), Some(Shown::Picture(_))));
    player.0.show(None);
    while player.1.try_recv().is_ok() {}
    assert!(player.0.take().is_none());
    assert!(player.1.recv_timeout(Duration::from_millis(300)).is_err(), "it stopped");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn what_cannot_play_says_so() {
    let path = std::env::temp_dir().join(format!("mako-film-{}-gone.mp4", std::process::id()));
    let mut player = Heard::new();
    player.0.show(Some(Film { path, most: (64, 64) }));
    assert!(matches!(player.next(), Some(Shown::Over)));
}

#[test]
fn a_film_keeps_its_pace_and_shows_no_more_than_needed() {
    let ms = Duration::from_millis;
    let start = Instant::now();
    let mut pace = Pace::default();
    assert_eq!(pace.when(ms(2000), start), Some(start), "from wherever it starts");
    assert_eq!(pace.when(ms(2016), start), None, "60 a second: every other one");
    assert_eq!(pace.when(ms(2033), start), Some(start + ms(33)));
    assert_eq!(pace.when(ms(2100), start + ms(200)), Some(start + ms(100)), "a little late is made up for");
    let late = start + ms(900);
    assert_eq!(pace.when(ms(2133), late), Some(late), "after a long wait it goes on from there");
    assert_eq!(pace.when(ms(2166), late), Some(late + ms(33)));
}
