//! What the Finder can be told to do: one list for the menus of the right button, for the menu
//! bar and for the keys, so that a command is called the same, and can be done or not, in all.

use std::path::{Path, PathBuf};

use finder_core::{FinderLocation, FinderModel, GroupBy, PickerFilter, PictureFormat, SearchFilter, SearchKind, SortColumn, TagColor, ViewMode, is_in_the_trash};
use shell_core::i18n::{
    active_language, app_menu_strings, desktop_strings, fill, finder_strings, short_name, ui_strings,
};
use shell_ports::{DiskKind, DiskState, DriveVolume, KnownFolderKind};
use shell_ui::{GlassMenuEntry, GlassMenuIcon};

use super::{
    ContextMenuKind, DirtyRegion, FinderController, FinderEffect, KeyCode, Modifiers,
};

/// Something the Finder does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinderCommand {
    // Files.
    NewWindow,
    NewFolder,
    NewFolderWithSelection,
    NewTab,
    Open,
    OpenInNewTab,
    OpenInNewWindow,
    /// One of the programs of [`MenuFacts::programs`].
    OpenWith(u8),
    OpenWithOther,
    CloseTab,
    CloseOtherTabs,
    CloseWindow,
    GetInfo,
    /// One window for all that is selected.
    SummaryInfo,
    Rename,
    Compress,
    Extract,
    Duplicate,
    MakeAlias,
    QuickLook,
    Print,
    ShowOriginal,
    AddToSidebar,
    AddToDock,
    /// Turns pictures a quarter, to the right or to the left.
    Turn { right: bool },
    MakePdf,
    ConvertTo(PictureFormat),
    RemoveFromSidebar,
    RemoveSavedSearch(u8),
    Trash,
    DeletePermanent,
    /// Out of the Recycle Bin, to where it was.
    PutBack,
    EmptyTrash,
    Eject,
    EraseDisk,
    Find,
    SaveSearch,
    /// Only these of the files of a search, or any.
    SearchKind(Option<SearchKind>),
    SearchDays(Option<u16>),
    SearchOver(Option<u16>),
    /// One of the kinds of file that a picker lets one choose from.
    PickerFilter(u8),
    ToggleTag(u8),
    OpenInTerminal,
    RevealInExplorer,
    // Editing.
    Undo,
    Redo,
    Cut,
    Copy,
    CopyPath,
    Paste,
    MoveHere,
    ShowClipboard,
    SelectAll,
    DeselectAll,
    // What is shown.
    ShowAs(ViewMode),
    UseGroups,
    GroupBy(GroupBy),
    SortBy(SortColumn),
    ToggleColumn(SortColumn),
    ToggleFoldersFirst,
    ToggleHidden,
    ToggleSidebar,
    TogglePreviewPane,
    TogglePathBar,
    ToggleStatusBar,
    ToggleTabBar,
    TextSize(u8),
    GridSpacing(Spacing),
    LabelsOnTheRight(bool),
    ToggleItemInfo,
    ToggleAllSizes,
    ZoomIn,
    ZoomOut,
    ActualSize,
    Refresh,
    // Where to go.
    Back,
    Forward,
    EnclosingFolder,
    EnclosingFolderInNewWindow,
    GoTo(Place),
    /// One of the recent folders.
    GoToRecent(u8),
    ClearRecentFolders,
    GoToFolder,
    ConnectToServer,
    NextTab,
    PreviousTab,
}

/// How far apart the icons are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spacing {
    Tight,
    Normal,
    Wide,
}

impl Spacing {
    const ALL: [Self; 3] = [Self::Tight, Self::Normal, Self::Wide];

    const fn factor(self) -> f32 {
        match self {
            Self::Tight => 0.6,
            Self::Normal => 1.0,
            Self::Wide => 1.7,
        }
    }
}

/// A place the *Go* menu has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Recents,
    Documents,
    Desktop,
    Downloads,
    Home,
    Pictures,
    Music,
    Videos,
    ThisPc,
    Applications,
    Trash,
}

impl Place {
    const fn folder(self) -> Option<KnownFolderKind> {
        Some(match self {
            Self::Documents => KnownFolderKind::Documents,
            Self::Desktop => KnownFolderKind::Desktop,
            Self::Downloads => KnownFolderKind::Downloads,
            Self::Home => KnownFolderKind::Home,
            Self::Pictures => KnownFolderKind::Pictures,
            Self::Music => KnownFolderKind::Music,
            Self::Videos => KnownFolderKind::Videos,
            Self::Recents | Self::ThisPc | Self::Applications | Self::Trash => return None,
        })
    }

    fn location(self, model: &FinderModel) -> Option<FinderLocation> {
        match self {
            Self::Recents => Some(FinderLocation::Recents),
            Self::ThisPc => Some(FinderLocation::ThisPc),
            Self::Applications => Some(FinderLocation::Applications),
            Self::Trash => Some(FinderLocation::Trash),
            _ => {
                let kind = self.folder()?;
                let (_, _, path) = model.known_folders.iter().find(|(known, _, _)| *known == kind)?;
                Some(FinderLocation::Directory(path.clone()))
            }
        }
    }
}

/// What only the program knows of what a menu is about.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MenuFacts {
    /// Whether the clipboard has files.
    pub can_paste: bool,
    /// The programs that open the file, the usual one first.
    pub programs: Vec<String>,
}

/// The pictures that can be put in a PDF or made into another kind of file.
const PICTURES: [&str; 14] = [
    "jpg", "jpeg", "jpe", "jfif", "png", "bmp", "dib", "tif", "tiff", "gif", "webp", "heic", "heif", "avif",
];
/// The ones that can also be turned, which are written as they were.
const TURNED: [&str; 9] = ["jpg", "jpeg", "jpe", "jfif", "png", "bmp", "dib", "tif", "tiff"];

/// The files a command is for, and what matters of them.
struct Chosen<'a> {
    paths: &'a [PathBuf],
    is_dir: bool,
}

impl Chosen<'_> {
    fn one(&self) -> Option<&Path> {
        match self.paths {
            [one] => Some(one),
            _ => None,
        }
    }

    /// Whether all of them, and there is one, have one of the extensions of `known`.
    fn are_all(&self, known: &[&str]) -> bool {
        let is_known = |path: &PathBuf| {
            path.extension().is_some_and(|extension| known.iter().any(|known| extension.eq_ignore_ascii_case(known)))
        };
        !self.is_dir && !self.paths.is_empty() && self.paths.iter().all(is_known)
    }

    fn has_extension(&self, known: &[&str]) -> bool {
        self.one().and_then(Path::extension).is_some_and(|extension| {
            known.iter().any(|known| extension.eq_ignore_ascii_case(known))
        })
    }
}

/// How a command is shown just now.
struct Face {
    label: String,
    icon: GlassMenuIcon,
    keys: Option<&'static str>,
    checked: bool,
    enabled: bool,
    destructive: bool,
}

/// The rows of a menu and what each does: the number of a row is its place here, from 1.
struct Rows<'a> {
    ctrl: &'a FinderController,
    facts: &'a MenuFacts,
    chosen: Chosen<'a>,
    /// Whether a row says which keys do the same.
    keys: bool,
    entries: Vec<GlassMenuEntry>,
    commands: Vec<FinderCommand>,
}

impl Rows<'_> {
    fn add(&mut self, command: FinderCommand) {
        let face = self.ctrl.face_of(command, &self.chosen, self.facts);
        self.commands.push(command);
        self.entries.push(GlassMenuEntry::Item {
            id: self.commands.len() as u32,
            label: face.label,
            icon: face.icon,
            shortcut_text: face.keys.filter(|_| self.keys).map(str::to_string),
            checked: face.checked,
            destructive: face.destructive,
            enabled: face.enabled,
        });
    }

    fn all(&mut self, commands: impl IntoIterator<Item = FinderCommand>) {
        for command in commands {
            self.add(command);
        }
    }

    fn line(&mut self) {
        if !matches!(self.entries.last(), None | Some(GlassMenuEntry::Separator)) {
            self.entries.push(GlassMenuEntry::Separator);
        }
    }

    fn submenu(&mut self, label: &str, icon: GlassMenuIcon, fill: impl FnOnce(&mut Self)) {
        let outside = std::mem::take(&mut self.entries);
        fill(self);
        let items = std::mem::replace(&mut self.entries, outside);
        if !items.is_empty() {
            self.entries.push(GlassMenuEntry::Submenu { label: label.to_string(), icon, items });
        }
    }

    fn finished(mut self) -> (Vec<GlassMenuEntry>, Vec<FinderCommand>) {
        if self.entries.last() == Some(&GlassMenuEntry::Separator) {
            self.entries.pop();
        }
        (self.entries, self.commands)
    }

    fn open_with(&mut self) {
        if self.chosen.is_dir || self.chosen.paths.is_empty() {
            return;
        }
        let programs = self.facts.programs.len().min(24) as u8;
        self.submenu(desktop_strings().open_with, GlassMenuIcon::OpenWith, |rows| {
            rows.all((0..programs).map(FinderCommand::OpenWith));
            rows.line();
            rows.add(FinderCommand::OpenWithOther);
        });
    }

    /// What is done to pictures, where all that is selected are.
    fn quick_actions(&mut self) {
        if !self.chosen.are_all(&PICTURES) {
            return;
        }
        let t = finder_strings();
        self.submenu(t.quick_actions, GlassMenuIcon::QuickActions, |rows| {
            rows.all([false, true].map(|right| FinderCommand::Turn { right }));
            rows.line();
            rows.add(FinderCommand::MakePdf);
            rows.submenu(t.convert_image, GlassMenuIcon::Pictures, |rows| {
                rows.all(PictureFormat::ALL.map(FinderCommand::ConvertTo));
            });
        });
    }

    fn tags(&mut self) {
        self.submenu(finder_strings().tags, GlassMenuIcon::Tag, |rows| {
            rows.all((0..TagColor::ALL.len() as u8).map(FinderCommand::ToggleTag));
        });
    }

    fn arrangement(&mut self) {
        self.sorting();
        self.grouping();
    }

    fn sorting(&mut self) {
        self.submenu(finder_strings().sort_by, GlassMenuIcon::Sort, |rows| {
            rows.all(SortColumn::ALL.map(FinderCommand::SortBy));
            rows.line();
            rows.add(FinderCommand::ToggleFoldersFirst);
        });
    }

    fn grouping(&mut self) {
        if self.ctrl.model.config.view_mode != ViewMode::Columns {
            self.submenu(finder_strings().group_by, GlassMenuIcon::None, |rows| {
                rows.all(GroupBy::ALL.map(FinderCommand::GroupBy));
            });
        }
    }

    /// What *Show View Options* has on macOS.
    fn view_options(&mut self) {
        let t = finder_strings();
        let view = self.ctrl.model.config.view_mode;
        if matches!(view, ViewMode::Columns | ViewMode::Gallery) {
            return;
        }
        self.submenu(t.view_options, GlassMenuIcon::Settings, |rows| {
            if view == ViewMode::List {
                rows.submenu(t.list_columns, GlassMenuIcon::ViewList, |rows| {
                    rows.all(SortColumn::ALL.into_iter().skip(1).map(FinderCommand::ToggleColumn));
                });
            } else {
                rows.submenu(t.grid_spacing, GlassMenuIcon::ViewIcons, |rows| {
                    rows.all(Spacing::ALL.map(FinderCommand::GridSpacing));
                });
                rows.submenu(t.label_position, GlassMenuIcon::None, |rows| {
                    rows.all([false, true].map(FinderCommand::LabelsOnTheRight));
                });
            }
            rows.submenu(t.text_size, GlassMenuIcon::None, |rows| {
                rows.all(finder_core::TEXT_SIZES.map(FinderCommand::TextSize));
            });
            rows.submenu(t.icon_size, GlassMenuIcon::None, |rows| {
                rows.all([FinderCommand::ZoomIn, FinderCommand::ZoomOut, FinderCommand::ActualSize]);
            });
            rows.line();
            if view == ViewMode::Icons {
                rows.add(FinderCommand::ToggleItemInfo);
            }
            if view == ViewMode::List {
                rows.add(FinderCommand::ToggleAllSizes);
            }
        });
    }

    /// What can be done to the disk that is chosen.
    fn of_a_disk(&mut self) {
        let disk = self.chosen.one().and_then(|path| self.ctrl.model.disk_at(path));
        let (ejects, erases) =
            (disk.is_some_and(|disk| disk.kind.ejects()), disk.is_some_and(can_be_erased));
        if ejects {
            self.add(FinderCommand::Eject);
        }
        if erases {
            self.add(FinderCommand::EraseDisk);
        }
    }

    fn views(&mut self) {
        self.all(ViewMode::ALL.map(FinderCommand::ShowAs));
    }
}

