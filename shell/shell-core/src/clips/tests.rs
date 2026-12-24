use super::*;

const NOW: i64 = 1_800_000_000; // 15 January 2027, 08:00 UTC.
const LANG: Language = Language::EnUs;

fn text(words: &str, at: i64) -> Clip {
    Clip {
        id: 0,
        kind: kind_of_text(words),
        text: words.to_string(),
        rich: false,
        count: 0,
        size: None,
        app: None,
        at,
        pinned: false,
        loose_at: 0,
        digest: words.to_string(),
        bytes: words.len() as u64,
    }
}

fn from_app(mut clip: Clip, name: &str) -> Clip {
    clip.app = Some(ClipApp { path: format!(r"C:\Apps\{name}.exe"), name: name.to_string() });
    clip
}

fn shelf_of(words: &[&str]) -> ClipShelf {
    let mut shelf = ClipShelf::default();
    for (index, word) in words.iter().enumerate() {
        shelf.add(text(word, NOW + index as i64), u64::MAX);
    }
    shelf
}

fn words_of(shelf: &ClipShelf) -> Vec<&str> {
    shelf.clips().iter().map(|clip| clip.text.as_str()).collect()
}

#[test]
fn the_same_thing_copied_again_comes_back_to_the_top_as_itself() {
    let mut shelf = shelf_of(&["one", "two", "three"]);
    let one = shelf.clips()[2].id;
    assert!(shelf.pin(one, true, NOW));

    let mut again = from_app(text("one", NOW + 50), "Notes");
    again.rich = true;
    let added = shelf.add(again, u64::MAX);
    assert_eq!(added, Added { id: one, gone: vec![] });
    assert_eq!(words_of(&shelf), ["one", "three", "two"]);
    let clip = shelf.get(one).unwrap();
    assert!(clip.pinned && clip.rich);
    assert_eq!(clip.at, NOW + 50);
    assert_eq!(clip.app.as_ref().unwrap().name, "Notes");
}

#[test]
fn no_number_is_used_twice_even_after_everything_is_gone_and_read_again() {
    let mut shelf = shelf_of(&["one", "two"]);
    let last = shelf.clips()[0].id;
    shelf.clear_all();
    let raw = serde_json::to_string(&shelf).unwrap();
    let mut shelf: ClipShelf = serde_json::from_str(&raw).unwrap();
    assert!(shelf.add(text("three", NOW), u64::MAX).id > last);
}

#[test]
fn the_oldest_leave_to_make_room_and_the_pinned_and_the_newest_stay() {
    let mut shelf = shelf_of(&["pinned", "old", "mid"]);
    let pinned = shelf.clips()[2].id;
    let old = shelf.clips()[1].id;
    shelf.pin(pinned, true, NOW);
    // "pinned" + "mid" + "new" are 12 bytes.
    let added = shelf.add(text("new", NOW + 9), 12);
    assert_eq!(added.gone, [old]);
    assert_eq!(words_of(&shelf), ["new", "mid", "pinned"]);
    // One that is larger than all the room is still there to paste.
    shelf.add(text("far too large", NOW + 10), 12);
    assert_eq!(words_of(&shelf), ["far too large", "pinned"]);

    let mut full = ClipShelf::default();
    for index in 0..MAX_CLIPS + 5 {
        full.add(text(&format!("number {index}"), NOW), u64::MAX);
    }
    assert_eq!(full.clips().len(), MAX_CLIPS);
    assert_eq!(full.clips()[0].text, format!("number {}", MAX_CLIPS + 4));
}

#[test]
fn copies_leave_in_their_time_and_what_is_pinned_does_not() {
    let mut shelf = shelf_of(&["one", "two", "three"]);
    let one = shelf.clips()[2].id;
    let two = shelf.clips()[1].id;
    shelf.pin(one, true, NOW);
    let keep = ClipKeep::HalfHour;
    assert_eq!(shelf.next_to_expire(keep), Some(NOW + 1 + 1800));
    assert!(shelf.expire(keep, NOW + 1800).is_empty());
    assert_eq!(shelf.expire(keep, NOW + 1 + 1800), [two]);
    assert_eq!(words_of(&shelf), ["three", "one"]);
    shelf.expire(keep, NOW + 99_999);
    assert_eq!(words_of(&shelf), ["one"]);
    assert_eq!(shelf.next_to_expire(keep), None);

    // Let loose long after it was copied, it has its time again before it leaves.
    let later = NOW + 99_999;
    assert!(shelf.pin(one, false, later));
    assert_eq!(shelf.next_to_expire(keep), Some(later + 1800));
    assert!(shelf.expire(keep, later + 1799).is_empty());
    assert_eq!(shelf.expire(keep, later + 1800), [one]);
}

