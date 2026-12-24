//! Favorites: pages and folders of pages, in the order their user keeps them. The first level is
//! what the Favorites bar shows.
//!
//! Each has a number of its own, kept in the library's file: what is on screen, dragged or open
//! goes by it, so that a change made meanwhile (in another window too) never hits the wrong one.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use super::display_address;
use super::library::{Library, is_remembered, page_key};

/// The first level, where a folder's number is asked for.
pub const TOP: u64 = 0;
/// How deep folders go. The file they are kept in is read to a limit too, far past this.
pub const MOST_DEPTH: usize = 16;

/// A saved page, or a folder of them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bookmark {
    pub title: String,
    /// Empty for a folder.
    pub url: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub id: u64,
    /// What a folder holds; none for a page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<Bookmark>>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Bookmark {
    pub fn page(title: &str, url: &str) -> Self {
        Self {
            title: title.trim().to_string(),
            url: url.to_string(),
            ..Self::default()
        }
    }

    pub fn folder(title: &str, items: Vec<Bookmark>) -> Self {
        Self {
            title: title.trim().to_string(),
            items: Some(items),
            ..Self::default()
        }
    }

    pub fn is_folder(&self) -> bool {
        self.items.is_some()
    }

    /// What a folder holds; nothing for a page.
    pub fn items(&self) -> &[Bookmark] {
        self.items.as_deref().unwrap_or_default()
    }

    /// Its name: the title, else the site.
    pub fn label(&self) -> String {
        if self.title.trim().is_empty() && !self.is_folder() {
            display_address(&self.url)
        } else {
            self.title.trim().to_string()
        }
    }

    /// Every page in it, its folders' too, in order (itself, for a page).
    pub fn pages(&self) -> Vec<&Bookmark> {
        let mut out = Vec::new();
        gather(std::slice::from_ref(self), &mut out);
        out
    }

    /// How many folders deep it is: 0 for a page, 1 for a folder of pages.
    fn height(&self) -> usize {
        self.items.as_ref().map_or(0, |items| 1 + items.iter().map(Bookmark::height).max().unwrap_or(0))
    }
}

/// Between what a folder shows: before its item `at` (its count: at the end). `folder` is
/// [`TOP`] for the first level.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub folder: u64,
    pub at: usize,
}

/// A favorite taken out, with where it was: what putting it back needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Removed {
    pub item: Bookmark,
    pub place: Place,
}

/// A folder in the list of all of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderLine {
    pub id: u64,
    /// 0 for one of the first level.
    pub depth: usize,
    pub title: String,
}

fn gather<'a>(items: &'a [Bookmark], out: &mut Vec<&'a Bookmark>) {
    for item in items {
        match &item.items {
            Some(inner) => gather(inner, out),
            None => out.push(item),
        }
    }
}

fn find(items: &[Bookmark], id: u64) -> Option<&Bookmark> {
    items.iter().find_map(|b| if b.id == id { Some(b) } else { find(b.items(), id) })
}

fn find_mut(items: &mut [Bookmark], id: u64) -> Option<&mut Bookmark> {
    for item in items {
        if item.id == id {
            return Some(item);
        }
        if let Some(found) = item.items.as_mut().and_then(|inner| find_mut(inner, id)) {
            return Some(found);
        }
    }
    None
}

/// The folders holding `id`, the outermost first.
fn path_to(items: &[Bookmark], id: u64, path: &mut Vec<u64>) -> bool {
    for item in items {
        if item.id == id {
            return true;
        }
        if item.is_folder() {
            path.push(item.id);
            if path_to(item.items(), id, path) {
                return true;
            }
            path.pop();
        }
    }
    false
}

fn highest(items: &[Bookmark]) -> u64 {
    items.iter().map(|b| b.id.max(highest(b.items()))).max().unwrap_or(0)
}

/// Gives a number to each that has none, or one another has.
fn number(items: &mut [Bookmark], seen: &mut HashSet<u64>, next: &mut u64) {
    for item in items {
        if item.id == TOP || !seen.insert(item.id) {
            *next += 1;
            item.id = *next;
            seen.insert(item.id);
        }
        if let Some(inner) = item.items.as_mut() {
            item.url.clear();
            number(inner, seen, next);
        }
    }
}