impl FinderController {
    /// How `command` looks for the files `chosen`.
    fn face_of(&self, command: FinderCommand, chosen: &Chosen<'_>, facts: &MenuFacts) -> Face {
        use FinderCommand as C;
        use GlassMenuIcon as Icon;
        let (t, d) = (finder_strings(), desktop_strings());
        let (u, a) = (ui_strings(active_language()), app_menu_strings(active_language()));
        let config = &self.model.config;
        let tab = self.model.active_tab();
        let (some, one) = (!chosen.paths.is_empty(), chosen.one().is_some());
        // What can be done to files, but not to a whole disk.
        let loose = some && !super::has_disk(chosen.paths);
        let writable = self.current_writable_dir().is_some();
        let in_the_trash = super::has_trash(chosen.paths);
        let (mut checked, mut enabled, mut destructive) = (false, true, false);
        let mut own = None;
        let (label, icon, keys): (&str, Icon, Option<&'static str>) = match command {
            C::NewWindow => (u.new_finder_window, Icon::NewWindow, Some("Ctrl+N")),
            C::NewFolder => {
                enabled = writable;
                (t.new_folder, Icon::NewFolder, Some("Ctrl+Shift+N"))
            }
            C::NewFolderWithSelection => {
                enabled = loose && writable;
                own = Some(fill(d.new_folder_with, &[&chosen.paths.len()]));
                ("", Icon::FolderOfChosen, Some("Ctrl+Alt+N"))
            }
            C::NewTab => (t.new_tab, Icon::NewTab, Some("Ctrl+T")),
            C::Open => {
                enabled = some;
                (t.open, Icon::Open, Some("Enter"))
            }
            C::OpenInNewTab => {
                enabled = one && chosen.is_dir;
                (t.open_in_new_tab, Icon::OpenInTab, None)
            }
            C::OpenInNewWindow => {
                enabled = one && chosen.is_dir;
                (t.open_in_new_window, Icon::OpenInWindow, None)
            }
            C::OpenWith(at) => {
                let name = facts.programs.get(usize::from(at)).map_or("", String::as_str);
                own = Some(if at == 0 { fill(d.usual_program, &[&name]) } else { name.to_string() });
                ("", Icon::None, None)
            }
            C::OpenWithOther => (d.other_program, Icon::None, None),
            C::CloseTab => (a.close_tab, Icon::CloseTab, Some("Ctrl+W")),
            C::CloseOtherTabs => {
                enabled = self.model.tabs.len() > 1;
                (t.close_other_tabs, Icon::CloseOthers, None)
            }
            C::CloseWindow => (u.close_window, Icon::CloseWindow, Some("Alt+F4")),
            C::GetInfo => {
                enabled = some || writable;
                (d.get_info, Icon::Info, Some("Ctrl+I"))
            }
            C::SummaryInfo => {
                enabled = some && !one;
                (t.summary_info, Icon::Summary, Some("Ctrl+Alt+I"))
            }
            C::Rename => {
                let disk = chosen.one().and_then(|path| self.model.disk_at(path));
                enabled = loose || disk.is_some_and(super::can_be_named);
                if chosen.paths.len() > 1 {
                    own = Some(fill(t.batch_rename_menu, &[&chosen.paths.len()]));
                }
                (t.rename, Icon::Rename, Some("F2"))
            }
            C::Compress => {
                enabled = loose;
                if let Some(name) = chosen.one().and_then(Path::file_name) {
                    own = Some(fill(d.compress_one, &[&short_name(&name.to_string_lossy())]));
                }
                (d.compress, Icon::Compress, None)
            }
            C::Extract => {
                enabled = is_archive(chosen);
                (t.extract, Icon::Extract, None)
            }
            C::Duplicate => {
                enabled = loose;
                (t.duplicate, Icon::Duplicate, Some("Ctrl+D"))
            }
            C::MakeAlias => {
                enabled = loose;
                (d.make_alias, Icon::Alias, None)
            }
            C::QuickLook => {
                enabled = one;
                if let Some(name) = chosen.one().and_then(Path::file_name) {
                    own = Some(fill(t.quick_look_one, &[&short_name(&name.to_string_lossy())]));
                }
                (t.quick_look, Icon::QuickLook, Some(u.key_space))
            }
            C::Print => {
                enabled = some && !chosen.is_dir;
                (u.print, Icon::Print, Some("Ctrl+P"))
            }
            C::ShowOriginal => {
                enabled = chosen.has_extension(&["lnk"]);
                (t.show_original, Icon::Reveal, None)
            }
            C::AddToSidebar => {
                enabled = one && loose && chosen.is_dir;
                (t.add_to_sidebar, Icon::SidebarAdd, None)
            }
            C::AddToDock => {
                enabled = one && loose && chosen.is_dir;
                (t.add_to_dock, Icon::Pin, None)
            }
            C::Turn { right } => {
                enabled = chosen.are_all(&TURNED);
                (if right { t.turn_right } else { t.turn_left }, if right { Icon::TurnRight } else { Icon::TurnLeft }, None)
            }
            C::MakePdf => (t.create_pdf, Icon::Pdf, None),
            C::ConvertTo(PictureFormat::Jpeg) => (t.format_jpeg, Icon::None, None),
            C::ConvertTo(PictureFormat::Png) => (t.format_png, Icon::None, None),
            C::ShowClipboard => (t.show_clipboard, Icon::Clipboard, None),
            C::RemoveFromSidebar | C::RemoveSavedSearch(_) => (t.remove_from_sidebar, Icon::SidebarRemove, None),
            C::Trash => {
                (enabled, destructive) = (loose, true);
                (t.move_to_trash, Icon::Trash, Some("Del"))
            }
            C::DeletePermanent => {
                (enabled, destructive) = (loose, true);
                (t.delete_permanently, Icon::Delete, Some("Shift+Del"))
            }
            C::PutBack => {
                enabled = some && in_the_trash;
                (t.put_back, Icon::Undo, Some("Ctrl+Backspace"))
            }
            C::EmptyTrash => {
                destructive = true;
                enabled = !self.is_the_trash_on_show() || tab.is_loading || tab.visible_len() > 0;
                (t.empty_bin, Icon::EmptyTrash, Some("Ctrl+Shift+Backspace"))
            }
            C::Eject => {
                let disk = self.disk_to_eject(chosen.paths);
                enabled = disk.is_some();
                own = disk.map(|disk| {
                    let name = if disk.label.is_empty() { &disk.display_name } else { &disk.label };
                    fill(d.eject_one, &[name])
                });
                (d.eject, Icon::Eject, Some("Ctrl+E"))
            }
            C::EraseDisk => {
                let disk = chosen.one().and_then(|path| self.model.disk_at(path));
                enabled = disk.is_some_and(can_be_erased);
                destructive = true;
                (t.erase_disk, Icon::Erase, None)
            }
            C::Find => (u.find, Icon::Search, Some("Ctrl+F")),
            C::SaveSearch => {
                enabled = matches!(tab.location, FinderLocation::Search { .. });
                (t.save_search, Icon::SmartFolder, None)
            }
            C::SearchKind(kind) => {
                checked = self.search_filter().kind == kind;
                (kind.map_or(t.any_kind, SearchKind::label), Icon::None, None)
            }
            C::SearchDays(days) => {
                checked = self.search_filter().days == days;
                (days.map_or(t.any_kind, SearchFilter::days_label), Icon::None, None)
            }
            C::SearchOver(megabytes) => {
                checked = self.search_filter().over_mb == megabytes;
                own = megabytes.map(SearchFilter::size_label);
                (t.any_kind, Icon::None, None)
            }
            C::PickerFilter(at) => {
                let at = usize::from(at);
                let picker = self.model.picker.as_ref();
                checked = picker.is_some_and(|picker| picker.active_filter == at);
                own = picker.and_then(|picker| picker.filters.get(at)).map(PickerFilter::display_label);
                (t.picker_all_files, Icon::None, None)
            }
            C::ToggleTag(at) => {
                let color = TagColor::ALL[usize::from(at) % TagColor::ALL.len()];
                enabled = some;
                checked = chosen
                    .paths
                    .first()
                    .is_some_and(|path| self.model.tag_store.tags_for(path).contains(&color));
                (color.label(), Icon::Dot(color.rgb()), None)
            }
            C::OpenInTerminal => {
                enabled = some || writable;
                (t.open_in_terminal, Icon::Terminal, None)
            }
            C::RevealInExplorer => {
                enabled = some || writable;
                (t.reveal_in_explorer, Icon::Explorer, None)
            }
            C::Undo => {
                own = self.model.undo_stack.peek_undo_label().map(str::to_string);
                enabled = own.is_some();
                (t.undo, Icon::Undo, Some("Ctrl+Z"))
            }
            C::Redo => {
                own = self.model.undo_stack.peek_redo_label().map(str::to_string);
                enabled = own.is_some();
                (t.redo, Icon::Redo, Some("Ctrl+Y"))
            }
            C::Cut => {
                enabled = loose;
                (t.cut, Icon::Cut, Some("Ctrl+X"))
            }
            C::Copy => {
                enabled = some;
                (t.copy, Icon::Copy, Some("Ctrl+C"))
            }
            C::CopyPath => {
                enabled = some;
                (t.copy_path, Icon::CopyPath, Some("Ctrl+Alt+C"))
            }
            C::Paste => {
                enabled = facts.can_paste && writable;
                (t.paste, Icon::Paste, Some("Ctrl+V"))
            }
            C::MoveHere => {
                enabled = facts.can_paste && writable;
                (t.move_here, Icon::MoveHere, Some("Ctrl+Alt+V"))
            }
            C::SelectAll => {
                enabled = tab.visible_len() > 0 && config.view_mode != ViewMode::Columns;
                (u.select_all, Icon::SelectAll, Some("Ctrl+A"))
            }
            C::DeselectAll => {
                enabled = !tab.selection.is_empty();
                (t.deselect_all, Icon::DeselectAll, Some("Ctrl+Alt+A"))
            }
            C::ShowAs(view) => {
                checked = config.view_mode == view;
                match view {
                    ViewMode::Icons => (u.as_icons, Icon::ViewIcons, Some("Ctrl+1")),
                    ViewMode::List => (u.as_list, Icon::ViewList, Some("Ctrl+2")),
                    ViewMode::Columns => (u.as_columns, Icon::ViewColumns, Some("Ctrl+3")),
                    ViewMode::Gallery => (t.as_gallery, Icon::ViewGallery, Some("Ctrl+4")),
                }
            }
            C::UseGroups => {
                checked = tab.grouping.by != GroupBy::None;
                enabled = config.view_mode != ViewMode::Columns;
                (t.use_groups, Icon::Group, Some("Ctrl+Alt+0"))
            }
            C::GroupBy(by) => {
                checked = tab.grouping.by == by;
                (by.label(), Icon::None, None)
            }
            C::SortBy(column) => {
                checked = self.model.active_sort().0 == column;
                let keys = match column {
                    SortColumn::Name => "Ctrl+Alt+1",
                    SortColumn::Kind => "Ctrl+Alt+2",
                    SortColumn::LastOpened => "Ctrl+Alt+3",
                    SortColumn::DateAdded => "Ctrl+Alt+4",
                    SortColumn::Modified => "Ctrl+Alt+5",
                    SortColumn::Size => "Ctrl+Alt+6",
                    SortColumn::Tags => "Ctrl+Alt+7",
                };
                (column.label(), Icon::None, Some(keys))
            }
            C::ToggleColumn(column) => {
                checked = config.list_columns.contains(&column);
                (column.label(), Icon::None, None)
            }
            C::ToggleFoldersFirst => {
                checked = config.folders_first;
                (t.folders_on_top, Icon::FoldersFirst, None)
            }
            C::ToggleHidden => {
                checked = config.show_hidden;
                (t.show_hidden, Icon::HiddenFiles, Some("Ctrl+H"))
            }
            C::ToggleSidebar => {
                checked = config.show_sidebar;
                (t.show_sidebar, Icon::Sidebar, Some("Ctrl+Alt+S"))
            }
            C::TogglePreviewPane => {
                checked = config.show_preview_pane;
                (t.show_preview, Icon::PreviewPane, Some("Ctrl+Shift+I"))
            }
            C::TogglePathBar => {
                checked = config.show_path_bar;
                (t.show_path_bar, Icon::None, Some("Ctrl+Shift+P"))
            }
            C::ToggleStatusBar => {
                checked = config.show_status_bar;
                (t.show_status_bar, Icon::None, Some("Ctrl+/"))
            }
            C::ToggleTabBar => {
                checked = config.show_tab_bar || self.model.tabs.len() > 1;
                enabled = self.model.tabs.len() < 2;
                (t.show_tab_bar, Icon::None, Some("Ctrl+Shift+T"))
            }
            C::TextSize(points) => {
                checked = config.text_size == points;
                own = Some(points.to_string());
                ("", Icon::None, None)
            }
            C::GridSpacing(spacing) => {
                checked = (config.grid_spacing - spacing.factor()).abs() < 0.05;
                let label = match spacing {
                    Spacing::Tight => t.spacing_tight,
                    Spacing::Normal => t.spacing_normal,
                    Spacing::Wide => t.spacing_wide,
                };
                (label, Icon::None, None)
            }
            C::LabelsOnTheRight(right) => {
                checked = config.labels_on_the_right == right;
                (if right { t.label_right } else { t.label_below }, Icon::None, None)
            }
            C::ToggleItemInfo => {
                checked = config.show_item_info;
                (t.show_item_info, Icon::None, None)
            }
            C::ToggleAllSizes => {
                checked = config.calculate_all_sizes;
                (t.calculate_all_sizes, Icon::None, None)
            }
            C::ZoomIn => {
                enabled = config.user_zoom_scale < 2.0;
                (u.zoom_in, Icon::ZoomIn, Some("Ctrl++"))
            }
            C::ZoomOut => {
                enabled = config.user_zoom_scale > 0.75;
                (u.zoom_out, Icon::ZoomOut, Some("Ctrl+-"))
            }
            C::ActualSize => {
                enabled = (config.user_zoom_scale - 1.0).abs() > 0.001;
                (u.actual_size, Icon::ActualSize, Some("Ctrl+0"))
            }
            C::Refresh => (u.refresh, Icon::Refresh, Some("Ctrl+R")),
            C::Back => {
                enabled = tab.can_go_back();
                (a.back, Icon::Back, Some("Ctrl+["))
            }
            C::Forward => {
                enabled = tab.can_go_forward();
                (a.forward, Icon::Forward, Some("Ctrl+]"))
            }
            C::EnclosingFolder => {
                enabled = self.enclosing_folder().is_some();
                (a.enclosing_folder, Icon::ParentFolder, Some("Alt+Up"))
            }
            C::EnclosingFolderInNewWindow => {
                enabled = self.enclosing_folder().is_some();
                (t.open_in_new_window, Icon::OpenInWindow, Some("Ctrl+Alt+Up"))
            }
            C::GoTo(place) => {
                enabled = place.location(&self.model).is_some();
                match place {
                    Place::Recents => (t.recents, Icon::Recents, Some("Ctrl+Shift+F")),
                    Place::Documents => (t.documents, Icon::File, Some("Ctrl+Shift+O")),
                    Place::Desktop => (t.desktop, Icon::Desktop, Some("Ctrl+Shift+D")),
                    Place::Downloads => (t.downloads, Icon::Downloads, Some("Ctrl+Alt+L")),
                    Place::Home => (t.home, Icon::Home, Some("Ctrl+Shift+H")),
                    Place::Pictures => (t.pictures, Icon::Pictures, None),
                    Place::Music => (t.music, Icon::Music, None),
                    Place::Videos => (t.videos, Icon::Videos, None),
                    Place::ThisPc => (t.this_pc, Icon::Computer, Some("Ctrl+Shift+C")),
                    Place::Applications => (t.applications, Icon::Applications, Some("Ctrl+Shift+A")),
                    Place::Trash => (t.recycle_bin, Icon::Trash, None),
                }
            }
            C::GoToRecent(at) => {
                own = config
                    .recent_folders
                    .get(usize::from(at))
                    .map(|folder| finder_core::model::directory_display_title(folder));
                ("", Icon::Folder, None)
            }
            C::ClearRecentFolders => {
                enabled = !config.recent_folders.is_empty();
                (t.clear_menu, Icon::None, None)
            }
            C::GoToFolder => (t.go_to_folder, Icon::GoToFolder, Some("Ctrl+Shift+G")),
            C::ConnectToServer => (t.connect_to_server, Icon::Server, Some("Ctrl+K")),
            C::NextTab => {
                enabled = self.model.tabs.len() > 1;
                (a.next_tab, Icon::NextTab, Some("Ctrl+Tab"))
            }
            C::PreviousTab => {
                enabled = self.model.tabs.len() > 1;
                (a.previous_tab, Icon::PreviousTab, Some("Ctrl+Shift+Tab"))
            }
        };
        enabled &= !in_the_trash || !is_for_files_in_use(command);
        let label = own.unwrap_or_else(|| label.to_string());
        Face { label, icon, keys, checked, enabled, destructive }
    }

