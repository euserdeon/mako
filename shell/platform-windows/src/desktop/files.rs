//! What is on the desktop and what is done to it, all away from the thread of the windows: a
//! disk that sleeps or a large copy never holds the desktop.
//!
//! Nothing here deletes for good but `DeleteForGood`, which lets Windows ask first, and no name
//! is ever given to a file where another has it.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

use desktop_ui::scene::{IconNeed, IconWant, Previewed, count_of_items};
use desktop_ui::{DesktopItem, ItemKey, RawItem, merge};
use finder_core::{
    FileEntry, FileKind, TagColor, TagStore, UndoAction, UndoStack, compute_duplicate_name,
};
use finder_render::{frame_film_thumbnail, frame_image_thumbnail, frame_pdf_thumbnail};
use shell_core::IconBitmap;
use shell_core::i18n::{desktop_strings, fill, finder_strings};
use shell_ports::{DiskKind, DiskState, DriveVolume, FileIconPort, FilesystemPort, FsEntryRaw};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAGS_AND_ATTRIBUTES, MOVE_FILE_FLAGS, MoveFileExW,
};
use windows::Win32::UI::Shell::{
    FILEOPERATION_FLAGS, FO_COPY, FO_DELETE, FO_MOVE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION,
    FOF_NOCONFIRMMKDIR, FOF_WANTNUKEWARNING, SHFILEINFOW, SHFILEOPSTRUCTW,
    SHFileOperationW, SHGFI_DISPLAYNAME, SHGetFileInfoW,
};
use windows::core::{HSTRING, PCWSTR};

use super::keep_alive::Deed;
use crate::transfer::{Outcome, Transfer};
use crate::finder_fs::{Win32FileIconProvider, Win32Filesystem};
use crate::recycle_bin::encode_shfileop_paths;
use crate::tracker::ComStaGuard;

/// What a worker tells the desktop.
pub(super) enum News {
    Files(Vec<DesktopItem>),
    Disks(Vec<(FileEntry, DiskKind)>),
    Icon(String, IconBitmap),
    Info(ItemKey, String),
    Renamed(PathBuf, PathBuf),
    /// A file or folder was made here: it is chosen, and its name edited if asked to.
    Made(PathBuf, bool),
    /// Something about the files changed that their folder does not tell (tags).
    LookAgain,
    /// The folders changed.
    FolderChanged,
    /// Another Mako process has something to say.
    Heard(shell_ipc::DesktopMessage),
    /// A file operation failed; the UI thread shows a Liquid Glass alert.
    Error(String),
    /// The film under the pointer has something to show.
    Film,
}

/// Hands `News` to the desktop's thread, from any other.
#[derive(Clone)]
pub(super) struct Teller {
    to: Sender<News>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Teller {
    pub(super) fn new(wake: impl Fn() + Send + Sync + 'static) -> (Self, Receiver<News>) {
        let (to, from) = channel();
        let this = Self {
            to,
            wake: Arc::new(wake),
        };
        (this, from)
    }

    pub(super) fn tell(&self, news: News) {
        if self.to.send(news).is_ok() {
            (self.wake)();
        }
    }
}

enum Look {
    Files,
    Disks,
}

/// The folders of the desktop, and the threads that read and change them.
pub(super) struct Files {
    /// Where new files go: the user's own Desktop folder.
    pub(super) folder: PathBuf,
    tags_path: PathBuf,
    teller: Teller,
    look: Sender<Look>,
    icons: Sender<IconWant>,
    infos: Sender<DesktopItem>,
    undo: Arc<Mutex<UndoStack>>,
}

impl Files {
    /// `folders`: the user's Desktop first, then the one all users share.
    pub(super) fn start(folders: Vec<PathBuf>, tags_path: PathBuf, teller: Teller) -> Self {
        let folder = folders.first().cloned().unwrap_or_default();
        let (look, looks) = channel();
        {
            let (teller, tags_path) = (teller.clone(), tags_path.clone());
            spawn("mako-desktop-files", move || {
                look_loop(&looks, &folders, &tags_path, &teller);
            });
        }
        let (icons, wanted) = channel();
        {
            let teller = teller.clone();
            spawn("mako-desktop-icons", move || icon_loop(&wanted, &teller));
        }
        let (infos, asked) = channel();
        {
            let teller = teller.clone();
            spawn("mako-desktop-info", move || info_loop(&asked, &teller));
        }
        Self {
            folder,
            tags_path,
            teller,
            look,
            icons,
            infos,
            undo: Arc::default(),
        }
    }

    pub(super) fn look_at_files(&self) {
        let _ = self.look.send(Look::Files);
    }