#[test]
fn clearing_leaves_what_is_pinned_and_pins_have_a_limit() {
    let mut shelf = shelf_of(&["one", "two", "three"]);
    let two = shelf.clips()[1].id;
    assert!(shelf.pin(two, true, NOW));
    assert!(!shelf.pin(two, true, NOW), "it already was");
    assert_eq!(shelf.clear().len(), 2);
    assert_eq!(words_of(&shelf), ["two"]);
    assert!(shelf.pin(two, false, NOW));
    assert!(shelf.remove(two).is_some() && shelf.remove(two).is_none());

    let mut shelf = ClipShelf::default();
    for index in 0..=MAX_PINNED_CLIPS {
        let id = shelf.add(text(&format!("number {index}"), NOW), u64::MAX).id;
        assert_eq!(shelf.pin(id, true, NOW), index < MAX_PINNED_CLIPS);
    }
    assert!(!shelf.can_pin());
}

#[test]
fn a_web_address_alone_is_a_link() {
    for link in ["https://example.com/a?b=c", " HTTP://Example.com\r\n", "www.example.com", "mailto:a@example.com"] {
        assert_eq!(kind_of_text(link), ClipKind::Link, "{link}");
    }
    for words in ["see https://example.com", "https://example.com and more", "https://", "example.com", "ação: não"] {
        assert_eq!(kind_of_text(words), ClipKind::Text, "{words}");
    }
}

#[test]
fn the_start_of_a_text_never_breaks_a_letter() {
    assert_eq!(head_of_text("short"), "short");
    let long = "é".repeat(CLIP_HEAD_BYTES);
    let odd = format!("x{long}");
    assert_eq!(head_of_text(&long).len(), CLIP_HEAD_BYTES);
    assert_eq!(head_of_text(&odd).len(), CLIP_HEAD_BYTES - 1);

    let files: Vec<String> = (0..500).map(|index| format!(r"C:\folder\file {index:03}.txt")).collect();
    let head = head_of_files(&files);
    assert!(head.len() <= CLIP_HEAD_BYTES && head.lines().count() > 100);
    assert!(head.lines().zip(&files).all(|(line, file)| line == file));
    assert_eq!(head_of_files(&files[..2]), "C:\\folder\\file 000.txt\nC:\\folder\\file 001.txt");
}

#[test]
fn contents_go_to_bytes_and_back_and_damaged_ones_are_refused() {
    let contents = ClipContents {
        text: Some("olá \u{1F600}".to_string()),
        html: Some(b"Version:0.9\0<b>x</b>".to_vec()),
        rtf: Some(vec![]),
        png: Some(vec![0x89, 0, 255]),
        files: vec![r"C:\a b\ção.txt".to_string(), r"D:\c".to_string()],
    };
    let bytes = contents.to_bytes();
    assert_eq!(ClipContents::from_bytes(&bytes), Some(contents.clone()));
    assert_eq!(contents.plain().as_deref(), Some("olá \u{1F600}"));
    for cut in [0, 3, 5, 12, bytes.len() - 1] {
        assert_eq!(ClipContents::from_bytes(&bytes[..cut]), None, "cut at {cut}");
    }
    let mut huge = b"MKC1T".to_vec();
    huge.extend_from_slice(&u64::MAX.to_le_bytes());
    assert_eq!(ClipContents::from_bytes(&huge), None);

    let files = ClipContents { files: contents.files, ..Default::default() };
    assert_eq!(files.plain().as_deref(), Some("C:\\a b\\ção.txt\r\nD:\\c"));
    assert_eq!(ClipContents { png: Some(vec![1]), ..Default::default() }.plain(), None);
}