/// Takes `items` into `list`: pages not `known`, folders joined with the one of the same name.
/// Returns how many pages came.
fn take(list: &mut Vec<Bookmark>, items: Vec<Bookmark>, known: &mut HashSet<String>, depth: usize) -> usize {
    let mut taken = 0;
    for item in items {
        let Some(inner) = item.items else {
            if is_remembered(&item.url) && known.insert(page_key(&item.url)) {
                list.push(Bookmark::page(&item.title, &item.url));
                taken += 1;
            }
            continue;
        };
        if depth >= MOST_DEPTH || item.title.trim().is_empty() {
            taken += take(list, inner, known, depth);
            continue;
        }
        let name = item.title.trim().to_lowercase();
        let same = list.iter().position(|b| b.is_folder() && b.title.to_lowercase() == name);
        if let Some(into) = same.and_then(|at| list[at].items.as_mut()) {
            taken += take(into, inner, known, depth + 1);
        } else {
            let mut held = Vec::new();
            let came = take(&mut held, inner, known, depth + 1);
            if came > 0 {
                list.push(Bookmark::folder(&item.title, held));
                taken += came;
            }
        }
    }
    taken
}

impl Library {
    /// Numbers the favorites that have none: read from an older file, or just brought in.
    pub(super) fn tidy_favorites(&mut self) {
        let mut next = highest(&self.favorites);
        number(&mut self.favorites, &mut HashSet::new(), &mut next);
    }

    pub fn favorite(&self, id: u64) -> Option<&Bookmark> {
        (id != TOP).then(|| find(&self.favorites, id)).flatten()
    }

    /// What `folder` holds ([`TOP`]: the first level). None when there is no such folder.
    pub fn favorites_in(&self, folder: u64) -> Option<&[Bookmark]> {
        if folder == TOP {
            return Some(&self.favorites);
        }
        self.favorite(folder)?.items.as_deref()
    }

    fn favorites_in_mut(&mut self, folder: u64) -> Option<&mut Vec<Bookmark>> {
        if folder == TOP {
            return Some(&mut self.favorites);
        }
        find_mut(&mut self.favorites, folder)?.items.as_mut()
    }

    /// The folders `id` is in, the outermost first; none for one of the first level.
    pub fn favorite_path(&self, id: u64) -> Vec<u64> {
        let mut path = Vec::new();
        path_to(&self.favorites, id, &mut path);
        path
    }

    pub fn favorite_place(&self, id: u64) -> Option<Place> {
        self.favorite(id)?;
        let folder = self.favorite_path(id).last().copied().unwrap_or(TOP);
        let at = self.favorites_in(folder)?.iter().position(|b| b.id == id)?;
        Some(Place { folder, at })
    }

    /// Every page of the favorites, whatever folder it is in.
    pub fn favorite_pages(&self) -> Vec<&Bookmark> {
        let mut out = Vec::new();
        gather(&self.favorites, &mut out);
        out
    }

    /// The favorite that is this page, the first when there are more.
    pub fn favorite_of(&self, url: &str) -> Option<&Bookmark> {
        let key = page_key(url);
        self.favorite_pages().into_iter().find(|b| page_key(&b.url) == key)
    }

    pub fn is_favorite(&self, url: &str) -> bool {
        self.favorite_of(url).is_some()
    }

    /// What [`page_key`] says of every favorite: to ask about many pages at once.
    pub fn favorite_keys(&self) -> HashSet<String> {
        self.favorite_pages().iter().map(|b| page_key(&b.url)).collect()
    }

    /// Every folder, each under the one it is in.
    pub fn favorite_folders(&self) -> Vec<FolderLine> {
        fn walk(items: &[Bookmark], depth: usize, out: &mut Vec<FolderLine>) {
            for item in items.iter().filter(|b| b.is_folder()) {
                out.push(FolderLine { id: item.id, depth, title: item.label() });
                walk(item.items(), depth + 1, out);
            }
        }
        let mut out = Vec::new();
        walk(&self.favorites, 0, &mut out);
        out
    }