    pub(super) fn look_at_disks(&self) {
        let _ = self.look.send(Look::Disks);
    }

    pub(super) fn get_icon(&self, want: IconWant) {
        let _ = self.icons.send(want);
    }

    /// What the line under a name says.
    pub(super) fn get_info(&self, item: DesktopItem) {
        let _ = self.infos.send(item);
    }

    /// What undoing and redoing would do now, as a menu says it.
    pub(super) fn undo_labels(&self) -> (Option<&'static str>, Option<&'static str>) {
        self.undo.lock().map_or((None, None), |undo| {
            (undo.peek_undo_label(), undo.peek_redo_label())
        })
    }

    /// Does `deed` on a thread of its own, and says what went wrong.
    fn act(&self, deed: impl FnOnce(&Doer) -> Result<(), String> + Send + 'static) {
        let doer = Doer {
            folder: self.folder.clone(),
            tags_path: self.tags_path.clone(),
            teller: self.teller.clone(),
            undo: Arc::clone(&self.undo),
        };
        let begun = Deed::begin();
        spawn("mako-desktop-deed", move || {
            let _begun = begun;
            if let Err(what) = deed(&doer)
                && !what.is_empty()
            {
                doer.teller.tell(News::Error(what));
            }
        });
    }

    pub(super) fn rename(&self, from: PathBuf, to: String) {
        self.act(move |doer| doer.rename(&from, &to));
    }

    pub(super) fn new_folder(&self, around: Vec<PathBuf>) {
        self.act(move |doer| doer.new_folder(around));
    }

    pub(super) fn trash(&self, paths: Vec<PathBuf>) {
        self.act(move |doer| doer.trash(paths));
    }

    pub(super) fn delete_for_good(&self, paths: Vec<PathBuf>) {
        // No flags: Windows asks, and shows how far it is.
        self.act(move |_| file_op(FO_DELETE, &paths, None, FILEOPERATION_FLAGS(0)));
    }

    pub(super) fn duplicate(&self, paths: Vec<PathBuf>) {
        self.act(move |doer| doer.duplicate(&paths));
    }

    pub(super) fn paste(&self, paths: Vec<PathBuf>, moving: bool) {
        self.act(move |doer| doer.paste(&paths, moving));
    }

    pub(super) fn undo(&self, redo: bool) {
        self.act(move |doer| doer.undo(redo));
    }

    pub(super) fn compress(&self, paths: Vec<PathBuf>) {
        self.act(move |doer| doer.compress(&paths));
    }

    pub(super) fn make_aliases(&self, paths: Vec<PathBuf>) {
        self.act(move |doer| {
            for path in &paths {
                let name = path.file_stem().unwrap_or_default().to_string_lossy();
                let name = fill(desktop_strings().alias_name, &[&name]);
                let link = free_name(&doer.folder, &name, ".lnk");
                super::shell_open::make_shortcut(path, &link).map_err(could_not)?;
                if paths.len() == 1 {
                    doer.teller.tell(News::Made(link, true));
                }
            }
            Ok(())
        });
    }

    /// Puts a tag on all of them, or takes it off when all of them have it.
    pub(super) fn tag(&self, paths: Vec<PathBuf>, tag: TagColor) {
        self.act(move |doer| {
            let mut tags = doer.read_tags()?;
            let all = paths.iter().all(|path| tags.tags_for(path).contains(&tag));
            for path in &paths {
                if tags.tags_for(path).contains(&tag) == all {
                    tags.toggle_tag(path, tag);
                }
            }
            tags.save(&doer.tags_path).map_err(could_not)?;
            doer.teller.tell(News::LookAgain);
            tell_finder();
            Ok(())
        });
    }

    pub(super) fn eject(&self, roots: Vec<PathBuf>) {
        self.act(move |doer| {
            for root in &roots {
                crate::disks::eject(root, &volume_name(root))?;
            }
            doer.teller.tell(News::LookAgain);
            Ok(())
        });
    }