    fn rows<'a>(&'a self, chosen: Chosen<'a>, facts: &'a MenuFacts) -> Rows<'a> {
        Rows { ctrl: self, facts, chosen, keys: true, entries: Vec::new(), commands: Vec::new() }
    }

    /// The menu of the right button or of a button, and what each row does by its number, from 1.
    /// `paths` are the files it is for.
    pub fn context_menu(
        &self,
        kind: &ContextMenuKind,
        paths: &[PathBuf],
        facts: &MenuFacts,
    ) -> (Vec<GlassMenuEntry>, Vec<FinderCommand>) {
        use FinderCommand as C;
        let is_dir = match kind {
            ContextMenuKind::Item { is_single_dir, .. }
            | ContextMenuKind::ToolbarMore { is_single_dir, .. } => *is_single_dir,
            ContextMenuKind::PathBarSegment { .. } | ContextMenuKind::SidebarFavorite { .. } => true,
            _ => false,
        };
        let mut rows = self.rows(Chosen { paths, is_dir }, facts);
        rows.keys = !matches!(kind, ContextMenuKind::ToolbarMore { .. });
        let config = &self.model.config;
        match kind {
            ContextMenuKind::ToolbarTags { .. } => {
                rows.all((0..TagColor::ALL.len() as u8).map(C::ToggleTag));
            }
            ContextMenuKind::SidebarFavorite { path } => {
                rows.all([C::Open, C::OpenInNewTab, C::OpenInNewWindow]);
                rows.line();
                if self.model.is_pinned_favorite(path) {
                    rows.add(C::RemoveFromSidebar);
                }
                rows.of_a_disk();
                rows.add(C::GetInfo);
            }
            ContextMenuKind::SidebarTrash => {
                rows.add(C::GoTo(Place::Trash));
                rows.line();
                rows.add(C::EmptyTrash);
            }
            // What macOS has there; the rest is in the menu bar.
            ContextMenuKind::ToolbarMore { is_the_folder_on_show: true, .. } => {
                rows.all([C::NewFolder, C::OpenInNewTab]);
                if self.is_the_trash_on_show() {
                    rows.add(C::EmptyTrash);
                }
                rows.line();
                rows.all([C::GetInfo, C::QuickLook]);
                rows.line();
                if config.view_mode != ViewMode::Columns {
                    rows.add(C::UseGroups);
                }
                rows.sorting();
                if self.model.active_tab().grouping.by != GroupBy::None {
                    rows.grouping();
                }
                rows.view_options();
            }
            ContextMenuKind::Item { .. } | ContextMenuKind::ToolbarMore { .. } if super::has_trash(paths) => {
                if paths.len() == 1 {
                    rows.add(C::QuickLook);
                }
                rows.add(C::PutBack);
                rows.line();
                rows.all([C::DeletePermanent, C::EmptyTrash]);
            }
            ContextMenuKind::SavedSearch { at } => rows.add(C::RemoveSavedSearch(*at)),
            ContextMenuKind::SearchFilter => {
                let t = finder_strings();
                rows.submenu(t.kind, GlassMenuIcon::None, |rows| {
                    rows.add(C::SearchKind(None));
                    rows.line();
                    rows.all(SearchKind::ALL.map(|kind| C::SearchKind(Some(kind))));
                });
                rows.submenu(t.date_modified, GlassMenuIcon::None, |rows| {
                    rows.add(C::SearchDays(None));
                    rows.line();
                    rows.all(SearchFilter::DAYS.map(|days| C::SearchDays(Some(days))));
                });
                rows.submenu(t.size, GlassMenuIcon::None, |rows| {
                    rows.add(C::SearchOver(None));
                    rows.line();
                    rows.all(SearchFilter::SIZES_MB.map(|megabytes| C::SearchOver(Some(megabytes))));
                });
            }
            ContextMenuKind::PickerFilters => {
                let filters = self.model.picker.as_ref().map_or(0, |picker| picker.filters.len());
                rows.all((0..filters.min(usize::from(u8::MAX)) as u8).map(C::PickerFilter));
            }
            ContextMenuKind::PathBarSegment { .. } => {
                rows.all([C::Open, C::OpenInNewTab, C::OpenInNewWindow]);
                rows.line();
                rows.all([C::CopyPath, C::OpenInTerminal, C::RevealInExplorer]);
            }
            ContextMenuKind::Item { .. } | ContextMenuKind::ToolbarMore { .. } if super::has_disk(paths) => {
                rows.add(C::Open);
                if is_dir {
                    rows.all([C::OpenInNewTab, C::OpenInNewWindow]);
                }
                rows.line();
                rows.of_a_disk();
                rows.line();
                if paths.len() == 1 {
                    rows.all([C::GetInfo, C::Rename]);
                }
                rows.line();
                rows.all([C::Copy, C::CopyPath]);
                rows.line();
                rows.all([C::OpenInTerminal, C::RevealInExplorer]);
            }
            ContextMenuKind::Item { .. } | ContextMenuKind::ToolbarMore { .. } => {
                rows.add(C::Open);
                if is_dir {
                    rows.all([C::OpenInNewTab, C::OpenInNewWindow]);
                }
                rows.open_with();
                if paths.len() == 1 {
                    rows.add(C::QuickLook);
                }
                if rows.chosen.has_extension(&["lnk"]) {
                    rows.add(C::ShowOriginal);
                }
                rows.line();
                rows.all([C::Cut, C::Copy, C::CopyPath]);
                if facts.can_paste {
                    rows.add(C::Paste);
                }
                rows.line();
                rows.all([C::Rename, C::Duplicate, C::MakeAlias, C::Compress]);
                if is_archive(&rows.chosen) {
                    rows.add(C::Extract);
                }
                if paths.len() > 1 {
                    rows.add(C::NewFolderWithSelection);
                }
                rows.quick_actions();
                rows.line();
                rows.tags();
                rows.line();
                rows.all([C::OpenInTerminal, C::RevealInExplorer]);
                if let [one] = paths {
                    if is_dir && self.model.is_pinned_favorite(one) {
                        rows.add(C::RemoveFromSidebar);
                    } else if is_dir {
                        rows.add(C::AddToSidebar);
                    }
                    if is_dir {
                        rows.add(C::AddToDock);
                    }
                }
                rows.add(C::GetInfo);
                rows.line();
                rows.all([C::Trash, C::DeletePermanent]);
            }
            ContextMenuKind::Background { .. } => {
                if self.current_writable_dir().is_some() {
                    rows.add(C::NewFolder);
                    if facts.can_paste {
                        rows.add(C::Paste);
                    }
                    rows.add(C::GetInfo);
                }
                if self.is_the_trash_on_show() {
                    rows.add(C::EmptyTrash);
                    rows.line();
                }
                if self.model.undo_stack.peek_undo_label().is_some() {
                    rows.add(C::Undo);
                }
                if self.model.undo_stack.peek_redo_label().is_some() {
                    rows.add(C::Redo);
                }
                rows.line();
                rows.submenu(ui_strings(active_language()).menu_view, GlassMenuIcon::None, Rows::views);
                if config.view_mode != ViewMode::Columns {
                    rows.add(C::UseGroups);
                }
                rows.arrangement();
                rows.view_options();
                rows.add(C::ToggleHidden);
                rows.line();
                rows.all([C::OpenInTerminal, C::RevealInExplorer]);
            }
        }
        rows.finished()
    }

    /// The Finder's own menus for the menu bar, each by its name.
    pub fn bar_menus(
        &self,
        facts: &MenuFacts,
    ) -> Vec<(&'static str, Vec<GlassMenuEntry>, Vec<FinderCommand>)> {
        use FinderCommand as C;
        let (t, u) = (finder_strings(), ui_strings(active_language()));
        let paths = self.selected_paths_for_active_view();
        let is_dir = paths.len() == 1 && self.is_chosen_a_folder();
        let new = || self.rows(Chosen { paths: &paths, is_dir }, facts);

        let mut file = new();
        file.all([C::NewWindow, C::NewFolder, C::NewFolderWithSelection, C::NewTab]);
        file.add(C::SaveSearch);
        file.line();
        file.all([C::Open, C::OpenInNewTab, C::OpenInNewWindow]);
        file.open_with();
        file.all([C::CloseTab, C::CloseOtherTabs, C::CloseWindow]);
        file.line();
        file.all([C::GetInfo, C::SummaryInfo, C::Rename, C::Compress, C::Extract, C::Duplicate, C::MakeAlias]);
        file.all([C::QuickLook, C::Print]);
        file.line();
        file.quick_actions();
        file.line();
        file.all([C::ShowOriginal, C::AddToSidebar, C::AddToDock]);
        file.line();
        file.add(if super::has_trash(&paths) { C::PutBack } else { C::Trash });
        file.all([C::DeletePermanent, C::EmptyTrash, C::Eject]);
        file.line();
        file.tags();
        file.line();
        file.add(C::Find);

        let mut edit = new();
        edit.all([C::Undo, C::Redo]);
        edit.line();
        edit.all([C::Cut, C::Copy, C::CopyPath, C::Paste, C::MoveHere]);
        edit.line();
        edit.all([C::SelectAll, C::DeselectAll]);
        edit.line();
        edit.add(C::ShowClipboard);

        let mut view = new();
        view.views();
        view.line();
        view.add(C::UseGroups);
        view.arrangement();
        view.view_options();
        view.line();
        view.all([C::ToggleTabBar, C::ToggleSidebar, C::TogglePreviewPane]);
        view.all([C::TogglePathBar, C::ToggleStatusBar, C::ToggleHidden]);
        view.line();
        view.all([C::ZoomIn, C::ZoomOut, C::ActualSize, C::Refresh]);

        let mut go = new();
        go.all([C::Back, C::Forward, C::EnclosingFolder]);
        go.line();
        go.all(
            [
                Place::Recents,
                Place::Documents,
                Place::Desktop,
                Place::Downloads,
                Place::Home,
                Place::Pictures,
                Place::Music,
                Place::Videos,
                Place::ThisPc,
                Place::Applications,
                Place::Trash,
            ]
            .map(C::GoTo),
        );
        go.line();
        go.submenu(t.recent_folders, GlassMenuIcon::Folder, |rows| {
            rows.all((0..self.model.config.recent_folders.len() as u8).map(C::GoToRecent));
            rows.line();
            rows.add(C::ClearRecentFolders);
        });
        go.line();
        go.all([C::GoToFolder, C::ConnectToServer, C::OpenInTerminal]);
        go.line();
        go.all([C::NextTab, C::PreviousTab]);

        [(u.menu_file, file), (u.menu_edit, edit), (u.menu_view, view), (u.menu_go, go)]
            .into_iter()
            .map(|(title, rows)| {
                let (entries, commands) = rows.finished();
                (title, entries, commands)
            })
            .collect()
    }

    /// The menu of the toolbar's "…" as things are.
    pub(super) fn toolbar_more(&self) -> ContextMenuKind {
        let paths = self.selected_paths_for_active_view();
        if paths.is_empty() {
            let folder = self.model.active_tab().location.as_dir_path();
            return ContextMenuKind::ToolbarMore {
                paths: folder.map(Path::to_path_buf).into_iter().collect(),
                is_single_dir: folder.is_some(),
                is_the_folder_on_show: true,
            };
        }
        let is_single_dir = paths.len() == 1 && self.is_chosen_a_folder();
        ContextMenuKind::ToolbarMore { paths, is_single_dir, is_the_folder_on_show: false }
    }

    fn is_chosen_a_folder(&self) -> bool {
        self.model
            .active_tab()
            .active_entry_for_view(self.model.config.view_mode)
            .is_some_and(|entry| entry.is_dir)
    }

    /// The disk that *Eject* is for: the one that is chosen or, with nothing chosen, the one on show.
    fn disk_to_eject(&self, chosen: &[PathBuf]) -> Option<&DriveVolume> {
        let disk = match chosen {
            [one] => self.model.disk_at(one),
            [] => self.model.drive_for_path(self.model.active_tab().location.as_dir_path()?),
            _ => None,
        }?;
        (disk.kind.ejects() && !self.model.ejecting.contains(&disk.root_path)).then_some(disk)
    }

    fn enclosing_folder(&self) -> Option<PathBuf> {
        let folder = self.model.active_tab().location.as_dir_path()?;
        folder.parent().map(Path::to_path_buf)
    }

    /// The command of a key that no part of the window took.
    pub(super) fn command_for(&self, key: KeyCode, mods: Modifiers) -> Option<FinderCommand> {
        use FinderCommand as C;
        if !mods.ctrl {
            return None;
        }
        let letter = match key {
            KeyCode::Char(letter) => letter.to_ascii_lowercase(),
            KeyCode::Up if mods.alt => return Some(C::EnclosingFolderInNewWindow),
            _ => return None,
        };
        Some(match (letter, mods.shift, mods.alt) {
            ('n', false, false) => C::NewWindow,
            ('n', false, true) => C::NewFolderWithSelection,
            ('o', false, false) => C::Open,
            ('o', true, false) => C::GoTo(Place::Documents),
            ('i', false, false) => C::GetInfo,
            ('i', false, true) => C::SummaryInfo,
            ('p', false, false) => C::Print,
            ('e', false, false) => C::Eject,
            ('v', false, true) => C::MoveHere,
            ('a', false, true) => C::DeselectAll,
            ('a', true, false) => C::GoTo(Place::Applications),
            ('s', false, true) => C::ToggleSidebar,
            ('/', false, false) => C::ToggleStatusBar,
            ('t', true, false) => C::ToggleTabBar,
            ('0', false, true) => C::UseGroups,
            ('1', false, true) => C::SortBy(SortColumn::Name),
            ('2', false, true) => C::SortBy(SortColumn::Kind),
            ('3', false, true) => C::SortBy(SortColumn::LastOpened),
            ('4', false, true) => C::SortBy(SortColumn::DateAdded),
            ('5', false, true) => C::SortBy(SortColumn::Modified),
            ('6', false, true) => C::SortBy(SortColumn::Size),
            ('7', false, true) => C::SortBy(SortColumn::Tags),
            ('f', true, false) => C::GoTo(Place::Recents),
            ('d', true, false) => C::GoTo(Place::Desktop),
            ('l', false, true) => C::GoTo(Place::Downloads),
            ('h', true, false) => C::GoTo(Place::Home),
            ('c', true, false) => C::GoTo(Place::ThisPc),
            ('k', false, false) => C::ConnectToServer,
            _ => return None,
        })
    }

    /// Does `command` for `paths`, unless it cannot be done now.
    /// What the search on show is kept to.
    fn search_filter(&self) -> SearchFilter {
        match self.model.active_tab().location {
            FinderLocation::Search { filter, .. } => filter,
            _ => SearchFilter::default(),
        }
    }

    pub fn run_command(
        &mut self,
        command: FinderCommand,
        paths: &[PathBuf],
        facts: &MenuFacts,
        effects: &mut Vec<FinderEffect>,
    ) {
        use FinderCommand as C;
        // What the list knows of it, for a server may take long to say.
        let chosen = self.model.active_tab().active_entry_for_view(self.model.config.view_mode);
        let is_dir = paths.len() == 1
            && match chosen.filter(|entry| entry.path == paths[0]) {
                Some(entry) => entry.is_dir,
                None => paths[0].is_dir(),
            };
        if !self.face_of(command, &Chosen { paths, is_dir }, facts).enabled {
            return;
        }
        let paths = paths.to_vec();
        let first = paths.first().cloned();
        let all = DirtyRegion::FULL;
        match command {
            C::NewWindow => effects.push(FinderEffect::OpenNewWindow(None)),
            C::NewFolder => {
                if let Some(parent) = self.current_writable_dir() {
                    effects.push(FinderEffect::CreateFolder { parent });
                }
            }
            C::NewFolderWithSelection => {
                if let Some(parent) = self.current_writable_dir() {
                    effects.push(FinderEffect::CreateFolderWith { parent, paths });
                }
            }
            C::NewTab => {
                let location = self.model.active_tab().location.clone();
                self.open_tab(location, effects);
            }
            C::Open => self.open_paths(paths, effects),
            C::OpenInNewTab => {
                if let Some(folder) = first {
                    self.open_tab(FinderLocation::Directory(folder), effects);
                }
            }
            C::OpenInNewWindow => effects.push(FinderEffect::OpenNewWindow(first)),
            C::OpenWith(at) => {
                if let Some(program) = facts.programs.get(usize::from(at)).cloned() {
                    effects.push(FinderEffect::OpenWith { paths, program });
                }
            }
            C::OpenWithOther => effects.extend(first.map(FinderEffect::OpenWithOther)),
            C::CloseTab => {
                if self.model.close_tab(self.model.active_tab) {
                    self.recompute_layout();
                    self.mark_dirty(all);
                } else {
                    effects.push(FinderEffect::CloseWindow);
                }
            }
            C::CloseOtherTabs => {
                while self.model.tabs.len() > 1 {
                    let other = usize::from(self.model.active_tab == 0);
                    if !self.model.close_tab(other) {
                        break;
                    }
                }
                self.recompute_layout();
                self.mark_dirty(all);
            }
            C::CloseWindow => effects.push(FinderEffect::CloseWindow),
            C::GetInfo => {
                let of = if paths.is_empty() { Vec::from_iter(self.current_writable_dir()) } else { paths };
                effects.push(FinderEffect::GetInfo { paths: of, together: false });
            }
            C::SummaryInfo => effects.push(FinderEffect::GetInfo { paths, together: true }),
            C::Rename if paths.len() > 1 => self.start_batch_rename(),
            C::Rename => self.start_inline_rename(),
            C::Compress => effects.push(FinderEffect::Compress(paths)),
            C::Extract => effects.extend(first.map(FinderEffect::Extract)),
            C::Duplicate => effects.push(FinderEffect::DuplicateItems { sources: paths }),
            C::MakeAlias => effects.push(FinderEffect::MakeAliases(paths)),
            C::QuickLook => {
                let view = self.model.config.view_mode;
                if let Some(entry) = self.model.active_tab().active_entry_for_view(view).cloned() {
                    self.open_quick_look_for(entry, effects);
                } else if let Some(folder) = first {
                    effects.push(FinderEffect::QuickLookFolder(folder));
                }
            }
            C::Print => effects.push(FinderEffect::Print(paths)),
            C::ShowOriginal => effects.extend(first.map(FinderEffect::ShowOriginal)),
            C::AddToDock => effects.extend(first.map(FinderEffect::AddToDock)),
            C::Turn { right } => effects.push(FinderEffect::TurnPictures { paths, right }),
            C::MakePdf => effects.push(FinderEffect::MakePdf(paths)),
            C::ConvertTo(to) => effects.push(FinderEffect::ConvertPictures { paths, to }),
            C::ShowClipboard => effects.push(FinderEffect::ShowClipboard),
            C::AddToSidebar | C::RemoveFromSidebar => {
                let adds = command == C::AddToSidebar;
                if let Some(folder) = first
                    && if adds { self.model.pin_favorite(folder) } else { self.model.unpin_favorite(&folder) }
                {
                    self.model.refresh_sidebar();
                    let t = finder_strings();
                    let notice = if adds { t.pinned_to_sidebar } else { t.removed_from_sidebar };
                    self.model.active_tab_mut().status_notice = Some(notice.to_string());
                    self.recompute_layout();
                    self.mark_dirty(DirtyRegion::SIDEBAR.union(DirtyRegion::STATUS));
                    effects.push(FinderEffect::SaveConfig);
                }
            }
            C::Trash => effects.push(FinderEffect::TrashItems(paths)),
            C::DeletePermanent => effects.push(FinderEffect::DeletePermanent(paths)),
            C::PutBack => effects.push(FinderEffect::PutBack { files: paths, into: None }),
            C::EmptyTrash => effects.push(FinderEffect::EmptyTrash),
            C::Eject => {
                let root = self.disk_to_eject(&paths).map(|disk| disk.root_path.clone());
                if let Some(root) = root {
                    self.eject(root, effects);
                }
            }
            C::EraseDisk => effects.extend(first.map(FinderEffect::EraseDisk)),
            C::Find => {
                self.model.active_tab_mut().search_active = true;
                self.recompute_layout();
                self.mark_dirty(DirtyRegion::TOOLBAR);
            }
            C::SaveSearch => {
                self.save_this_search(effects);
            }
            C::SearchKind(kind) => self.search_instead(effects, |_, _, filter| filter.kind = kind),
            C::SearchDays(days) => self.search_instead(effects, |_, _, filter| filter.days = days),
            C::SearchOver(over) => self.search_instead(effects, |_, _, filter| filter.over_mb = over),
            C::PickerFilter(at) => self.set_picker_filter(usize::from(at)),
            C::RemoveSavedSearch(at) => {
                if usize::from(at) < self.model.config.saved_searches.len() {
                    self.model.config.saved_searches.remove(usize::from(at));
                    self.model.refresh_sidebar();
                    self.recompute_layout();
                    self.mark_dirty(DirtyRegion::SIDEBAR);
                    effects.push(FinderEffect::SaveConfig);
                }
            }
            C::ToggleTag(at) => {
                if let Some(&color) = TagColor::ALL.get(usize::from(at)) {
                    for path in &paths {
                        self.model.tag_store.toggle_tag(path, color);
                    }
                    self.model.refresh_entry_tags();
                    self.recompute_layout();
                    self.mark_dirty(DirtyRegion::CONTENT);
                    effects.push(FinderEffect::SaveTags);
                }
            }
            C::OpenInTerminal => {
                let folder = match first {
                    Some(folder) if folder.is_dir() => Some(folder),
                    Some(file) => file.parent().map(Path::to_path_buf),
                    None => self.current_writable_dir(),
                };
                effects.extend(folder.map(FinderEffect::OpenInTerminal));
            }
            C::RevealInExplorer => {
                let of = first.or_else(|| self.current_writable_dir());
                effects.extend(of.map(FinderEffect::RevealInExplorer));
            }
            C::Undo => self.request_undo(effects),
            C::Redo => self.request_redo(effects),
            C::Cut => effects.push(FinderEffect::CutToClipboard(paths)),
            C::Copy => effects.push(FinderEffect::CopyToClipboard(paths)),
            C::CopyPath => {
                let lines: Vec<_> = paths.iter().map(|path| path.to_string_lossy()).collect();
                let text = lines.join("\r\n");
                let notice = finder_strings().path_copied.to_string();
                effects.push(FinderEffect::CopyTextToClipboard { text, notice });
            }
            C::Paste => {
                if let Some(dst_dir) = self.current_writable_dir() {
                    effects.push(FinderEffect::PasteFromClipboard { dst_dir });
                }
            }
            C::MoveHere => {
                if let Some(dst_dir) = self.current_writable_dir() {
                    effects.push(FinderEffect::MoveFromClipboard { dst_dir });
                }
            }
            C::SelectAll => {
                let files = self.model.active_tab().visible_len();
                self.model.active_tab_mut().selection.select_all(files);
                self.mark_dirty(DirtyRegion::CONTENT.union(DirtyRegion::STATUS));
            }
            C::DeselectAll => {
                self.model.active_tab_mut().selection.clear();
                self.recompute_layout();
                self.mark_dirty(DirtyRegion::CONTENT.union(DirtyRegion::STATUS));
            }
            C::ShowAs(view) => self.switch_view_mode(view, effects),
            C::UseGroups => {
                let grouped = self.model.active_tab().grouping.by != GroupBy::None;
                let last = self.model.config.last_group_by;
                self.group_by(if grouped { GroupBy::None } else { last }, effects);
            }
            C::GroupBy(by) => self.group_by(by, effects),
            C::SortBy(column) => self.select_sort_column(column, effects),
            C::ToggleColumn(column) => {
                self.change_view(effects, |config| config.toggle_list_column(column));
            }
            C::ToggleFoldersFirst => {
                self.model.config.folders_first = !self.model.config.folders_first;
                let (column, order) = self.model.active_sort();
                let folders_first = self.model.config.folders_first;
                self.model.active_tab_mut().resort(column, order, folders_first);
                self.recompute_layout();
                self.mark_dirty(DirtyRegion::CONTENT);
                effects.push(FinderEffect::SaveConfig);
            }
            C::ToggleHidden => {
                self.model.config.show_hidden = !self.model.config.show_hidden;
                effects.push(FinderEffect::SaveConfig);
                self.reload_active_tab(effects);
            }
            C::ToggleSidebar => {
                self.change_view(effects, |config| config.show_sidebar = !config.show_sidebar);
            }
            C::TogglePreviewPane => self.toggle_preview_pane(effects),
            C::TogglePathBar => self.toggle_path_bar(effects),
            C::ToggleStatusBar => {
                self.change_view(effects, |config| config.show_status_bar = !config.show_status_bar);
            }
            C::ToggleTabBar => {
                self.change_view(effects, |config| config.show_tab_bar = !config.show_tab_bar);
            }
            C::TextSize(points) => self.change_view(effects, |config| config.text_size = points),
            C::GridSpacing(spacing) => {
                self.change_view(effects, |config| config.grid_spacing = spacing.factor());
            }
            C::LabelsOnTheRight(right) => {
                self.change_view(effects, |config| config.labels_on_the_right = right);
            }
            C::ToggleItemInfo => {
                self.change_view(effects, |config| config.show_item_info = !config.show_item_info);
            }
            C::ToggleAllSizes => {
                self.change_view(effects, |config| {
                    config.calculate_all_sizes = !config.calculate_all_sizes;
                });
                // The folders lose the sizes they had, or get them.
                self.reload_active_tab(effects);
            }
            C::ZoomIn => self.adjust_user_zoom(0.1, effects),
            C::ZoomOut => self.adjust_user_zoom(-0.1, effects),
            C::ActualSize => self.set_user_zoom_scale(1.0, effects),
            C::Refresh => self.reload_active_tab(effects),
            C::Back => self.navigate_back(effects),
            C::Forward => self.navigate_forward(effects),
            C::EnclosingFolder => self.navigate_up(effects),
            C::EnclosingFolderInNewWindow => {
                effects.push(FinderEffect::OpenNewWindow(self.enclosing_folder()));
            }
            C::GoTo(place) => {
                if let Some(location) = place.location(&self.model) {
                    self.navigate_to(location, effects);
                }
            }
            C::GoToRecent(at) => {
                let folder = self.model.config.recent_folders.get(usize::from(at)).cloned();
                if let Some(folder) = folder {
                    self.navigate_to(FinderLocation::Directory(folder), effects);
                }
            }
            C::ClearRecentFolders => {
                self.model.config.recent_folders.clear();
                effects.push(FinderEffect::SaveConfig);
            }
            C::GoToFolder => self.open_go_to_folder(effects),
            C::ConnectToServer => {
                self.open_go_to_folder(effects);
                // What a server's name begins with; the rest is typed after it.
                if let Some(field) = self.model.go_to_folder.as_mut() {
                    field.select_all();
                    field.insert_str(r"\\");
                }
                self.mark_dirty(all);
            }
            C::NextTab | C::PreviousTab => {
                let tabs = self.model.tabs.len();
                let step = if command == C::NextTab { 1 } else { tabs - 1 };
                self.show_tab((self.model.active_tab + step) % tabs);
            }
        }
        super::keep_out_of_the_trash(effects);
    }

    /// Changes how things are shown, at once and for good.
    fn change_view(
        &mut self,
        effects: &mut Vec<FinderEffect>,
        change: impl FnOnce(&mut finder_core::FinderConfig),
    ) {
        change(&mut self.model.config);
        self.recompute_layout();
        self.mark_dirty(DirtyRegion::FULL);
        effects.push(FinderEffect::SaveConfig);
    }

    fn group_by(&mut self, by: GroupBy, effects: &mut Vec<FinderEffect>) {
        let location = self.model.active_tab().location.clone();
        self.model.config.set_group_for_location(&location, by);
        self.model.sync_grouping();
        self.content_scroll.jump_to(0.0);
        self.recompute_layout();
        self.mark_dirty(DirtyRegion::CONTENT);
        effects.push(FinderEffect::SaveConfig);
    }

    /// Opens files with their programs, and a folder here, as on macOS: the first one here and
    /// the others in tabs.
    fn open_paths(&mut self, paths: Vec<PathBuf>, effects: &mut Vec<FinderEffect>) {
        if paths.iter().any(|path| is_in_the_trash(path)) {
            let view = self.model.config.view_mode;
            if let Some(entry) = self.model.active_tab().active_entry_for_view(view).cloned() {
                self.open_quick_look_for(entry, effects);
            }
            return;
        }
        // Where a file is picked, to open one is to choose it.
        if self.model.picker.is_some()
            && let [path] = paths.as_slice()
        {
            let entry = self.model.active_tab().entries.iter().find(|entry| entry.path == *path).cloned();
            if let Some(entry) = entry {
                self.activate_entry(&entry, effects);
                return;
            }
        }
        let (folders, files): (Vec<_>, Vec<_>) = paths.into_iter().partition(|path| path.is_dir());
        effects.extend(files.into_iter().map(FinderEffect::OpenPath));
        let mut folders = folders.into_iter().map(FinderLocation::Directory);
        let here = folders.next();
        for folder in folders {
            let tab_id = {
                let at = self.model.active_tab;
                let tab = self.model.open_new_tab(folder.clone());
                self.model.active_tab = at;
                self.model.tabs[tab].id
            };
            effects.push(FinderEffect::LoadLocation { tab_id, location: folder });
        }
        if let Some(folder) = here {
            self.navigate_to(folder, effects);
        }
    }

    pub(super) fn open_tab(&mut self, location: FinderLocation, effects: &mut Vec<FinderEffect>) {
        let tab = self.model.open_new_tab(location.clone());
        let tab_id = self.model.tabs[tab].id;
        effects.push(FinderEffect::LoadLocation { tab_id, location });
        self.recompute_layout();
        self.mark_dirty(DirtyRegion::FULL);
    }

    pub(super) fn show_tab(&mut self, tab: usize) {
        self.model.active_tab = tab;
        self.pending_scroll_restore = None;
        self.pending_selection_restore = None;
        self.content_scroll.jump_to(0.0);
        self.recompute_layout();
        self.mark_dirty(DirtyRegion::FULL);
    }
}