    /// Whether `item` fits in `folder`: folders go only so deep.
    fn fits(&self, item: &Bookmark, folder: u64) -> bool {
        let depth = if folder == TOP { 0 } else { self.favorite_path(folder).len() + 1 };
        depth + item.height() <= MOST_DEPTH
    }

    /// Puts `item` at `place` (at the end, past it) and returns its number. None when the folder
    /// is gone, or too deep.
    pub fn add_favorite(&mut self, mut item: Bookmark, place: Place) -> Option<u64> {
        if !item.is_folder() && !is_remembered(&item.url) || !self.fits(&item, place.folder) {
            return None;
        }
        let mut seen = HashSet::new();
        let mut next = highest(&self.favorites).max(highest(std::slice::from_ref(&item)));
        // One put back keeps its number while nobody else has it.
        fn numbers(items: &[Bookmark], out: &mut HashSet<u64>) {
            for item in items {
                out.insert(item.id);
                numbers(item.items(), out);
            }
        }
        numbers(&self.favorites, &mut seen);
        number(std::slice::from_mut(&mut item), &mut seen, &mut next);
        let id = item.id;
        let list = self.favorites_in_mut(place.folder)?;
        list.insert(place.at.min(list.len()), item);
        Some(id)
    }

    /// Adds `url` to Favorites, at the end, or takes it out when it is there. Returns whether it
    /// is now one.
    pub fn toggle_favorite(&mut self, url: &str, title: &str) -> bool {
        if let Some(id) = self.favorite_of(url).map(|b| b.id) {
            self.remove_favorite(id);
            return false;
        }
        self.add_favorite(Bookmark::page(title, url), Place { folder: TOP, at: usize::MAX }).is_some()
    }

    /// Gives `id` another name and, for a page, another address (when `url` is one).
    pub fn edit_favorite(&mut self, id: u64, title: &str, url: &str) -> bool {
        let Some(item) = find_mut(&mut self.favorites, id).filter(|_| id != TOP) else {
            return false;
        };
        let before = item.clone();
        if !item.is_folder() {
            item.title = title.trim().to_string();
            if is_remembered(url) {
                item.url = url.to_string();
            }
        } else if !title.trim().is_empty() {
            item.title = title.trim().to_string();
        }
        *item != before
    }

    pub fn remove_favorite(&mut self, id: u64) -> Option<Removed> {
        let place = self.favorite_place(id)?;
        let item = self.favorites_in_mut(place.folder)?.remove(place.at);
        Some(Removed { item, place })
    }

    /// Puts back what was taken out: where it was, or at the end of the first level when its
    /// folder went too.
    pub fn restore_favorite(&mut self, removed: Removed) -> Option<u64> {
        let Removed { item, mut place } = removed;
        if self.favorites_in(place.folder).is_none() {
            place = Place { folder: TOP, at: usize::MAX };
        }
        self.add_favorite(item, place)
    }

    /// Moves `id` to `place`, as the lists are before the move. A folder does not go into
    /// itself, nor past how deep folders go.
    pub fn move_favorite(&mut self, id: u64, to: Place) -> bool {
        let Some(from) = self.favorite_place(id) else {
            return false;
        };
        let into_itself = to.folder == id || self.favorite_path(to.folder).contains(&id);
        let Some(room) = self.favorites_in(to.folder).map(<[Bookmark]>::len) else {
            return false;
        };
        let mut at = to.at.min(room);
        if from.folder == to.folder && from.at < at {
            at -= 1;
        }
        let stays = from.folder == to.folder && from.at == at;
        if into_itself || stays || !self.favorite(id).is_some_and(|item| self.fits(item, to.folder)) {
            return false;
        }
        let Some(item) = self.favorites_in_mut(from.folder).map(|list| list.remove(from.at)) else {
            return false;
        };
        if let Some(list) = self.favorites_in_mut(to.folder) {
            list.insert(at.min(list.len()), item);
        }
        true
    }

    /// Puts what `folder` holds in order: folders first, then by name.
    pub fn sort_favorites(&mut self, folder: u64) -> bool {
        let Some(list) = self.favorites_in_mut(folder) else {
            return false;
        };
        let before: Vec<u64> = list.iter().map(|b| b.id).collect();
        list.sort_by_cached_key(|b| (!b.is_folder(), b.label().to_lowercase()));
        list.iter().map(|b| b.id).ne(before)
    }