    /// Runs something of the shell's that may take its time.
    pub(super) fn ask_shell(&self, deed: impl FnOnce() + Send + 'static) {
        spawn("mako-desktop-shell", deed);
    }
}

/// A thread with COM, as the shell's calls want it.
fn spawn(name: &str, run: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name(name.into()).spawn(move || {
        let _com = ComStaGuard::init();
        run();
    });
}

fn could_not(why: impl std::fmt::Display) -> String {
    fill(desktop_strings().could_not, &[&why])
}

// Reading.

fn look_loop(looks: &Receiver<Look>, folders: &[PathBuf], tags_path: &Path, teller: &Teller) {
    while let Ok(first) = looks.recv() {
        // Asked several times while it was busy, it looks once.
        let all: Vec<Look> = std::iter::once(first).chain(looks.try_iter()).collect();
        if all.iter().any(|look| matches!(look, Look::Disks)) {
            teller.tell(News::Disks(disks()));
        }
        if all.iter().any(|look| matches!(look, Look::Files)) {
            let tags = TagStore::load_or_default(tags_path);
            teller.tell(News::Files(read_desktop(folders, &tags)));
        }
    }
}

/// The items of the folders that make the desktop.
pub(super) fn read_desktop(folders: &[PathBuf], tags: &TagStore) -> Vec<DesktopItem> {
    let lists = folders.iter().map(|folder| {
        let files = Win32Filesystem
            .list_dir(folder, false)
            .unwrap_or_default();
        files.into_iter().map(raw_item).collect::<Vec<_>>()
    });
    merge(lists, tags)
}

fn raw_item(raw: FsEntryRaw) -> RawItem {
    let opened = std::fs::metadata(&raw.path)
        .and_then(|meta| meta.accessed())
        .ok()
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
        .map_or(raw.modified_unix_secs, |at| at.as_secs() as i64);
    RawItem {
        label: shown_name(&raw.path).unwrap_or_else(|| raw.name.clone()),
        raw,
        opened,
    }
}

/// The name as the system shows it: without `.lnk`, and without the extension when the user
/// hides them.
fn shown_name(path: &Path) -> Option<String> {
    let path = HSTRING::from(path.as_os_str());
    let mut info = SHFILEINFOW::default();
    // SAFETY: `info` is a local of the size given, and the string is NUL-terminated.
    let found = unsafe {
        SHGetFileInfoW(
            &path,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&raw mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_DISPLAYNAME,
        )
    };
    let end = info.szDisplayName.iter().position(|&unit| unit == 0)?;
    (found != 0 && end > 0).then(|| String::from_utf16_lossy(&info.szDisplayName[..end]))
}

/// Every disk there is, with what kind it is.
fn disks() -> Vec<(FileEntry, DiskKind)> {
    Win32Filesystem
        .list_drives()
        .unwrap_or_default()
        .iter()
        .filter(|volume| volume.state == DiskState::Ready)
        .map(|volume| {
            let mut entry = FileEntry::from_drive(volume);
            entry.name = disk_name(volume);
            (entry, volume.kind)
        })
        .collect()
}

/// A disk goes by its own name, without its letter, as on a Mac.
fn disk_name(volume: &DriveVolume) -> String {
    if volume.label.is_empty() {
        volume.display_name.clone()
    } else {
        volume.label.clone()
    }
}

fn volume_name(root: &Path) -> String {
    Win32Filesystem
        .list_drives()
        .unwrap_or_default()
        .iter()
        .find(|volume| volume.root_path == root)
        .map_or_else(|| root.display().to_string(), disk_name)
}

fn icon_loop(wanted: &Receiver<IconWant>, teller: &Teller) {
    let mut icons = Win32FileIconProvider::new();
    let files = Win32Filesystem;
    while let Ok(IconWant { key, need, size }) = wanted.recv() {
        let found = match &need {
            IconNeed::Preview { path, of: Previewed::Picture } => files
                .load_image_thumbnail(path, size)
                .ok()
                .map(|raw| frame_image_thumbnail(&raw, size)),
            IconNeed::Preview { path, of: Previewed::Pdf } => files
                .load_pdf_preview(path, size, size)
                .ok()
                .map(|raw| frame_pdf_thumbnail(&raw, size)),
            // Twice as large, to be made small well.
            IconNeed::Preview { path, of: Previewed::Film } => files
                .load_film_still(path, size * 2, size * 2)
                .ok()
                .map(|(raw, _, _)| frame_film_thumbnail(&raw, size)),
            IconNeed::Own { path } => icons.get_path_icon(path, size),
            IconNeed::Kind { extension } => icons.get_extension_icon(extension, size),
        };
        if let Some(bitmap) = found {
            teller.tell(News::Icon(key, bitmap));
        }
    }
}

fn info_loop(asked: &Receiver<DesktopItem>, teller: &Teller) {
    while let Ok(item) = asked.recv() {
        if let Some(info) = info_of(&item) {
            teller.tell(News::Info(item.key, info));
        }
    }
}

/// `3 items`, `1920 × 1080`, or how much room a disk has left.
fn info_of(item: &DesktopItem) -> Option<String> {
    let t = desktop_strings();
    let entry = &item.entry;
    if item.disk.is_some() {
        let size = finder_core::format_bytes_short;
        let (total, free) = (entry.drive_total_bytes?, entry.drive_free_bytes?);
        return (total > 0).then(|| fill(t.disk_free, &[&size(total), &size(free)]));
    }
    if entry.is_dir {
        let count = Win32Filesystem.list_dir(&entry.path, false).ok()?.len();
        return Some(count_of_items(count));
    }
    if FileKind::is_previewable_image(&entry.extension) {
        let (width, height) = super::shell_open::picture_size(&entry.path)?;
        return Some(fill(t.picture_size, &[&width, &height]));
    }
    None
}

// Doing.

struct Doer {
    folder: PathBuf,
    tags_path: PathBuf,
    teller: Teller,
    undo: Arc<Mutex<UndoStack>>,
}

impl Doer {
    fn remember(&self, action: UndoAction) {
        if let Ok(mut undo) = self.undo.lock() {
            undo.push(action);
        }
    }