#[test]
fn the_list_has_the_pinned_first_and_then_the_days() {
    const HOUR: i64 = 3600;
    let mut shelf = ClipShelf::default();
    for (words, hours) in [("last week", 170), ("yesterday", 24), ("this morning", 3), ("ahead", -1)] {
        shelf.add(text(words, NOW - hours * HOUR), u64::MAX);
    }
    let pinned = shelf.add(text("kept", NOW - 400 * HOUR), u64::MAX).id;
    shelf.pin(pinned, true, NOW);

    let listed = |offset: i64| -> Vec<(ClipSection, Vec<String>)> {
        arrange_clips(shelf.clips(), "", NOW, offset, LANG)
            .into_iter()
            .map(|(section, clips)| (section, clips.iter().map(|clip| clip.text.clone()).collect()))
            .collect()
    };
    let words = |all: &[&str]| all.iter().map(|word| word.to_string()).collect::<Vec<_>>();
    assert_eq!(
        listed(0),
        [
            (ClipSection::Pinned, words(&["kept"])),
            (ClipSection::Today, words(&["ahead", "this morning"])),
            (ClipSection::Yesterday, words(&["yesterday"])),
            (ClipSection::Earlier, words(&["last week"])),
        ]
    );
    // Six hours west it is 02:00: three hours ago was still the day before.
    let west = listed(-6 * HOUR);
    assert_eq!(west[1], (ClipSection::Today, words(&["ahead"])));
    assert_eq!(west[2], (ClipSection::Yesterday, words(&["this morning", "yesterday"])));
}

#[test]
fn the_search_reads_the_text_the_app_and_the_kind_without_accents() {
    let mut shelf = ClipShelf::default();
    shelf.add(from_app(text("Reunião às 15h", NOW), "Notes"), u64::MAX);
    shelf.add(from_app(text("https://example.com", NOW), "Sonari"), u64::MAX);
    let mut image = text("", NOW);
    image.kind = ClipKind::Image;
    image.digest = "image".to_string();
    shelf.add(image, u64::MAX);
    let found = |query: &str, lang| -> usize {
        arrange_clips(shelf.clips(), query, NOW, 0, lang).iter().map(|(_, clips)| clips.len()).sum()
    };
    assert_eq!(found("  ", LANG), 3);
    assert_eq!(found("reuniao 15", LANG), 1);
    assert_eq!(found("REUNIÃO notes", LANG), 1);
    assert_eq!(found("sonari", LANG), 1);
    assert_eq!(found("image", LANG), 1);
    assert_eq!(found("imagem", Language::PtBr), 1);
    assert_eq!(found("reuniao sonari", LANG), 0);
}

#[test]
fn a_copy_is_called_by_what_tells_it_apart() {
    assert_eq!(clip_title(&text("  one\r\n\ttwo ", NOW), LANG), "one two");
    assert_eq!(clip_title(&text("https://www.example.com/a/", NOW), LANG), "example.com/a");
    let mut files = text("C:\\a b\\one.txt\nD:\\folder\\", NOW);
    files.kind = ClipKind::Files;
    files.count = 2;
    assert_eq!(clip_title(&files, LANG), "one.txt, folder");
    assert_eq!(clip_kind_name(&files, ui_strings(LANG)), "Files");
    files.text = r"C:\one.txt".to_string();
    files.count = 1;
    assert_eq!(clip_kind_name(&files, ui_strings(LANG)), "File");
    assert_eq!(file_name_of(r"D:\"), "D:");
}

#[test]
fn when_it_was_copied_reads_as_people_say_it() {
    let when = |ago: i64, lang| clip_when(NOW - ago, NOW, 0, true, lang);
    assert_eq!(when(-5, LANG), "now");
    assert_eq!(when(59, LANG), "now");
    assert_eq!(when(5 * 60 + 30, LANG), "5 min ago");
    assert_eq!(when(3 * 3600, LANG), "05:00");
    assert_eq!(when(24 * 3600, LANG), "08:00");
    assert_eq!(when(5 * 24 * 3600, LANG), "Jan 10");
    assert_eq!(when(5 * 24 * 3600, Language::PtBr), "10 jan");
    assert_eq!(clip_when(NOW - 7200, NOW, -3 * 3600, false, LANG), "3:00 AM");
}
