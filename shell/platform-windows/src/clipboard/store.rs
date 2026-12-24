//! The copies Mako keeps for Win+V, between the thread that hears of them and those that show,
//! paste and delete them.
//!
//! What anyone asks is done at once in memory; the files follow in [`ClipStore::settle`], which
//! only the listener's thread calls. Until then, or if the disk refuses, a copy is in memory.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use shell_core::{
    Clip, ClipApp, ClipContents, ClipKind, ClipShelf, ClipboardPreferences, IconBitmap,
    head_of_files, head_of_text,
};

use super::formats::Taken;
use super::picture::{self, Picture};
use super::vault::{Part, Vault};

/// All the room there is on the disk, and in memory when the copies are not to be there.
const MOST_ON_DISK: u64 = 256 << 20;
const MOST_IN_MEMORY: u64 = 64 << 20;

pub(crate) type Told = Box<dyn Fn() + Send>;

/// A handle to the copies: every clone is of the same ones.
#[derive(Clone)]
pub struct ClipStore(Arc<Inner>);

struct Inner {
    state: Mutex<State>,
    vault: Option<Vault>,
    /// Told that the list is another one.
    /// Each with the number it was given.
    told: Mutex<Vec<(u64, Told)>>,
    /// How many times the list became another one.
    changes: AtomicU64,
    /// Asks the listener's thread for a [`ClipStore::settle`].
    poke: Mutex<Option<Told>>,
}

struct State {
    rules: ClipboardPreferences,
    shelf: ClipShelf,
    /// What is not in a file, or not yet.
    here: HashMap<u64, Held>,
    /// Copies that left and whose files are still there.
    gone: Vec<u64>,
    /// The list on the disk is an older one.
    stale: bool,
    on_disk: bool,
}

#[derive(Clone)]
struct Held {
    contents: Arc<Vec<u8>>,
    thumb: Option<Arc<Vec<u8>>>,
}

impl Held {
    fn bytes(&self) -> u64 {
        (self.contents.len() + self.thumb.as_ref().map_or(0, |thumb| thumb.len())) as u64
    }
}

impl State {
    fn wants_disk(&self) -> bool {
        self.rules.win_v && self.rules.across_restarts
    }

    fn room(&self) -> u64 {
        if self.wants_disk() { MOST_ON_DISK } else { MOST_IN_MEMORY }
    }

    /// Lets go of these for good.
    fn leave(&mut self, gone: Vec<u64>) -> bool {
        for id in &gone {
            self.here.remove(id);
        }
        let any = !gone.is_empty();
        self.stale |= any;
        self.gone.extend(gone);
        any
    }

    fn expire(&mut self, now: i64) -> bool {
        let gone = self.shelf.expire(self.rules.keep, now);
        self.leave(gone)
    }
}

pub(crate) fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs() as i64)
}