    /// The tags as they are kept. None of them is ever written over because the file could not
    /// be read.
    fn read_tags(&self) -> Result<TagStore, String> {
        TagStore::load(&self.tags_path).map_err(could_not)
    }

    fn moved(&self, from: &Path, to: &Path) {
        if let Ok(mut tags) = self.read_tags()
            && !tags.tags_for(from).is_empty()
        {
            tags.update_path(from, to);
            if tags.save(&self.tags_path).is_ok() {
                tell_finder();
            }
        }
        self.teller
            .tell(News::Renamed(from.to_path_buf(), to.to_path_buf()));
    }

    /// To the Recycle Bin, and remembers the ones that went, also when not all did.
    fn trash(&self, paths: Vec<PathBuf>) -> Result<(), String> {
        let done = trash(&paths);
        let gone: Vec<PathBuf> = paths.into_iter().filter(|path| path.symlink_metadata().is_err()).collect();
        if !gone.is_empty() {
            self.remember(UndoAction::Trash { paths: gone });
        }
        done
    }

    fn rename(&self, from: &Path, to: &str) -> Result<(), String> {
        let new = rename(from, to)?;
        self.moved(from, &new);
        self.remember(UndoAction::Rename {
            pairs: vec![(from.to_path_buf(), new)],
        });
        Ok(())
    }

    fn new_folder(&self, around: Vec<PathBuf>) -> Result<(), String> {
        let t = desktop_strings();
        let name = if around.is_empty() {
            t.untitled_folder
        } else {
            t.new_folder_with_items
        };
        let made = Win32Filesystem
            .create_folder(&self.folder, name)
            .map_err(|why| fill(finder_strings().create_folder_failed, &[&why]))?;
        self.teller.tell(News::Made(made.clone(), true));
        if around.is_empty() {
            self.remember(UndoAction::CreateFolder { path: made });
            return Ok(());
        }
        self.move_into(&around, &made)
    }

    /// Moves `paths` into `folder`, and remembers the ones that went, also when not all did.
    fn move_into(&self, paths: &[PathBuf], folder: &Path) -> Result<(), String> {
        if crate::transfer::taken(paths, folder).is_empty() {
            return self.carry(paths, folder, true);
        }
        // Windows asks about the names that are taken.
        let plan = plan_moves(paths, folder);
        let done = file_op(FO_MOVE, paths, Some(folder), FOF_NOCONFIRMMKDIR);
        let pairs: Vec<_> = plan
            .into_iter()
            .filter(|(from, to)| to.exists() && !from.exists())
            .collect();
        if !pairs.is_empty() {
            self.remember(UndoAction::Move { pairs });
        }
        done
    }

    fn duplicate(&self, paths: &[PathBuf]) -> Result<(), String> {
        let word = finder_strings().duplicate_suffix;
        let mut pairs = Vec::new();
        let mut done = Ok(());
        for path in paths {
            let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
                continue;
            };
            // What all users share cannot always be written to; the copy is the user's.
            let folder = if folder == self.folder { folder } else { &self.folder };
            let name = name.to_string_lossy();
            let copy = folder.join(compute_duplicate_name(&name, path.is_dir(), word, |name| {
                folder.join(name).exists()
            }));
            done = copy_as(path, &copy);
            if copy.exists() {
                pairs.push((path.clone(), copy));
            }
            if done.is_err() {
                break;
            }
        }
        if let [(_, copy)] = &pairs[..] {
            self.teller.tell(News::Made(copy.clone(), false));
        }
        if !pairs.is_empty() {
            self.remember(UndoAction::Duplicate { pairs });
        }
        done
    }