/// Whether `command` is one that a file in the Recycle Bin has first to be put back for.
const fn is_for_files_in_use(command: FinderCommand) -> bool {
    use FinderCommand as C;
    matches!(
        command,
        C::NewFolderWithSelection
            | C::OpenInNewTab
            | C::OpenInNewWindow
            | C::OpenWith(_)
            | C::OpenWithOther
            | C::GetInfo
            | C::SummaryInfo
            | C::Rename
            | C::Compress
            | C::Extract
            | C::Duplicate
            | C::MakeAlias
            | C::Print
            | C::ShowOriginal
            | C::AddToSidebar
            | C::AddToDock
            | C::Turn { .. }
            | C::MakePdf
            | C::ConvertTo(_)
            | C::Trash
            | C::ToggleTag(_)
            | C::OpenInTerminal
            | C::RevealInExplorer
            | C::Cut
            | C::Copy
            | C::CopyPath
    )
}

/// Whether the disk is one whose files may all go: never one inside the computer.
fn can_be_erased(disk: &DriveVolume) -> bool {
    disk.kind == DiskKind::External && disk.state != DiskState::Locked && !disk.read_only
}

/// What Windows' own `tar` opens.
fn is_archive(chosen: &Chosen<'_>) -> bool {
    const KNOWN: [&str; 12] =
        ["zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "tbz2", "xz", "txz", "zst", "cab"];
    chosen.has_extension(&KNOWN)
}

#[cfg(test)]
mod tests {
    // Some are for Windows alone: only there is `C:\` a disk, with folders between the `\`.
    use finder_core::{FileEntry, FinderConfig, SortOrder, TagStore};
    use shell_ports::FsEntryRaw;

    use super::super::{MouseButton, UiInput};
    use super::*;
    use crate::layout::StripDeed;

    fn disk(root: &str, label: &str, kind: DiskKind) -> DriveVolume {
        DriveVolume {
            root_path: PathBuf::from(root),
            label: label.to_string(),
            display_name: format!("{label} ({})", root.trim_end_matches('\\')),
            total_bytes: 1000,
            free_bytes: 400,
            kind,
            format: "NTFS".to_string(),
            ..DriveVolume::default()
        }
    }

    fn disks() -> Vec<DriveVolume> {
        vec![
            disk(r"C:\", "Windows", DiskKind::Hard),
            disk(r"E:\", "Pen", DiskKind::External),
            disk(r"F:\", "Film", DiskKind::Optical),
            disk(r"Z:\", "share", DiskKind::Server),
        ]
    }

    /// A window on *This PC*, with a disk of each kind.
    fn window() -> FinderController {
        let model = FinderModel::new(FinderConfig::default(), TagStore::new(), FinderLocation::ThisPc, 0);
        let mut ctrl = FinderController::new(model, 1280.0, 900.0, 1.0);
        ctrl.model.rebuild_sidebar(&[], disks());
        let entries = ctrl.model.drives.iter().map(FileEntry::from_drive).collect();
        ctrl.model.active_tab_mut().set_entries(entries, SortColumn::Name, SortOrder::Asc, true, Some(1));
        ctrl.recompute_layout();
        ctrl
    }

    fn choose(ctrl: &mut FinderController, root: &str) -> Vec<PathBuf> {
        let tab = ctrl.model.active_tab_mut();
        let at = (0..tab.visible_len()).find(|&at| tab.visible_entry(at).unwrap().path == Path::new(root));
        tab.selection.select_only(at.unwrap());
        vec![PathBuf::from(root)]
    }

    /// Presses a key, and does what it stands for as the program does.
    fn press(ctrl: &mut FinderController, key: KeyCode, mods: Modifiers) -> Vec<FinderEffect> {
        let mut effects = ctrl.handle_input(UiInput::KeyDown { key, mods });
        if let [FinderEffect::Run(command)] = effects[..] {
            effects.clear();
            let paths = ctrl.selected_paths_for_active_view();
            ctrl.run_command(command, &paths, &MenuFacts::default(), &mut effects);
        }
        effects
    }

    fn click(ctrl: &mut FinderController, (x, y): (f32, f32)) -> Vec<FinderEffect> {
        let (button, mods) = (MouseButton::Left, Modifiers::default());
        let mut effects = ctrl.handle_input(UiInput::PointerDown { x, y, button, mods });
        effects.extend(ctrl.handle_input(UiInput::PointerUp { x, y, button, mods }));
        effects
    }

    fn of(paths: &[PathBuf], is_single_dir: bool) -> ContextMenuKind {
        ContextMenuKind::Item { paths: paths.to_vec(), is_single_dir, active_tags: Vec::new() }
    }

    #[cfg(windows)]
    fn harms(effect: &FinderEffect) -> bool {
        matches!(
            effect,
            FinderEffect::TrashItems(_)
                | FinderEffect::DeletePermanent(_)
                | FinderEffect::MoveItems { .. }
                | FinderEffect::DuplicateItems { .. }
                | FinderEffect::CutToClipboard(_)
        )
    }

    #[test]
    fn quick_actions_are_for_pictures_and_only_some_are_turned() {
        let ctrl = window();
        let facts = MenuFacts::default();
        let of = |names: &[&str]| {
            let paths: Vec<PathBuf> = names.iter().map(PathBuf::from).collect();
            let mut rows = ctrl.rows(Chosen { paths: &paths, is_dir: false }, &facts);
            rows.quick_actions();
            let turns = ctrl.face_of(FinderCommand::Turn { right: true }, &rows.chosen, &facts).enabled;
            (rows.finished().1.len(), turns)
        };
        assert_eq!(of(&["a.JPG", "b.png"]), (5, true));
        assert_eq!(of(&["a.jpg", "b.webp"]), (5, false));
        assert_eq!(of(&["a.jpg", "b.txt"]).0, 0);
        assert_eq!(of(&["a"]).0, 0);
        assert_eq!(of(&[]).0, 0);
    }

    #[test]
    #[cfg(windows)]
    fn nothing_deletes_moves_or_duplicates_a_whole_disk() {
        for root in [r"C:\", r"E:\", r"Z:\"] {
            let mut ctrl = window();
            let paths = choose(&mut ctrl, root);
            let shift = Modifiers { shift: true, ..Modifiers::default() };
            let mut effects = press(&mut ctrl, KeyCode::Delete, Modifiers::default());
            effects.extend(press(&mut ctrl, KeyCode::Delete, shift));
            for command in [
                FinderCommand::Trash,
                FinderCommand::DeletePermanent,
                FinderCommand::Cut,
                FinderCommand::Duplicate,
                FinderCommand::Compress,
                FinderCommand::NewFolderWithSelection,
                FinderCommand::AddToDock,
            ] {
                ctrl.run_command(command, &paths, &MenuFacts::default(), &mut effects);
            }
            assert!(!effects.iter().any(harms), "{root}: {effects:?}");
        }
    }

    #[test]
    fn a_disk_that_comes_out_is_ejected_once_by_its_button_or_by_ctrl_e() {
        let mut ctrl = window();
        let rows = ctrl.layout.sidebar_sections.iter().flat_map(|section| &section.items);
        let buttons: Vec<_> = rows.filter_map(|row| row.eject).collect();
        assert_eq!(buttons.len(), 3, "all but the one inside the computer");
        let at = (buttons[0].center_x(), buttons[0].center_y());
        let eject = FinderEffect::Eject(PathBuf::from(r"E:\"));
        assert_eq!(click(&mut ctrl, at), std::slice::from_ref(&eject), "and the disk is not opened");
        assert!(!click(&mut ctrl, at).contains(&eject), "it is on its way out");

        let ctrl_key = Modifiers { ctrl: true, ..Modifiers::default() };
        let mut ctrl = window();
        choose(&mut ctrl, r"C:\");
        assert!(press(&mut ctrl, KeyCode::Char('e'), ctrl_key).is_empty());
        choose(&mut ctrl, r"F:\");
        let effects = press(&mut ctrl, KeyCode::Char('e'), ctrl_key);
        assert_eq!(effects, [FinderEffect::Eject(PathBuf::from(r"F:\"))]);
    }

    #[test]
    #[cfg(windows)]
    fn a_disk_is_named_without_its_letter_and_only_when_it_can_be() {
        for (root, can) in [(r"C:\", true), (r"E:\", true), (r"F:\", false), (r"Z:\", false)] {
            let mut ctrl = window();
            choose(&mut ctrl, root);
            ctrl.start_inline_rename();
            assert_eq!(ctrl.model.rename.is_some(), can, "{root}");
        }
        let mut ctrl = window();
        choose(&mut ctrl, r"E:\");
        ctrl.start_inline_rename();
        assert_eq!(ctrl.model.rename.as_ref().unwrap().text(), "Pen");
        for letter in "Fotos".chars() {
            ctrl.handle_input(UiInput::CharInput(letter));
        }
        let effects = press(&mut ctrl, KeyCode::Enter, Modifiers::default());
        let [FinderEffect::RenameDisk { root, name }] = &effects[..] else {
            panic!("{effects:?}");
        };
        assert_eq!((root.as_path(), name.contains("Fotos")), (Path::new(r"E:\"), true));
    }

    #[test]
    #[cfg(windows)]
    fn a_tab_on_a_disk_that_is_gone_goes_to_the_computer() {
        let mut ctrl = window();
        let mut effects = Vec::new();
        ctrl.navigate_to(FinderLocation::Directory(PathBuf::from(r"E:\Photos")), &mut effects);
        ctrl.open_tab(FinderLocation::Directory(PathBuf::from(r"C:\Users")), &mut effects);
        let before: Vec<PathBuf> = ctrl.model.drives.iter().map(|disk| disk.root_path.clone()).collect();
        effects.clear();
        ctrl.disks_changed(&before, &mut effects);
        assert!(effects.is_empty(), "the same disks");
        ctrl.model.rebuild_sidebar(&[], disks().into_iter().filter(|disk| disk.label != "Pen").collect());
        ctrl.disks_changed(&before, &mut effects);
        let places: Vec<_> = ctrl.model.tabs.iter().map(|tab| tab.location.clone()).collect();
        assert_eq!(places, [FinderLocation::ThisPc, FinderLocation::Directory(PathBuf::from(r"C:\Users"))]);
        assert!(matches!(effects[..], [FinderEffect::LoadLocation { .. }]), "{effects:?}");
    }

    #[test]
    #[cfg(windows)]
    fn a_locked_disk_is_opened_by_windows_first() {
        let mut ctrl = window();
        ctrl.model.drives[1].state = DiskState::Locked;
        let mut effects = Vec::new();
        ctrl.navigate_to(FinderLocation::Directory(PathBuf::from(r"E:\")), &mut effects);
        assert_eq!(effects, [FinderEffect::UnlockDisk(PathBuf::from(r"E:\"))]);
        assert_eq!(ctrl.model.active_tab().location, FinderLocation::ThisPc);
    }

    #[test]
    fn what_a_server_said_last_is_kept_until_it_answers_again() {
        let mut ctrl = window();
        let mut again = disks();
        (again[3].total_bytes, again[3].free_bytes) = (0, 0);
        ctrl.model.rebuild_sidebar(&[], again);
        assert_eq!((ctrl.model.drives[3].total_bytes, ctrl.model.drives[3].free_bytes), (1000, 400));
    }

    /// The rows of a menu, those inside others too.
    fn rows(entries: &[GlassMenuEntry]) -> Vec<(u32, String, bool)> {
        entries
            .iter()
            .flat_map(|entry| match entry {
                GlassMenuEntry::Item { id, label, enabled, .. } => vec![(*id, label.clone(), *enabled)],
                GlassMenuEntry::Submenu { items, .. } => rows(items),
                _ => Vec::new(),
            })
            .collect()
    }

    #[test]
    #[cfg(windows)]
    fn only_an_external_disk_is_offered_to_be_erased() {
        let erases = |root: &str| {
            let mut ctrl = window();
            let paths = choose(&mut ctrl, root);
            let (_, commands) = ctrl.context_menu(&of(&paths, true), &paths, &MenuFacts::default());
            assert!(!commands.contains(&FinderCommand::Trash), "{root}");
            commands.contains(&FinderCommand::EraseDisk)
        };
        assert_eq!([r"C:\", r"E:\", r"F:\", r"Z:\"].map(erases), [false, true, false, false]);
    }

    /// A window on the Recycle Bin, with a file and a folder in it.
    fn trash() -> FinderController {
        let mut ctrl = window();
        let entries = [("Notas.txt", "$RAB12.txt", false), ("Fotos", "$RCD34", true)].map(|(name, code, is_dir)| {
            let raw = FsEntryRaw {
                name: name.to_string(),
                path: Path::new(r"C:\$Recycle.Bin\S-1-5-21-1").join(code),
                is_dir,
                is_hidden: false,
                is_system: false,
                is_symlink: false,
                size_bytes: 10,
                modified_unix_secs: 1_700_000_000,
                created_unix_secs: 1_700_000_000,
                accessed_unix_secs: 0,
                extension: if is_dir { String::new() } else { "txt".to_string() },
            };
            FileEntry::from_raw(raw, Vec::new())
        });
        ctrl.model.active_tab_mut().location = FinderLocation::Trash;
        ctrl.model.active_tab_mut().set_entries(entries.into(), SortColumn::Name, SortOrder::Asc, true, None);
        ctrl.recompute_layout();
        ctrl
    }

    #[test]
    #[cfg(windows)]
    fn a_file_in_the_trash_is_only_looked_at_put_back_or_deleted() {
        let fine = |effect: &FinderEffect| {
            matches!(
                effect,
                FinderEffect::PutBack { into: None, .. }
                    | FinderEffect::DeletePermanent(_)
                    | FinderEffect::EmptyTrash
                    | FinderEffect::LoadQuickLook(_)
                    | FinderEffect::LoadLocation { .. }
                    | FinderEffect::SaveConfig
                    | FinderEffect::Run(_)
                    | FinderEffect::PerformUndo(_)
                    | FinderEffect::PerformRedo(_)
                    | FinderEffect::OpenNewWindow(None)
                    | FinderEffect::CloseWindow
                    | FinderEffect::ShowClipboard
            )
        };
        let facts = MenuFacts { can_paste: true, programs: vec!["One".to_string()] };
        for at in 0..2 {
            let prepare = || {
                let mut ctrl = trash();
                ctrl.model.active_tab_mut().selection.select_only(at);
                ctrl
            };
            let paths = prepare().selected_paths_for_active_view();
            assert_eq!(paths.len(), 1);
            let is_dir = prepare().model.active_tab().visible_entry(at).unwrap().is_dir;
            let mut every: Vec<FinderCommand> = prepare().context_menu(&of(&paths, is_dir), &paths, &facts).1;
            every.extend(prepare().bar_menus(&facts).into_iter().flat_map(|(_, _, commands)| commands));
            assert!(every.contains(&FinderCommand::PutBack) && every.len() > 60);
            for command in every {
                let mut effects = Vec::new();
                prepare().run_command(command, &paths, &facts, &mut effects);
                assert!(effects.iter().all(fine), "{command:?}: {effects:?}");
            }
            let ctrl_key = Modifiers { ctrl: true, ..Modifiers::default() };
            let keys = [
                (KeyCode::Enter, Modifiers::default()),
                (KeyCode::F2, Modifiers::default()),
                (KeyCode::Delete, Modifiers::default()),
                (KeyCode::Delete, Modifiers { shift: true, ..Modifiers::default() }),
                (KeyCode::Backspace, ctrl_key),
                (KeyCode::Backspace, Modifiers { shift: true, ..ctrl_key }),
                (KeyCode::Char('x'), ctrl_key),
                (KeyCode::Char('c'), ctrl_key),
                (KeyCode::Char('d'), ctrl_key),
                (KeyCode::Char('v'), ctrl_key),
            ];
            for (key, mods) in keys {
                let mut ctrl = prepare();
                let effects = press(&mut ctrl, key, mods);
                assert!(effects.iter().all(fine), "{key:?}: {effects:?}");
                assert!(ctrl.model.rename.is_none());
            }
            let back = press(&mut prepare(), KeyCode::Backspace, ctrl_key);
            assert_eq!(back, [FinderEffect::PutBack { files: paths.clone(), into: None }]);
            let gone = press(&mut prepare(), KeyCode::Delete, Modifiers::default());
            assert_eq!(gone, [FinderEffect::DeletePermanent(paths)]);
        }
    }

    #[test]
    fn the_strip_of_the_trash_empties_it_and_only_when_there_is_something() {
        let mut ctrl = trash();
        let button = ctrl.layout.strip.as_ref().unwrap().button(StripDeed::EmptyTrash).unwrap().rect;
        let at = (button.center_x(), button.center_y());
        assert_eq!(click(&mut ctrl, at), [FinderEffect::EmptyTrash]);
        ctrl.model.active_tab_mut().set_entries(Vec::new(), SortColumn::Name, SortOrder::Asc, true, None);
        ctrl.recompute_layout();
        assert!(click(&mut ctrl, at).is_empty());
        ctrl.model.active_tab_mut().location = FinderLocation::ThisPc;
        ctrl.recompute_layout();
        assert!(ctrl.layout.strip.is_none());
    }

    #[test]
    fn a_search_moves_to_all_the_disks_and_back_and_keeps_to_a_kind() {
        let mut ctrl = trash();
        let home = PathBuf::from("C:\\Users\\Someone\\Documents");
        ctrl.model.active_tab_mut().location = FinderLocation::Directory(home.clone());
        ctrl.model.active_tab_mut().search_active = true;
        ctrl.model.active_tab_mut().search_query.set_text("report");
        let search = |root: &Path, filter| {
            let location = FinderLocation::Search { root: root.to_path_buf(), query: "report".into(), filter };
            [FinderEffect::LoadLocation { tab_id: 1, location }]
        };
        let any = SearchFilter::default();
        let went = press(&mut ctrl, KeyCode::Enter, Modifiers::default());
        assert_eq!(went, search(&home, any));
        let back = ctrl.model.active_tab().back_stack.len();
        let press_on = |ctrl: &mut FinderController, deed| {
            let rect = ctrl.layout.strip.as_ref().unwrap().button(deed).unwrap().rect;
            click(ctrl, (rect.center_x(), rect.center_y()))
        };
        assert_eq!(press_on(&mut ctrl, StripDeed::SearchAll), search(Path::new(""), any));
        assert!(press_on(&mut ctrl, StripDeed::SearchAll).is_empty());
        assert_eq!(press_on(&mut ctrl, StripDeed::SearchHere), search(&home, any));

        let menu = press_on(&mut ctrl, StripDeed::FilterSearch);
        assert!(matches!(menu[..], [FinderEffect::ShowContextMenu { kind: ContextMenuKind::SearchFilter, .. }]));
        let images = SearchFilter { kind: Some(SearchKind::Images), ..any };
        let mut effects = Vec::new();
        let command = FinderCommand::SearchKind(images.kind);
        ctrl.run_command(command, &[], &MenuFacts::default(), &mut effects);
        assert_eq!(effects, search(&home, images));
        // One search on another is still one step back.
        assert_eq!(ctrl.model.active_tab().back_stack.len(), back);

        assert_eq!(press_on(&mut ctrl, StripDeed::SaveSearch), [FinderEffect::SaveConfig]);
        assert_eq!(ctrl.model.config.saved_searches[0].filter, images);
        assert!(ctrl.layout.strip.as_ref().unwrap().button(StripDeed::SaveSearch).is_none());
    }

    #[test]
    fn the_buttons_of_the_strip_never_overlap_in_any_language_or_width() {
        use shell_core::i18n::{Language, with_language};
        let long = PathBuf::from("C:\\A folder with a name that is far too long for a button to say");
        let filter = SearchFilter { kind: Some(SearchKind::Documents), days: Some(30), over_mb: Some(100) };
        for language in Language::ALL {
            with_language(language, || {
                for (width, filter) in [(760.0, SearchFilter::default()), (760.0, filter), (1400.0, filter)] {
                    let mut ctrl = trash();
                    let location = FinderLocation::Search { root: long.clone(), query: "a".into(), filter };
                    ctrl.model.active_tab_mut().location = location;
                    ctrl.handle_input(UiInput::Resized { width, height: 600.0, dpi_scale: 1.0 });
                    let strip = ctrl.layout.strip.as_ref().unwrap();
                    let mut rects: Vec<_> = strip.buttons.iter().map(|button| button.rect).collect();
                    rects.extend((strip.title_rect.width > 0.0).then_some(strip.title_rect));
                    rects.sort_by(|a, b| a.x.total_cmp(&b.x));
                    assert!(rects.windows(2).all(|two| two[0].right() <= two[1].x + 0.5), "{language:?} {width}");
                    assert!(rects.last().unwrap().right() <= strip.rect.right());
                }
            });
        }
    }

    #[test]
    #[cfg(windows)]
    fn what_is_dropped_on_the_trash_of_the_sidebar_goes_to_it() {
        let find = |ctrl: &FinderController, location: &FinderLocation| {
            let row = ctrl.layout.sidebar_sections.iter().flat_map(|section| &section.items).find(|row| {
                let section = &ctrl.model.sidebar_sections[row.section_idx];
                section.items[row.item_idx].location == *location
            });
            row.map(|row| (row.rect.center_x(), row.rect.center_y())).unwrap()
        };
        let drag = |ctrl: &mut FinderController, from: (f32, f32), to: (f32, f32)| {
            let (button, mods) = (MouseButton::Left, Modifiers::default());
            ctrl.handle_input(UiInput::PointerDown { x: from.0, y: from.1, button, mods });
            ctrl.handle_input(UiInput::PointerMove { x: to.0, y: to.1, mods });
            ctrl.handle_input(UiInput::PointerUp { x: to.0, y: to.1, button, mods })
        };
        let file = |ctrl: &FinderController| {
            let row = ctrl.layout.list_rows[0].rect;
            (row.x + 60.0, row.center_y())
        };
        // A file of a folder is thrown away.
        let mut ctrl = trash();
        let mut raw = ctrl.model.active_tab().visible_entry(1).unwrap().clone();
        raw.path = PathBuf::from(r"C:\Users\Deon\Notas.txt");
        ctrl.model.active_tab_mut().location = FinderLocation::Directory(PathBuf::from(r"C:\Users\Deon"));
        ctrl.model.active_tab_mut().set_entries(vec![raw], SortColumn::Name, SortOrder::Asc, true, None);
        ctrl.recompute_layout();
        let (from, bin) = (file(&ctrl), find(&ctrl, &FinderLocation::Trash));
        let effects = drag(&mut ctrl, from, bin);
        assert!(effects.contains(&FinderEffect::TrashItems(vec![PathBuf::from(r"C:\Users\Deon\Notas.txt")])));

        // One of the bin does not go to the bin again, and goes to a folder with its own name.
        let mut ctrl = trash();
        let (from, bin) = (file(&ctrl), find(&ctrl, &FinderLocation::Trash));
        assert!(!drag(&mut ctrl, from, bin).iter().any(harms));
        let mut ctrl = trash();
        let disk = FinderLocation::Directory(PathBuf::from(r"E:\"));
        let to = find(&ctrl, &disk);
        let effects = drag(&mut ctrl, from, to);
        let into = Some(PathBuf::from(r"E:\"));
        assert!(effects.iter().any(|effect| matches!(effect, FinderEffect::PutBack { into: to, .. } if *to == into)));
        assert!(!effects.iter().any(harms));
    }

    /// The toolbar's "…" has what macOS has there: the folder's own commands or, once something is
    /// chosen, the menu of the right button. The panes, the tabs and Undo are in the menu bar.
    #[test]
    #[cfg(windows)]
    fn the_toolbars_menu_is_for_the_folder_or_for_what_is_chosen() {
        use FinderCommand as C;
        let facts = MenuFacts::default();
        let mut ctrl = window();
        // One that is there on every computer: a tab is only opened of a folder that exists.
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        ctrl.model.active_tab_mut().location = FinderLocation::Directory(folder.clone());
        let more = ctrl.toolbar_more();
        let here = [folder.clone()];
        assert_eq!(
            more,
            ContextMenuKind::ToolbarMore {
                paths: here.to_vec(),
                is_single_dir: true,
                is_the_folder_on_show: true
            }
        );
        let (entries, commands) = ctrl.context_menu(&more, &here, &facts);
        let keys = |entry: &GlassMenuEntry| matches!(entry, GlassMenuEntry::Item { shortcut_text: Some(_), .. });
        assert!(!entries.iter().any(keys));
        assert_eq!(commands[..5], [C::NewFolder, C::OpenInNewTab, C::GetInfo, C::QuickLook, C::UseGroups]);
        for elsewhere in [C::NewTab, C::Undo, C::GoToFolder, C::ToggleSidebar, C::TogglePathBar, C::Trash] {
            assert!(!commands.contains(&elsewhere), "{elsewhere:?}");
        }

        let mut effects = Vec::new();
        ctrl.run_command(C::QuickLook, &here, &facts, &mut effects);
        assert_eq!(effects, [FinderEffect::QuickLookFolder(folder.clone())]);
        let tabs = ctrl.model.tabs.len();
        ctrl.run_command(C::OpenInNewTab, &here, &facts, &mut effects);
        assert_eq!(ctrl.model.tabs.len(), tabs + 1);
        assert_eq!(ctrl.model.active_tab().location, FinderLocation::Directory(folder));

        let mut ctrl = window();
        let paths = choose(&mut ctrl, r"E:\");
        let more = ctrl.toolbar_more();
        assert!(matches!(&more, ContextMenuKind::ToolbarMore { is_the_folder_on_show: false, .. }), "{more:?}");
        let (_, of_the_right_button) = ctrl.context_menu(&of(&paths, true), &paths, &facts);
        let (entries, commands) = ctrl.context_menu(&more, &paths, &facts);
        assert_eq!(commands, of_the_right_button);
        assert!(!entries.iter().any(keys));
    }

    /// Every row of every menu says something, and what is on in it can be done.
    #[test]
    fn every_row_of_the_menus_has_a_name_and_runs() {
        let file = |name: &str, is_dir: bool| {
            FileEntry::from_raw(
                FsEntryRaw {
                    name: name.to_string(),
                    path: Path::new(r"C:\Users\Deon").join(name),
                    is_dir,
                    is_hidden: false,
                    is_system: false,
                    is_symlink: false,
                    size_bytes: 10,
                    modified_unix_secs: 1_700_000_000,
                    created_unix_secs: 1_700_000_000,
                    accessed_unix_secs: 0,
                    extension: Path::new(name).extension().unwrap_or_default().to_string_lossy().into_owned(),
                },
                Vec::new(),
            )
        };
        let facts = MenuFacts { can_paste: true, programs: vec!["One".to_string(), "Two".to_string()] };
        let fresh = |mode: ViewMode| {
            let mut ctrl = window();
            ctrl.model.config.view_mode = mode;
            ctrl.model.active_tab_mut().location = FinderLocation::Directory(PathBuf::from(r"C:\Users\Deon"));
            let entries = vec![file("Folder", true), file("a.txt", false), file("b.zip", false)];
            assert!(entries.iter().all(|entry| !entry.kind.is_drive()));
            ctrl.model.active_tab_mut().set_entries(entries, SortColumn::Name, SortOrder::Asc, true, Some(1));
            ctrl.recompute_layout();
            ctrl
        };
        let mut done = 0;
        for mode in ViewMode::ALL {
            for name in ["Folder", "a.txt", "b.zip"] {
                let paths = vec![Path::new(r"C:\Users\Deon").join(name)];
                let prepare = || {
                    let mut ctrl = fresh(mode);
                    choose(&mut ctrl, &paths[0].to_string_lossy());
                    ctrl
                };
                let ctrl = prepare();
                let of_item = ctrl.context_menu(&of(&paths, name == "Folder"), &paths, &facts);
                let of_folder = ctrl.context_menu(&ContextMenuKind::Background { dir: None }, &[], &facts);
                let mut menus = vec![(of_item, paths.clone()), (of_folder, Vec::new())];
                for ctrl in [&ctrl, &fresh(mode)] {
                    let more = ctrl.toolbar_more();
                    let ContextMenuKind::ToolbarMore { paths, .. } = &more else { panic!("{more:?}") };
                    menus.push((ctrl.context_menu(&more, paths, &facts), paths.clone()));
                }
                let of_bar = ctrl.bar_menus(&facts).into_iter();
                menus.extend(of_bar.map(|(_, entries, commands)| {
                    ((entries, commands), ctrl.selected_paths_for_active_view())
                }));
                for ((entries, commands), paths) in menus {
                    assert_eq!(GlassMenuEntry::same_icon_twice(&entries), None);
                    for (id, label, enabled) in rows(&entries) {
                        assert!(!label.trim().is_empty());
                        let command = commands[id as usize - 1];
                        let mut effects = Vec::new();
                        let mut ctrl = prepare();
                        ctrl.run_command(command, &paths, &facts, &mut effects);
                        assert!(enabled || effects.is_empty(), "{command:?} is off: {effects:?}");
                        done += 1;
                    }
                }
            }
        }
        assert!(done > 300, "{done}");
    }
}