fn digest_of(kind: ClipKind, taken: &Taken) -> String {
    let mut hash = Sha256::new();
    hash.update([kind as u8]);
    let contents = &taken.contents;
    if let Some(text) = &contents.text {
        hash.update(text.as_bytes());
    }
    for file in &contents.files {
        hash.update(file.as_bytes());
        hash.update([0]);
    }
    for picture in [&contents.png, &taken.dib].into_iter().flatten() {
        hash.update(picture);
    }
    hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

impl ClipStore {
    pub(crate) fn new(rules: ClipboardPreferences, vault: Option<Vault>) -> Self {
        Self(Arc::new(Inner {
            state: Mutex::new(State {
                rules,
                shelf: ClipShelf::default(),
                here: HashMap::new(),
                gone: Vec::new(),
                stale: false,
                on_disk: false,
            }),
            vault,
            told: Mutex::default(),
            changes: AtomicU64::new(0),
            poke: Mutex::default(),
        }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn poke_with(&self, poke: Option<Told>) {
        *self.0.poke.lock().unwrap_or_else(PoisonError::into_inner) = poke;
    }

    /// `told` runs whenever the list changes, on the thread that changed it, until
    /// [`Self::tell_no_more`] is given the number this returns.
    pub(crate) fn on_change(&self, told: Told) -> u64 {
        let mut all = self.0.told.lock().unwrap_or_else(PoisonError::into_inner);
        let number = all.last().map_or(0, |(number, _)| number + 1);
        all.push((number, told));
        number
    }

    pub(crate) fn tell_no_more(&self, number: u64) {
        let mut all = self.0.told.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|(of, _)| *of != number);
    }

    /// Another number once the list is another one. Read before the list, never after it.
    pub(crate) fn changes(&self) -> u64 {
        self.0.changes.load(Ordering::Acquire)
    }

    fn tell(&self) {
        self.0.changes.fetch_add(1, Ordering::Release);
        for (_, told) in &*self.0.told.lock().unwrap_or_else(PoisonError::into_inner) {
            told();
        }
    }

    fn changed(&self) {
        self.tell();
        if let Some(poke) = &*self.0.poke.lock().unwrap_or_else(PoisonError::into_inner) {
            poke();
        }
    }

    // ---- For whoever shows them ------------------------------------------------------------

    pub(crate) fn is_on(&self) -> bool {
        self.state().rules.win_v
    }

    /// The copies there are now, the newest first.
    pub(crate) fn clips(&self) -> Vec<Clip> {
        let mut state = self.state();
        let left = state.expire(unix_now());
        let clips = state.shelf.clips().to_vec();
        drop(state);
        if left {
            self.0.changes.fetch_add(1, Ordering::Release);
            if let Some(poke) = &*self.0.poke.lock().unwrap_or_else(PoisonError::into_inner) {
                poke();
            }
        }
        clips
    }

    fn part(&self, id: u64, part: Part) -> Option<Arc<Vec<u8>>> {
        let state = self.state();
        state.shelf.get(id)?;
        if let Some(held) = state.here.get(&id) {
            return match part {
                Part::Contents => Some(Arc::clone(&held.contents)),
                Part::Thumb => held.thumb.clone(),
            };
        }
        drop(state);
        self.0.vault.as_ref()?.get(id, part).map(Arc::new)
    }

    /// All of a copy. It may read a file: not for a thread that draws.
    pub(crate) fn contents(&self, id: u64) -> Option<ClipContents> {
        ClipContents::from_bytes(&self.part(id, Part::Contents)?)
    }

    /// A picture's small one. As [`Self::contents`], and on a thread with COM.
    pub(crate) fn thumb(&self, id: u64) -> Option<IconBitmap> {
        picture::thumb(&self.part(id, Part::Thumb)?)
    }

    pub(crate) fn can_pin(&self) -> bool {
        self.state().shelf.can_pin()
    }

    pub(crate) fn pin(&self, id: u64, pinned: bool) -> bool {
        let mut state = self.state();
        let done = state.shelf.pin(id, pinned, unix_now());
        state.stale |= done;
        drop(state);
        if done {
            self.changed();
        }
        done
    }

    pub(crate) fn remove(&self, id: u64) -> Option<Clip> {
        let mut state = self.state();
        let clip = state.shelf.remove(id)?;
        state.leave(vec![id]);
        drop(state);
        self.changed();
        Some(clip)
    }

    /// Lets go of everything that is not pinned.
    pub(crate) fn clear(&self) {
        let mut state = self.state();
        let gone = state.shelf.clear();
        let any = state.leave(gone);
        drop(state);
        if any {
            self.changed();
        }
    }

    // ---- For the listener ------------------------------------------------------------------

    /// What Settings says now. Off, the copies go, those pinned too.
    pub(crate) fn set_rules(&self, rules: ClipboardPreferences) {
        let mut state = self.state();
        if state.rules == rules {
            return;
        }
        state.rules = rules;
        if !rules.win_v {
            let gone = state.shelf.clear_all();
            state.leave(gone);
        }
        state.expire(unix_now());
        drop(state);
        self.changed();
    }

    /// Reads what a Mako before this one left, or deletes it if it is not to be there.
    pub(crate) fn begin(&self) {
        let Some(vault) = &self.0.vault else {
            return;
        };
        if !self.state().wants_disk() {
            vault.wipe();
            return;
        }
        match vault.load() {
            Some(shelf) => {
                vault.sweep(&shelf);
                let mut state = self.state();
                state.shelf = shelf;
                state.on_disk = true;
            }
            None => vault.wipe(),
        }
        self.settle();
        self.changed();
    }

    /// Keeps a copy just made. `false` if there is nothing in it to keep.
    pub(crate) fn keep(&self, taken: Taken, app: Option<ClipApp>, now: i64) -> bool {
        let digest = digest_of(taken.kind, &taken);
        let old = {
            let state = self.state();
            if !state.rules.win_v {
                return false;
            }
            let mut old = state.shelf.clips().iter();
            old.find(|clip| clip.kind == taken.kind && clip.digest == digest).cloned()
        };
        // The same picture again is already here in the form it is kept in.
        if let Some(mut clip) = old.filter(|clip| clip.kind == ClipKind::Image) {
            clip.at = now;
            clip.app = app.or(clip.app);
            return self.put(clip, None);
        }

        let Taken { kind, mut contents, dib } = taken;
        let (mut size, mut thumb) = (None, None);
        if kind == ClipKind::Image {
            let png = contents.png.take();
            let made = png.and_then(picture::from_png).or_else(|| picture::from_dib(&dib?));
            let Some(Picture { png, thumb: small, size: dots }) = made else {
                return false;
            };
            contents.png = Some(png);
            (size, thumb) = (Some(dots), Some(Arc::new(small)));
        }
        let text = match (&contents.text, kind) {
            (Some(text), _) => head_of_text(text).to_string(),
            (None, ClipKind::Files) => head_of_files(&contents.files),
            _ => String::new(),
        };
        let held = Held { contents: Arc::new(contents.to_bytes()), thumb };
        let clip = Clip {
            id: 0,
            kind,
            text,
            rich: contents.html.is_some() || contents.rtf.is_some(),
            count: contents.files.len() as u32,
            size,
            app,
            at: now,
            pinned: false,
            loose_at: 0,
            digest,
            bytes: held.bytes(),
        };
        self.put(clip, Some(held))
    }

    fn put(&self, clip: Clip, held: Option<Held>) -> bool {
        let mut state = self.state();
        // It may have been turned off, or the old one deleted, while the picture was read.
        let known = state.shelf.clips().iter().any(|old| old.digest == clip.digest);
        if !state.rules.win_v || (held.is_none() && !known) {
            return false;
        }
        let room = state.room();
        let added = state.shelf.add(clip, room);
        state.leave(added.gone);
        if let Some(held) = held {
            state.here.insert(added.id, held);
        }
        state.stale = true;
        drop(state);
        self.changed();
        true
    }

    /// Makes the disk what the list says, and answers in how many seconds the next copy leaves.
    pub(crate) fn settle(&self) -> Option<i64> {
        let now = unix_now();
        let mut state = self.state();
        let left = state.expire(now);
        if let Some(vault) = &self.0.vault {
            match (state.on_disk, state.wants_disk()) {
                (true, false) => state = self.bring_here(vault, state),
                (false, true) => (state.on_disk, state.stale) = (true, true),
                _ => {}
            }
            if state.on_disk {
                state = self.write(vault, state);
            }
        }
        if !state.on_disk {
            state.gone.clear();
            state.stale = false;
        }
        let next = state.shelf.next_to_expire(state.rules.keep).map(|end| (end - now).max(0));
        drop(state);
        if left {
            self.tell();
        }
        next
    }

    /// Writes what is only here, then the list, then deletes what left. The state is free
    /// meanwhile: whoever draws never waits for the disk.
    fn write<'a>(
        &'a self,
        vault: &Vault,
        mut state: MutexGuard<'a, State>,
    ) -> MutexGuard<'a, State> {
        let waiting: Vec<(u64, Held)> =
            state.here.iter().map(|(id, held)| (*id, held.clone())).collect();
        drop(state);
        let mut refused = false;
        for (id, held) in waiting {
            let done = vault.put(id, Part::Contents, &held.contents)
                && held.thumb.as_ref().is_none_or(|thumb| vault.put(id, Part::Thumb, thumb));
            refused |= !done;
            let mut state = self.state();
            let same = state.here.get(&id).is_some_and(|now| Arc::ptr_eq(&now.contents, &held.contents));
            if done && same {
                state.here.remove(&id);
            } else if state.shelf.get(id).is_none() {
                state.gone.push(id);
            }
        }
        state = self.state();
        if refused {
            // They stay in memory, where there is less room.
            let gone = state.shelf.trim(MOST_IN_MEMORY);
            state.leave(gone);
        }
        let gone = std::mem::take(&mut state.gone);
        let list = std::mem::take(&mut state.stale).then(|| state.shelf.clone());
        drop(state);
        let saved = list.is_none_or(|list| vault.save(&list));
        for id in gone {
            vault.delete(id);
        }
        state = self.state();
        state.stale |= !saved;
        state
    }

    /// Takes the copies back from the disk, as many as memory has room for, and leaves nothing
    /// there.
    fn bring_here<'a>(
        &'a self,
        vault: &Vault,
        mut state: MutexGuard<'a, State>,
    ) -> MutexGuard<'a, State> {
        let gone = state.shelf.trim(MOST_IN_MEMORY);
        state.leave(gone);
        let away: Vec<u64> = (state.shelf.clips().iter().map(|clip| clip.id))
            .filter(|id| !state.here.contains_key(id))
            .collect();
        drop(state);
        for id in away {
            let contents = vault.get(id, Part::Contents).map(Arc::new);
            let thumb = vault.get(id, Part::Thumb).map(Arc::new);
            let mut state = self.state();
            match contents {
                Some(contents) if state.shelf.get(id).is_some() => {
                    state.here.entry(id).or_insert(Held { contents, thumb });
                }
                _ => {
                    state.shelf.remove(id);
                }
            }
        }
        state = self.state();
        state.on_disk = false;
        vault.wipe();
        state
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use shell_core::ClipKeep;

    use super::super::formats::take;
    use super::super::formats::tests::Fake;
    use super::super::vault::tests::TestFolder;
    use super::*;

    const RULES: ClipboardPreferences =
        ClipboardPreferences { win_v: true, keep: ClipKeep::Week, across_restarts: true };

    fn store_in(folder: &TestFolder, rules: ClipboardPreferences) -> ClipStore {
        let store = ClipStore::new(rules, Some(Vault::at(folder.0.clone())));
        store.begin();
        store
    }

    fn copy(store: &ClipStore, text: &str) -> u64 {
        assert!(store.keep(take(&Fake::text(text)).unwrap(), None, unix_now()));
        store.clips()[0].id
    }

    fn words(store: &ClipStore) -> Vec<String> {
        store.clips().into_iter().map(|clip| clip.text).collect()
    }

    fn text_of(store: &ClipStore, id: u64) -> Option<String> {
        store.contents(id)?.text
    }

    #[test]
    fn copies_are_there_after_a_restart_and_not_when_they_are_not_to_be() {
        let folder = TestFolder::new("restart");
        let store = store_in(&folder, RULES);
        let one = copy(&store, "one");
        copy(&store, "two");
        assert_eq!(text_of(&store, one).as_deref(), Some("one"), "before any file");
        store.settle();
        assert!(store.state().here.is_empty());
        assert!(store.pin(one, true));
        store.settle();
        drop(store);

        let store = store_in(&folder, RULES);
        assert_eq!(words(&store), ["two", "one"]);
        assert!(store.clips()[1].pinned);
        assert_eq!(text_of(&store, one).as_deref(), Some("one"));
        drop(store);

        let store = store_in(&folder, ClipboardPreferences { across_restarts: false, ..RULES });
        assert!(store.clips().is_empty() && folder.names().is_empty());
        copy(&store, "three");
        store.settle();
        assert!(folder.names().is_empty(), "nothing goes to the disk");
    }

    #[test]
    fn turning_the_files_off_brings_the_copies_here_and_on_takes_them_back() {
        let folder = TestFolder::new("switch");
        let store = store_in(&folder, RULES);
        let one = copy(&store, "one");
        store.settle();
        assert_eq!(folder.names().len(), 2);

        store.set_rules(ClipboardPreferences { across_restarts: false, ..RULES });
        store.settle();
        assert!(folder.names().is_empty());
        assert_eq!(text_of(&store, one).as_deref(), Some("one"));

        store.set_rules(RULES);
        store.settle();
        assert_eq!(folder.names().len(), 2);
        assert!(store.state().here.is_empty());
        assert_eq!(text_of(&store, one).as_deref(), Some("one"));
    }

    #[test]
    fn turned_off_it_erases_everything_and_hears_nothing() {
        let folder = TestFolder::new("off");
        let store = store_in(&folder, RULES);
        let one = copy(&store, "one");
        store.pin(one, true);
        store.settle();
        store.set_rules(ClipboardPreferences { win_v: false, ..RULES });
        assert!(store.clips().is_empty() && store.contents(one).is_none());
        assert!(!store.keep(take(&Fake::text("two")).unwrap(), None, unix_now()));
        assert_eq!(store.settle(), None);
        assert!(folder.names().is_empty());
    }

    #[test]
    fn what_is_deleted_or_past_its_time_leaves_no_file() {
        let folder = TestFolder::new("leaves");
        let store = store_in(&folder, RULES);
        let one = copy(&store, "one");
        let two = copy(&store, "two");
        store.settle();
        assert_eq!(store.remove(one).unwrap().text, "one");
        assert!(store.remove(one).is_none() && store.contents(one).is_none());
        store.settle();
        assert_eq!(folder.names().len(), 2);

        let old = take(&Fake::text("old")).unwrap();
        store.keep(old, None, unix_now() - ClipKeep::Week.seconds() + 30);
        assert!(store.settle().is_some_and(|next| (28..=30).contains(&next)));
        store.set_rules(ClipboardPreferences { keep: ClipKeep::Day, ..RULES });
        store.settle();
        assert_eq!(words(&store), ["two"]);
        assert_eq!(folder.names().len(), 2);

        store.pin(two, true);
        copy(&store, "three");
        store.clear();
        store.settle();
        assert_eq!(words(&store), ["two"]);
        assert_eq!(folder.names().len(), 2);
    }

    #[test]
    fn the_same_text_again_is_one_copy_with_its_newest_form() {
        let folder = TestFolder::new("again");
        let store = store_in(&folder, RULES);
        let one = copy(&store, "one");
        copy(&store, "two");
        store.settle();
        let rich = Fake::text("one").with(super::super::formats::Format::Html, b"<b>one</b>");
        store.keep(take(&rich).unwrap(), None, unix_now());
        store.settle();
        assert_eq!(words(&store), ["one", "two"]);
        assert!(store.clips()[0].rich && store.clips()[0].id == one);
        assert_eq!(store.contents(one).unwrap().html.as_deref(), Some(b"<b>one</b>".as_slice()));
    }

    #[test]
    fn a_picture_is_kept_as_png_with_a_small_one_and_once() {
        picture::tests::with_com();
        let folder = TestFolder::new("picture");
        let store = store_in(&folder, RULES);
        let dib = {
            // The PNG of four dots, as another app would have it.
            let dots = picture::tests::four_dots();
            picture::tests::dib(&dots)
        };
        let taken = || Taken {
            kind: ClipKind::Image,
            contents: ClipContents::default(),
            dib: Some(dib.clone()),
        };
        assert!(store.keep(taken(), None, unix_now()));
        store.settle();
        assert!(store.keep(taken(), None, unix_now()));
        store.settle();
        let clips = store.clips();
        assert_eq!(clips.len(), 1);
        assert_eq!((clips[0].kind, clips[0].size), (ClipKind::Image, Some((2, 2))));
        assert!(store.contents(clips[0].id).unwrap().png.is_some());
        assert_eq!(store.thumb(clips[0].id).unwrap().width, 2);
        let damaged = Taken { dib: Some(vec![1, 2, 3]), ..taken() };
        assert!(!store.keep(damaged, None, unix_now()));
    }

    #[test]
    fn a_disk_that_refuses_leaves_the_copies_in_memory() {
        let folder = TestFolder::new("refused");
        // A file where the folder would be.
        std::fs::write(&folder.0, b"x").unwrap();
        let store = store_in(&folder, RULES);
        let one = copy(&store, "one");
        store.settle();
        store.settle();
        assert_eq!(text_of(&store, one).as_deref(), Some("one"));
        std::fs::remove_file(&folder.0).unwrap();
    }

    #[test]
    fn whoever_shows_them_is_told_of_every_change_and_only_of_changes() {
        let store = ClipStore::new(RULES, None);
        let told = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&told);
        let number = store.on_change(Box::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
        }));
        // Another one comes and goes: a panel on another display.
        store.tell_no_more(store.on_change(Box::new(|| panic!("told when it is gone"))));
        let one = copy(&store, "one");
        store.pin(one, true);
        store.pin(one, true);
        store.clear();
        store.settle();
        store.set_rules(RULES);
        assert_eq!(told.load(Ordering::Relaxed), 2);
        let changes = store.changes();
        assert_eq!(store.clips().len(), 1);
        assert_eq!(store.changes(), changes);
        store.remove(one);
        assert_eq!(told.load(Ordering::Relaxed), 3);
        assert_ne!(store.changes(), changes);
        store.tell_no_more(number);
        copy(&store, "two");
        assert_eq!(told.load(Ordering::Relaxed), 3);
    }
}