    fn paste(&self, paths: &[PathBuf], moving: bool) -> Result<(), String> {
        if moving {
            // What is here already stays.
            let paths: Vec<PathBuf> = paths
                .iter()
                .filter(|path| path.parent() != Some(&self.folder))
                .cloned()
                .collect();
            if paths.is_empty() {
                return Ok(());
            }
            return self.move_into(&paths, &self.folder);
        }
        self.carry(paths, &self.folder, false)
    }

    /// Copies or moves with a window that says how far it is, and remembers what went.
    fn carry(&self, paths: &[PathBuf], folder: &Path, moves: bool) -> Result<(), String> {
        let order = Transfer { from: paths.to_vec(), into: folder.to_path_buf(), moves, keep_both: true, asked_in: None };
        let Outcome { pairs, failed } = order.carry();
        if !pairs.is_empty() {
            self.remember(if moves { UndoAction::Move { pairs } } else { UndoAction::Copy { pairs } });
        }
        let t = finder_strings();
        let text = if moves { t.move_failed } else { t.copy_failed };
        failed.map_or(Ok(()), |why| Err(fill(text, &[&why])))
    }

    fn undo(&self, redo: bool) -> Result<(), String> {
        let action = self.undo.lock().ok().and_then(|mut undo| {
            if redo {
                undo.pop_redo()
            } else {
                undo.pop_undo()
            }
        });
        let Some(action) = action else {
            return Ok(());
        };
        let done = self.reverse(&action, redo);
        if let Ok(mut undo) = self.undo.lock() {
            // What could not be done can be tried again.
            if redo == done.is_ok() {
                undo.push_undo_after_redo(action);
            } else {
                undo.push_redo(action);
            }
        }
        done
    }

    /// Takes an action back, or does it again. The parts that were done in an earlier try that
    /// failed later are left as they are.
    fn reverse(&self, action: &UndoAction, again: bool) -> Result<(), String> {
        match action {
            UndoAction::Rename { pairs } | UndoAction::Move { pairs } => {
                for (before, after) in pairs {
                    let (from, to) = if again {
                        (before, after)
                    } else {
                        (after, before)
                    };
                    if !from.exists() && to.exists() {
                        continue;
                    }
                    if from.parent() == to.parent() {
                        give_name(from, to)?;
                    } else if to.exists() {
                        return Err(taken(to));
                    } else {
                        // Another disk, perhaps.
                        move_as(from, to)?;
                    }
                    self.moved(from, to);
                }
                Ok(())
            }
            UndoAction::CreateFolder { path } if again => {
                std::fs::create_dir(path).map_err(could_not)
            }
            // Only while it is empty: what was put in it since stays, and so does the folder.
            UndoAction::CreateFolder { path } => std::fs::remove_dir(path).map_err(|_| {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                fill(desktop_strings().folder_in_use, &[&name])
            }),
            UndoAction::Duplicate { pairs } | UndoAction::Copy { pairs } if again => {
                for (from, copy) in pairs {
                    if !copy.exists() {
                        copy_as(from, copy)?;
                    }
                }
                Ok(())
            }
            UndoAction::Duplicate { pairs } | UndoAction::Copy { pairs } => {
                let copies: Vec<PathBuf> = pairs.iter().map(|(_, copy)| copy.clone()).collect();
                trash(&copies)
            }
            UndoAction::Trash { paths } if again => trash(paths),
            UndoAction::Trash { paths } => crate::trash::put_back_from(paths).map(drop),
        }
    }

    fn compress(&self, paths: &[PathBuf]) -> Result<(), String> {
        let name = match paths {
            [one] => one
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            _ => desktop_strings().archive_name.to_string(),
        };
        let archive = free_name(&self.folder, &name, ".zip");
        compress(paths, &archive)?;
        self.teller.tell(News::Made(archive, false));
        Ok(())
    }
}

pub(crate) fn taken(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    fill(desktop_strings().name_taken, &[&name])
}

/// Where each of `paths` will be once it is in `folder`. One whose name is taken there already
/// is left out: what becomes of it is for the user to say, so that it cannot be told later.
fn plan_moves(paths: &[PathBuf], folder: &Path) -> Vec<(PathBuf, PathBuf)> {
    let mut plan: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut twice = std::collections::HashSet::new();
    for path in paths {
        let Some(name) = path.file_name() else {
            continue;
        };
        let to = folder.join(name);
        if plan.iter().any(|(_, other)| ItemKey::of(other) == ItemKey::of(&to)) {
            twice.insert(ItemKey::of(&to));
        } else if !to.exists() {
            plan.push((path.clone(), to));
        }
    }
    plan.retain(|(_, to)| !twice.contains(&ItemKey::of(to)));
    plan
}