    /// Takes in favorites from elsewhere: pages Sonari does not have yet, folders joined with
    /// those of the same name. Returns how many pages came.
    pub fn take_favorites(&mut self, items: Vec<Bookmark>) -> usize {
        let mut known = self.favorite_keys();
        let taken = take(&mut self.favorites, items, &mut known, 0);
        self.tidy_favorites();
        taken
    }

    /// The favorites whose name or address has every word of `query`, folders too, each with the
    /// names of the folders it is in.
    pub fn search_favorites(&self, query: &str) -> Vec<(&Bookmark, String)> {
        fn walk<'a>(items: &'a [Bookmark], words: &[String], inside: &str, out: &mut Vec<(&'a Bookmark, String)>) {
            for item in items {
                let hay = format!("{} {}", item.title, item.url).to_lowercase();
                if words.iter().all(|w| hay.contains(w.as_str())) {
                    out.push((item, inside.to_string()));
                }
                if item.is_folder() {
                    let path = if inside.is_empty() { item.label() } else { format!("{inside} \u{203A} {}", item.label()) };
                    walk(item.items(), words, &path, out);
                }
            }
        }
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut out = Vec::new();
        walk(&self.favorites, &words, "", &mut out);
        out
    }

    /// The favorites as the bookmarks HTML file every browser reads, called `title`.
    pub fn favorites_html(&self, title: &str) -> String {
        fn escape(text: &str) -> String {
            text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
        }
        fn walk(items: &[Bookmark], depth: usize, out: &mut String) {
            let pad = "    ".repeat(depth);
            for item in items {
                if item.is_folder() {
                    out.push_str(&format!("{pad}<DT><H3>{}</H3>\r\n{pad}<DL><p>\r\n", escape(&item.label())));
                    walk(item.items(), depth + 1, out);
                    out.push_str(&format!("{pad}</DL><p>\r\n"));
                } else {
                    out.push_str(&format!("{pad}<DT><A HREF=\"{}\">{}</A>\r\n", escape(&item.url), escape(&item.label())));
                }
            }
        }
        let title = escape(title);
        let mut out = format!(
            "<!DOCTYPE NETSCAPE-Bookmark-file-1>\r\n<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\r\n<TITLE>{title}</TITLE>\r\n<H1>{title}</H1>\r\n<DL><p>\r\n"
        );
        walk(&self.favorites, 1, &mut out);
        out.push_str("</DL><p>\r\n");
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// GitHub, Dev { Rust, Docs { MDN } }, News.
    fn library() -> Library {
        let mut lib = Library {
            favorites: vec![
                Bookmark::page("GitHub", "https://github.com/"),
                Bookmark::folder(
                    "Dev",
                    vec![
                        Bookmark::page("Rust", "https://rust-lang.org"),
                        Bookmark::folder("Docs", vec![Bookmark::page("MDN", "https://developer.mozilla.org")]),
                    ],
                ),
                Bookmark::page("", "https://news.com/today"),
            ],
            ..Library::default()
        };
        lib.tidy_favorites();
        lib
    }

    fn id(lib: &Library, name: &str) -> u64 {
        lib.search_favorites(name).first().expect("there").0.id
    }

    fn names(lib: &Library, folder: u64) -> Vec<String> {
        lib.favorites_in(folder).expect("a folder").iter().map(Bookmark::label).collect()
    }

    #[test]
    fn a_file_from_before_folders_loads_and_gets_its_numbers() {
        let old = r#"{"favorites":[{"title":"A","url":"https://a.com"},{"title":"B","url":"https://b.com"}]}"#;
        let lib = Library::from_json(old).unwrap();
        let ids: Vec<u64> = lib.favorites.iter().map(|b| b.id).collect();
        assert_eq!(ids, [1, 2]);
        assert!(lib.favorites.iter().all(|b| !b.is_folder()));
        let again = Library::from_json(&library().to_json().unwrap()).unwrap();
        assert_eq!(again.favorites, library().favorites, "folders and numbers come back as they were");
        // A page has no `items`, and a folder still has a `url`: an older Sonari reads the file.
        let json = serde_json::to_string(&library().favorites).unwrap();
        assert_eq!(json.matches("\"items\"").count(), 2);
        assert_eq!(json.matches("\"url\"").count(), 6);
    }

    #[test]
    fn numbers_are_never_shared() {
        let mut lib = library();
        lib.favorites[2].id = lib.favorites[0].id;
        lib.tidy_favorites();
        let mut ids: Vec<u64> = Vec::new();
        fn all(items: &[Bookmark], out: &mut Vec<u64>) {
            for b in items {
                out.push(b.id);
                all(b.items(), out);
            }
        }
        all(&lib.favorites, &mut ids);
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!((ids.len(), count), (6, 6));
        assert!(!ids.contains(&TOP));
    }

    #[test]
    fn a_page_in_a_folder_is_a_favorite_as_any_other() {
        let mut lib = library();
        assert!(lib.is_favorite("https://developer.mozilla.org/"));
        assert_eq!(lib.favorite_pages().len(), 4);
        let docs = id(&lib, "docs");
        assert_eq!(lib.favorite_path(id(&lib, "mdn")), [id(&lib, "dev"), docs]);
        assert!(!lib.toggle_favorite("https://developer.mozilla.org", ""), "it goes, from inside its folder");
        assert!(lib.favorites_in(docs).unwrap().is_empty(), "the folder stays");
        assert!(lib.toggle_favorite("https://new.com", "New"));
        assert_eq!(lib.favorites.last().unwrap().title, "New");
        assert!(!lib.toggle_favorite("about:blank", ""));
    }

    #[test]
    fn moving_goes_by_the_lists_as_they_are_shown() {
        let mut lib = library();
        let (github, news, dev) = (id(&lib, "github"), id(&lib, "news"), id(&lib, "dev"));
        assert!(!lib.move_favorite(github, Place { folder: TOP, at: 0 }), "before itself: nothing");
        assert!(!lib.move_favorite(github, Place { folder: TOP, at: 1 }), "after itself: nothing");
        assert!(lib.move_favorite(github, Place { folder: TOP, at: 3 }));
        assert_eq!(names(&lib, TOP), ["Dev", "news.com", "GitHub"]);
        assert!(lib.move_favorite(news, Place { folder: dev, at: 0 }));
        assert_eq!(names(&lib, dev), ["news.com", "Rust", "Docs"]);
        assert!(lib.move_favorite(news, Place { folder: TOP, at: 0 }), "and out again");
        assert_eq!(names(&lib, TOP), ["news.com", "Dev", "GitHub"]);
        assert!(!lib.move_favorite(999, Place::default()));
        assert!(!lib.move_favorite(news, Place { folder: 999, at: 0 }), "a folder that is gone");
        assert!(!lib.move_favorite(news, Place { folder: github, at: 0 }), "a page is no folder");
        assert_eq!(names(&lib, TOP).len(), 3, "nothing was lost");
    }

    #[test]
    fn a_folder_never_goes_into_itself_nor_too_deep() {
        let mut lib = library();
        let (dev, docs) = (id(&lib, "dev"), id(&lib, "docs"));
        assert!(!lib.move_favorite(dev, Place { folder: dev, at: 0 }));
        assert!(!lib.move_favorite(dev, Place { folder: docs, at: 0 }));
        let mut into = docs;
        let mut made = 0;
        while let Some(next) = lib.add_favorite(Bookmark::folder("deeper", vec![]), Place { folder: into, at: 0 }) {
            into = next;
            made += 1;
            assert!(made < 100, "it ends");
        }
        assert_eq!(made, MOST_DEPTH - 2);
        assert!(lib.add_favorite(Bookmark::page("P", "https://p.com"), Place { folder: into, at: 0 }).is_some(), "a page still fits");
        let other = lib.add_favorite(Bookmark::folder("Other", vec![Bookmark::folder("In", vec![])]), Place::default()).unwrap();
        assert!(!lib.move_favorite(other, Place { folder: into, at: 0 }));
        assert!(Library::from_json(&lib.to_json().unwrap()).is_some(), "the deepest file still loads");
    }

    #[test]
    fn what_was_taken_out_goes_back_where_it_was() {
        let mut lib = library();
        let before = lib.favorites.clone();
        let (dev, docs) = (id(&lib, "dev"), id(&lib, "docs"));
        let gone = lib.remove_favorite(docs).unwrap();
        assert!(!lib.is_favorite("https://developer.mozilla.org"));
        assert_eq!(lib.restore_favorite(gone), Some(docs));
        assert_eq!(lib.favorites, before);
        let page = lib.remove_favorite(docs).unwrap();
        lib.remove_favorite(dev);
        lib.restore_favorite(page);
        assert_eq!(names(&lib, TOP), ["GitHub", "news.com", "Docs"], "its folder went: at the end");
        assert_eq!(lib.remove_favorite(999), None);
        assert_eq!(lib.remove_favorite(TOP), None);
    }

    #[test]
    fn editing_changes_the_name_and_a_pages_address() {
        let mut lib = library();
        let (rust, dev) = (id(&lib, "rust"), id(&lib, "dev"));
        assert!(lib.edit_favorite(rust, " Rust! ", "https://www.rust-lang.org/learn"));
        let b = lib.favorite(rust).unwrap();
        assert_eq!((b.title.as_str(), b.url.as_str()), ("Rust!", "https://www.rust-lang.org/learn"));
        assert!(!lib.edit_favorite(rust, "Rust!", ""), "no address: the one it has stays");
        assert!(lib.edit_favorite(dev, "Code", "https://x.com"));
        assert_eq!(lib.favorite(dev).unwrap().url, "", "a folder has none");
        assert!(!lib.edit_favorite(dev, "  ", ""), "a folder keeps a name");
    }

    #[test]
    fn sorting_puts_folders_first() {
        let mut lib = library();
        assert!(lib.sort_favorites(TOP));
        assert_eq!(names(&lib, TOP), ["Dev", "GitHub", "news.com"]);
        assert!(!lib.sort_favorites(TOP), "already in order");
        let dev = id(&lib, "dev");
        assert!(lib.sort_favorites(dev));
        assert_eq!(names(&lib, dev), ["Docs", "Rust"]);
    }

    #[test]
    fn what_comes_from_elsewhere_joins_folders_and_repeats_nothing() {
        let mut lib = library();
        let theirs = || {
            vec![
                Bookmark::page("GitHub again", "https://github.com"),
                Bookmark::folder(
                    "dev",
                    vec![Bookmark::page("Crates", "https://crates.io"), Bookmark::page("Rust", "https://rust-lang.org/")],
                ),
                Bookmark::folder("Empty", vec![Bookmark::page("GitHub", "https://github.com/")]),
                Bookmark::folder("Games", vec![Bookmark::folder("Old", vec![Bookmark::page("Doom", "https://doom.com")])]),
            ]
        };
        assert_eq!(lib.take_favorites(theirs()), 2);
        assert_eq!(names(&lib, TOP), ["GitHub", "Dev", "news.com", "Games"]);
        assert_eq!(names(&lib, id(&lib, "dev")), ["Rust", "Docs", "Crates"]);
        assert_eq!(lib.take_favorites(theirs()), 0, "a second time brings nothing");
        assert!(lib.favorite(id(&lib, "doom")).is_some(), "each has its number");
    }

    #[test]
    fn the_search_goes_into_folders_and_says_where() {
        let lib = library();
        let got = lib.search_favorites("mozilla mdn");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1, "Dev \u{203A} Docs");
        assert_eq!(lib.search_favorites("d").len(), 4, "Dev, Docs, MDN and news.com/today");
        assert!(lib.search_favorites("nothing").is_empty());
    }

    #[test]
    fn the_file_for_other_browsers_reads_back_the_same() {
        let mut lib = library();
        lib.add_favorite(Bookmark::page("A & \"B\" <C>", "https://a.com/?x=1&y=2"), Place { folder: TOP, at: 9 });
        let html = lib.favorites_html("Favorites");
        let mut back = Library::default();
        assert_eq!(back.take_favorites(super::super::import::html_bookmarks(&html)), 5);
        let shape = |lib: &Library| {
            lib.search_favorites("").iter().map(|(b, at)| (b.label(), b.url.clone(), at.clone())).collect::<Vec<_>>()
        };
        assert_eq!(shape(&back), shape(&lib));
    }
}