/// Has an open Finder window read the tags again.
pub(crate) fn tell_finder() {
    let _ = shell_ipc::send_dock_message(
        &shell_ipc::default_pipe_name(),
        &shell_ipc::DockMessage::Refresh,
    );
}

/// A name nothing in `folder` has: `name`, `name 2`, `name 3`…
pub(crate) fn free_name(folder: &Path, name: &str, extension: &str) -> PathBuf {
    let first = folder.join(format!("{name}{extension}"));
    if !first.exists() {
        return first;
    }
    (2..10_000)
        .map(|n| folder.join(format!("{name} {n}{extension}")))
        .find(|path| !path.exists())
        .unwrap_or(first)
}

/// Gives a file another name in its folder.
pub(super) fn rename(from: &Path, name: &str) -> Result<PathBuf, String> {
    let to = from.with_file_name(name);
    give_name(from, &to)?;
    Ok(to)
}

/// Renames a file on its disk, and refuses when anything has the name already, whatever comes
/// between a look and the deed: `std::fs::rename` would replace it. Another letter case of its
/// own name is no other file.
pub(crate) fn give_name(from: &Path, to: &Path) -> Result<(), String> {
    let (old, new) = (HSTRING::from(from.as_os_str()), HSTRING::from(to.as_os_str()));
    // SAFETY: Both strings outlive the call.
    let done = unsafe { MoveFileExW(&old, &new, MOVE_FILE_FLAGS(0)) };
    done.map_err(|why| {
        let code = why.code();
        if code == ERROR_ALREADY_EXISTS.to_hresult() || code == ERROR_FILE_EXISTS.to_hresult() {
            taken(to)
        } else {
            fill(finder_strings().rename_failed, &[&why.message()])
        }
    })
}

/// To the Recycle Bin. A file too large for it, or on a disk without one, is asked about first.
pub(super) fn trash(paths: &[PathBuf]) -> Result<(), String> {
    file_op(
        FO_DELETE,
        paths,
        None,
        FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING,
    )
}

/// Copies `from` to the new name `to`, which nothing has.
fn copy_as(from: &Path, to: &Path) -> Result<(), String> {
    file_op(
        FO_COPY,
        std::slice::from_ref(&from.to_path_buf()),
        Some(to),
        FOF_NOCONFIRMMKDIR,
    )
}

/// Moves `from` to the new name `to`, which nothing has, to another disk too.
pub(crate) fn move_as(from: &Path, to: &Path) -> Result<(), String> {
    file_op(
        FO_MOVE,
        std::slice::from_ref(&from.to_path_buf()),
        Some(to),
        FOF_NOCONFIRMMKDIR,
    )
}

/// Has the shell copy, move or delete, with its own progress and its own questions. It also says
/// itself what goes wrong, so an error here has no text: there is nothing more to say.
fn file_op(
    what: u32,
    paths: &[PathBuf],
    to: Option<&Path>,
    flags: FILEOPERATION_FLAGS,
) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let from = encode_shfileop_paths(paths);
    let to = to.map(|to| encode_shfileop_paths(&[to.to_path_buf()]));
    let mut op = SHFILEOPSTRUCTW {
        wFunc: what,
        pFrom: PCWSTR(from.as_ptr()),
        pTo: to.as_ref().map_or(PCWSTR::null(), |to| PCWSTR(to.as_ptr())),
        fFlags: flags.0 as u16,
        ..Default::default()
    };
    // SAFETY: Both lists end in two NULs and outlive the call.
    let code = unsafe { SHFileOperationW(&raw mut op) };
    if code == 0 && !op.fAnyOperationsAborted.as_bool() {
        Ok(())
    } else {
        Err(String::new())
    }
}

/// The `tar` that comes with Windows, with no window of its own.
fn tar() -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let tar = std::env::var_os("SystemRoot")
        .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
        .join(r"System32\tar.exe");
    let mut command = std::process::Command::new(tar);
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

/// Opens an archive next to it: in a folder with its name, or alone when it has one thing only,
/// as on macOS. Returns what came out of it.
pub(crate) fn extract(archive: &Path) -> Result<PathBuf, String> {
    let beside = archive.parent().unwrap_or(archive);
    let name = archive.file_stem().unwrap_or_default().to_string_lossy();
    let folder = free_name(beside, name.trim_end_matches(".tar"), "");
    std::fs::create_dir(&folder).map_err(|why| why.to_string())?;
    // `tar` itself takes nothing out of `folder`: no absolute paths and no `..`.
    let done = tar().arg("-x").arg("-f").arg(archive).arg("-C").arg(&folder).output();
    let why = match done {
        Ok(done) if done.status.success() => None,
        Ok(done) => Some(String::from_utf8_lossy(&done.stderr).lines().next().unwrap_or_default().to_string()),
        Err(why) => Some(why.to_string()),
    };
    if let Some(why) = why {
        // Made just now, with nothing but what came out of a broken archive in it.
        let _ = std::fs::remove_dir_all(&folder);
        return Err(why);
    }
    let mut inside = std::fs::read_dir(&folder).map_err(|why| why.to_string())?.flatten();
    if let (Some(only), None) = (inside.next(), inside.next()) {
        let alone = beside.join(only.file_name());
        if !alone.exists() && std::fs::rename(only.path(), &alone).is_ok() {
            let _ = std::fs::remove_dir(&folder);
            return Ok(alone);
        }
    }
    Ok(folder)
}

/// Makes a ZIP with the `tar` that comes with Windows, which no other program has to be there
/// for. The names inside are in UTF-8.
pub(crate) fn compress(paths: &[PathBuf], archive: &Path) -> Result<(), String> {
    let mut command = tar();
    command
        .args(["--format", "zip", "--options", "zip:hdrcharset=UTF-8", "-c", "-f"])
        .arg(archive);
    for path in paths {
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            continue;
        };
        // A name that starts with `-` or `@` would be an option.
        command
            .arg("-C")
            .arg(folder)
            .arg(Path::new(".").join(name));
    }
    match command.output() {
        Ok(done) if done.status.success() => Ok(()),
        Ok(done) => {
            let _ = std::fs::remove_file(archive);
            let why = String::from_utf8_lossy(&done.stderr);
            Err(could_not(why.lines().next().unwrap_or_default()))
        }
        Err(why) => Err(could_not(why)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of the test's own, gone when it ends. Never the real Desktop.
    struct TestFolder(PathBuf);

    impl TestFolder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "mako-desktop-test-{name}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn file(&self, name: &str, text: &str) -> PathBuf {
            let path = self.0.join(name);
            std::fs::write(&path, text).unwrap();
            path
        }

        fn doer(&self) -> (Doer, Receiver<News>) {
            let (teller, news) = Teller::new(|| {});
            let doer = Doer {
                folder: self.0.clone(),
                tags_path: self.0.join("tags.json"),
                teller,
                undo: Arc::default(),
            };
            (doer, news)
        }
    }

    impl Drop for TestFolder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_rename_never_replaces_another_file() {
        let folder = TestFolder::new("rename");
        let (a, b) = (folder.file("a.txt", "A"), folder.file("b.txt", "B"));
        assert!(rename(&a, "b.txt").is_err());
        assert!(rename(&a, "B.TXT").is_err(), "letter case is no other name");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "B");
        // But a file may change the case of its own name.
        let renamed = rename(&a, "A.txt").unwrap();
        assert_eq!(std::fs::read_to_string(renamed).unwrap(), "A");
    }

    #[test]
    fn renaming_is_undone_and_done_again_and_takes_the_tags_along() {
        let folder = TestFolder::new("undo");
        let a = folder.file("a.txt", "A");
        let (doer, news) = folder.doer();
        let mut tags = TagStore::new();
        tags.toggle_tag(&a, TagColor::Red);
        tags.save(&doer.tags_path).unwrap();
        doer.rename(&a, "c.txt").unwrap();
        let c = folder.0.join("c.txt");
        assert!(c.exists() && !a.exists());
        assert!(matches!(news.try_recv(), Ok(News::Renamed(from, to)) if from == a && to == c));
        assert_eq!(
            TagStore::load_or_default(&doer.tags_path).tags_for(&c),
            [TagColor::Red]
        );
        doer.undo(false).unwrap();
        assert!(a.exists() && !c.exists());
        doer.undo(true).unwrap();
        assert!(c.exists());
        // Another file took the old name meanwhile: undoing would replace it.
        folder.file("a.txt", "new");
        assert!(doer.undo(false).is_err());
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "new");
    }

    #[test]
    fn the_desktop_reads_its_folders_and_leaves_hidden_files_out() {
        let (user, shared) = (TestFolder::new("user"), TestFolder::new("shared"));
        user.file("note.txt", "x");
        user.file(".hidden", "x");
        std::fs::create_dir(user.0.join("Work")).unwrap();
        shared.file("App.lnk", "x");
        let items = read_desktop(&[user.0.clone(), shared.0.clone()], &TagStore::new());
        let mut names: Vec<&str> = items.iter().map(|item| item.entry.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["App.lnk", "Work", "note.txt"]);
        let app = items.iter().find(|item| item.entry.name == "App.lnk").unwrap();
        assert_eq!(app.label, "App", "a shortcut shows no extension");
        assert!(items.iter().all(|item| item.opened > 0));
    }

    #[test]
    fn a_new_folder_takes_the_chosen_files_in_and_gives_them_back() {
        let folder = TestFolder::new("folder");
        let (a, b) = (folder.file("a.txt", "A"), folder.file("b.txt", "B"));
        let (doer, news) = folder.doer();
        doer.new_folder(vec![a.clone(), b.clone()]).unwrap();
        let Ok(News::Made(made, true)) = news.try_recv() else {
            panic!("it is named at once");
        };
        assert!(made.join("a.txt").exists() && made.join("b.txt").exists());
        assert!(!a.exists());
        doer.undo(false).unwrap();
        assert!(a.exists() && b.exists());
    }

    #[test]
    fn undo_never_touches_a_file_that_was_there_before() {
        let (here, there) = (TestFolder::new("here"), TestFolder::new("there"));
        let (old, new) = (here.file("x.txt", "old"), there.file("x.txt", "new"));
        let other = there.file("y.txt", "y");
        // `x.txt` is taken: whatever the user answers, it is not told as moved.
        let plan = plan_moves(&[new, other.clone()], &here.0);
        assert_eq!(plan, [(other, here.0.join("y.txt"))]);
        assert_eq!(std::fs::read_to_string(old).unwrap(), "old");
        // Two files of one name cannot both be told apart later.
        let twins = [there.0.join("a").join("z"), there.0.join("b").join("z")];
        assert!(plan_moves(&twins, &here.0).is_empty());
    }

    #[test]
    fn undoing_a_new_folder_never_takes_what_is_in_it() {
        let folder = TestFolder::new("used");
        let (doer, news) = folder.doer();
        doer.new_folder(Vec::new()).unwrap();
        let Ok(News::Made(made, _)) = news.try_recv() else {
            panic!("made");
        };
        std::fs::write(made.join("work.txt"), "W").unwrap();
        assert!(doer.undo(false).is_err());
        assert!(made.join("work.txt").exists());
        // Emptied, it goes: what failed can be tried again.
        std::fs::remove_file(made.join("work.txt")).unwrap();
        doer.undo(false).unwrap();
        assert!(!made.exists());
    }

    #[test]
    fn tags_that_cannot_be_read_are_not_written_over() {
        let folder = TestFolder::new("tags");
        let a = folder.file("a.txt", "A");
        let (doer, _news) = folder.doer();
        std::fs::write(&doer.tags_path, "half a fi").unwrap();
        doer.rename(&a, "b.txt").unwrap();
        assert!(doer.read_tags().is_err());
        assert_eq!(std::fs::read_to_string(&doer.tags_path).unwrap(), "half a fi");
    }

    #[test]
    fn a_duplicate_stands_beside_the_first_one() {
        let folder = TestFolder::new("duplicate");
        let a = folder.file("a.txt", "A");
        let (doer, _news) = folder.doer();
        doer.duplicate(std::slice::from_ref(&a)).unwrap();
        doer.duplicate(std::slice::from_ref(&a)).unwrap();
        let count = std::fs::read_dir(&folder.0)
            .unwrap()
            .filter(|entry| {
                let path = entry.as_ref().unwrap().path();
                std::fs::read_to_string(path).is_ok_and(|text| text == "A")
            })
            .count();
        assert_eq!(count, 3);
    }

    #[test]
    fn an_archive_keeps_names_in_any_language() {
        let folder = TestFolder::new("zip");
        let a = folder.file("Orçamento — 2026.txt", "A");
        let b = folder.file("-c.txt", "B");
        let archive = folder.0.join("out.zip");
        compress(&[a, b], &archive).unwrap();
        let bytes = std::fs::read(&archive).unwrap();
        assert_eq!(&bytes[..2], b"PK");
        let has = |name: &str| {
            bytes
                .windows(name.len())
                .any(|part| part == name.as_bytes())
        };
        assert!(has("Orçamento — 2026.txt") && has("-c.txt"));
        assert!(compress(&[folder.0.join("missing")], &folder.0.join("no.zip")).is_err());
        assert!(!folder.0.join("no.zip").exists());
    }

    #[test]
    fn a_free_name_counts_up() {
        let folder = TestFolder::new("name");
        folder.file("x.zip", "");
        folder.file("x 2.zip", "");
        assert_eq!(free_name(&folder.0, "x", ".zip"), folder.0.join("x 3.zip"));
        assert_eq!(free_name(&folder.0, "y", ".zip"), folder.0.join("y.zip"));
    }
}
