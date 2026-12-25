//! The desktop's menus, in the order and with the names of the Finder's, on the glass of every
//! other Mako menu.
//!
//! Left out, as Mako has nothing behind them: `Edit Widgets…`, `Import from iPhone`,
//! `Customize Folder…`, `Quick Actions` and `Share…`. The last entry opens Windows' own menu,
//! with what other apps add to it.

use std::path::PathBuf;

use finder_core::TagColor;
use shell_core::i18n::{DesktopStrings, active_language, desktop_strings, fill, finder_strings, ui_strings};
use shell_core::{DesktopPreferences, DesktopSort, DesktopStackBy};
use shell_ui::glass_menu::{GlassMenuEntry, GlassMenuIcon};

/// What a menu is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuKind {
    Desktop,
    File {
        path: PathBuf,
        name: String,
        tags: Vec<TagColor>,
    },
    Folder {
        name: String,
        tags: Vec<TagColor>,
    },
    Disk {
        name: String,
        ejects: bool,
    },
    Several {
        /// How many of them are files or folders, and no disks.
        files: usize,
        tags: Vec<TagColor>,
    },
}

/// What an entry does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuAction {
    NewFolder,
    NewFolderWith,
    Open,
    /// With the program at this place of the list the menu was given.
    OpenWith(usize),
    OpenWithOther,
    Trash,
    GetInfo,
    Rename,
    Compress,
    Duplicate,
    MakeAlias,
    QuickLook,
    Copy,
    Paste,
    Tag(TagColor),
    Eject,
    Undo,
    Redo,
    ChangeWallpaper,
    UseStacks,
    StackBy(DesktopStackBy),
    SortBy(DesktopSort),
    CleanUp,
    CleanUpChosen,
    CleanUpBy(DesktopSort),
    ViewOptions,
    Terminal,
    /// Windows' own menu.
    MoreOptions,
}

/// What the menu needs to know besides what it is for.
#[derive(Debug, Clone, Default)]
pub struct MenuFacts {
    pub prefs: DesktopPreferences,
    /// How many files the clipboard holds.
    pub pasteable: usize,
    pub undo: Option<&'static str>,
    pub redo: Option<&'static str>,
    /// The programs that open this kind of file, the usual one first.
    pub open_with: Vec<String>,
}

/// A menu's entries, and what each does.
#[derive(Debug, Default)]
pub struct DesktopMenu {
    pub entries: Vec<GlassMenuEntry>,
    actions: Vec<MenuAction>,
}

/// The first entry's number: menus use 0 for "nothing chosen".
const FIRST_ID: u32 = 1;

impl DesktopMenu {
    pub fn action(&self, id: u32) -> Option<MenuAction> {
        self.actions
            .get(id.checked_sub(FIRST_ID)? as usize)
            .cloned()
    }

    pub fn new(kind: &MenuKind, facts: &MenuFacts) -> Self {
        let mut menu = Self::default();
        let t = desktop_strings();
        match kind {
            MenuKind::Desktop => menu.desktop(facts, t),
            MenuKind::File { name, tags, .. } => menu.file(Some(name), false, tags, facts, t),
            MenuKind::Folder { name, tags } => menu.file(Some(name), true, tags, facts, t),
            MenuKind::Several { files, tags } => menu.several(*files, tags, facts, t),
            MenuKind::Disk { name, ejects } => menu.disk(name, *ejects, t),
        }
        menu
    }

    fn item(&mut self, action: MenuAction, label: &str, icon: GlassMenuIcon) -> GlassMenuEntry {
        let shortcut = shortcut(&action);
        self.actions.push(action);
        GlassMenuEntry::Item {
            id: FIRST_ID + self.actions.len() as u32 - 1,
            label: label.to_string(),
            icon,
            shortcut_text: shortcut.map(str::to_string),
            checked: false,
            destructive: false,
            enabled: true,
        }
    }

    fn add(&mut self, action: MenuAction, label: &str, icon: GlassMenuIcon) {
        let item = self.item(action, label, icon);
        self.entries.push(item);
    }

    fn add_destructive(&mut self, action: MenuAction, label: &str, icon: GlassMenuIcon) {
        let mut item = self.item(action, label, icon);
        if let GlassMenuEntry::Item { destructive, .. } = &mut item {
            *destructive = true;
        }
        self.entries.push(item);
    }

    fn ticked(&mut self, action: MenuAction, label: &str, ticked: bool) -> GlassMenuEntry {
        let mut item = self.item(action, label, GlassMenuIcon::None);
        if let GlassMenuEntry::Item { checked, .. } = &mut item {
            *checked = ticked;
        }
        item
    }

    /// A line between groups: never first, last or twice.
    fn line(&mut self) {
        if !matches!(self.entries.last(), None | Some(GlassMenuEntry::Separator)) {
            self.entries.push(GlassMenuEntry::Separator);
        }
    }

    fn submenu(&mut self, label: &str, icon: GlassMenuIcon, items: Vec<GlassMenuEntry>) {
        self.entries.push(GlassMenuEntry::Submenu {
            label: label.to_string(),
            icon,
            items,
        });
    }

    fn desktop(&mut self, facts: &MenuFacts, t: &DesktopStrings) {
        let prefs = &facts.prefs;
        self.add(MenuAction::NewFolder, t.new_folder, GlassMenuIcon::NewFolder);
        match facts.pasteable {
            0 => {}
            1 => self.add(MenuAction::Paste, t.paste_item, GlassMenuIcon::Paste),
            count => self.add(
                MenuAction::Paste,
                &fill(t.paste_items, &[&count]),
                GlassMenuIcon::Paste,
            ),
        }
        if let Some(undo) = facts.undo {
            self.add(MenuAction::Undo, undo, GlassMenuIcon::Undo);
        }
        if let Some(redo) = facts.redo {
            self.add(MenuAction::Redo, redo, GlassMenuIcon::Redo);
        }
        self.line();
        self.add(MenuAction::GetInfo, t.get_info, GlassMenuIcon::Info);
        self.add(
            MenuAction::ChangeWallpaper,
            t.change_wallpaper,
            GlassMenuIcon::Desktop,
        );
        self.line();
        let stacks = self.ticked(MenuAction::UseStacks, t.use_stacks, prefs.use_stacks);
        self.entries.push(stacks);
        if prefs.use_stacks {
            let by = DesktopStackBy::ALL
                .into_iter()
                .map(|by| self.ticked(MenuAction::StackBy(by), by.label(t), by == prefs.stack_by))
                .collect();
            self.submenu(t.group_stacks_by, GlassMenuIcon::Group, by);
        } else {
            let mut by = Vec::new();
            for sort in DesktopSort::ALL {
                if sort == DesktopSort::Name {
                    by.push(GlassMenuEntry::Separator);
                }
                by.push(self.ticked(
                    MenuAction::SortBy(sort),
                    sort.label(t),
                    sort == prefs.sort_by,
                ));
            }
            self.submenu(t.sort_by, GlassMenuIcon::Sort, by);
            // In an order there is nothing to clean up: macOS takes both away.
            if prefs.sort_by.is_free() {
                self.add(MenuAction::CleanUp, t.clean_up, GlassMenuIcon::ViewIcons);
                let by = DesktopSort::CLEAN_UP
                    .into_iter()
                    .map(|sort| {
                        self.item(
                            MenuAction::CleanUpBy(sort),
                            sort.label(t),
                            GlassMenuIcon::None,
                        )
                    })
                    .collect();
                self.submenu(t.clean_up_by, GlassMenuIcon::ViewList, by);
            }
        }
        self.add(
            MenuAction::ViewOptions,
            t.view_options,
            GlassMenuIcon::Settings,
        );
        self.line();
        self.services(t);
    }

    /// The menu of one file or folder.
    fn file(
        &mut self,
        name: Option<&str>,
        folder: bool,
        tags: &[TagColor],
        facts: &MenuFacts,
        t: &DesktopStrings,
    ) {
        let f = finder_strings();
        let several = name.is_none();
        self.add(MenuAction::Open, f.open, GlassMenuIcon::Open);
        if !folder && !several {
            self.open_with(&facts.open_with, t);
        }
        self.line();
        self.add_destructive(MenuAction::Trash, t.move_to_trash, GlassMenuIcon::Trash);
        self.line();
        self.add(MenuAction::GetInfo, t.get_info, GlassMenuIcon::Info);
        if !several {
            self.add(MenuAction::Rename, f.rename, GlassMenuIcon::Rename);
        }
        match name {
            Some(name) => self.add(
                MenuAction::Compress,
                &fill(t.compress_one, &[&short(name)]),
                GlassMenuIcon::Compress,
            ),
            None => self.add(MenuAction::Compress, t.compress, GlassMenuIcon::Compress),
        }
        self.add(MenuAction::Duplicate, f.duplicate, GlassMenuIcon::Duplicate);
        self.add(MenuAction::MakeAlias, t.make_alias, GlassMenuIcon::Alias);
        self.add(
            MenuAction::QuickLook,
            f.quick_look,
            GlassMenuIcon::QuickLook,
        );
        self.line();
        self.add(MenuAction::Copy, f.copy, GlassMenuIcon::Copy);
        if several && facts.prefs.sort_by.is_free() && !facts.prefs.use_stacks {
            self.add(
                MenuAction::CleanUpChosen,
                t.clean_up_selection,
                GlassMenuIcon::ViewIcons,
            );
        }
        self.line();
        let dots = TagColor::ALL
            .into_iter()
            .map(|tag| {
                let mut row = self.ticked(MenuAction::Tag(tag), tag.label(), tags.contains(&tag));
                if let GlassMenuEntry::Item { icon, .. } = &mut row {
                    *icon = GlassMenuIcon::Dot(tag.rgb());
                }
                row
            })
            .collect();
        self.submenu(t.tags, GlassMenuIcon::Tag, dots);
        self.line();
        self.services(t);
    }

    fn several(&mut self, files: usize, tags: &[TagColor], facts: &MenuFacts, t: &DesktopStrings) {
        if files == 0 {
            self.add(MenuAction::Open, finder_strings().open, GlassMenuIcon::Open);
            self.add(MenuAction::Eject, t.eject, GlassMenuIcon::Eject);
            return;
        }
        self.add(
            MenuAction::NewFolderWith,
            &fill(t.new_folder_with, &[&files]),
            GlassMenuIcon::FolderOfChosen,
        );
        self.file(None, false, tags, facts, t);
    }

    fn disk(&mut self, name: &str, ejects: bool, t: &DesktopStrings) {
        let f = finder_strings();
        self.add(MenuAction::Open, f.open, GlassMenuIcon::Open);
        if ejects {
            self.line();
            self.add(
                MenuAction::Eject,
                &fill(t.eject_one, &[&short(name)]),
                GlassMenuIcon::Eject,
            );
        }
        self.line();
        self.add(MenuAction::GetInfo, t.get_info, GlassMenuIcon::Info);
        self.line();
        self.services(t);
    }

    fn open_with(&mut self, programs: &[String], t: &DesktopStrings) {
        let mut items = Vec::new();
        for (at, program) in programs.iter().enumerate() {
            let name = if at == 0 {
                fill(t.usual_program, &[program])
            } else {
                program.clone()
            };
            items.push(self.item(MenuAction::OpenWith(at), &name, GlassMenuIcon::None));
            if at == 0 && programs.len() > 1 {
                items.push(GlassMenuEntry::Separator);
            }
        }
        if !items.is_empty() {
            items.push(GlassMenuEntry::Separator);
        }
        items.push(self.item(MenuAction::OpenWithOther, t.other_program, GlassMenuIcon::None));
        self.submenu(t.open_with, GlassMenuIcon::OpenWith, items);
    }

    /// The last group: what Windows has and macOS puts among the services.
    fn services(&mut self, t: &DesktopStrings) {
        self.add(
            MenuAction::Terminal,
            finder_strings().open_in_terminal,
            GlassMenuIcon::Terminal,
        );
        self.add(
            MenuAction::MoreOptions,
            t.more_options,
            GlassMenuIcon::More,
        );
    }
}

/// The keys that do the same, as the desktop reads them.
fn shortcut(action: &MenuAction) -> Option<&'static str> {
    Some(match action {
        MenuAction::NewFolder => "Ctrl+Shift+N",
        MenuAction::Open => "Enter",
        MenuAction::Trash => "Del",
        MenuAction::GetInfo => "Ctrl+I",
        MenuAction::Rename => "F2",
        MenuAction::Duplicate => "Ctrl+D",
        MenuAction::QuickLook => ui_strings(active_language()).key_space,
        MenuAction::Copy => "Ctrl+C",
        MenuAction::Paste => "Ctrl+V",
        MenuAction::Undo => "Ctrl+Z",
        MenuAction::Redo => "Ctrl+Y",
        MenuAction::ViewOptions => "Ctrl+J",
        MenuAction::Eject => "Ctrl+E",
        _ => return None,
    })
}

/// A name short enough for a menu, with its end kept.
fn short(name: &str) -> String {
    const MOST: usize = 28;
    let letters: Vec<char> = name.chars().collect();
    if letters.len() <= MOST {
        return name.to_string();
    }
    let start: String = letters[..MOST / 2].iter().collect();
    let end: String = letters[letters.len() - MOST / 2 + 1..].iter().collect();
    format!("{}\u{2026}{}", start.trim_end(), end.trim_start())
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::Language;
    use shell_core::i18n::with_language;

    /// The labels, `-` for a line and `>` before what opens another menu.
    fn labels(entries: &[GlassMenuEntry]) -> Vec<String> {
        entries
            .iter()
            .map(|entry| match entry {
                GlassMenuEntry::Item { label, .. } => label.clone(),
                GlassMenuEntry::Submenu { label, .. } => format!("> {label}"),
                GlassMenuEntry::Section { label } => format!("# {label}"),
                GlassMenuEntry::Separator => "-".into(),
            })
            .collect()
    }

    fn portuguese(kind: &MenuKind, facts: &MenuFacts) -> Vec<String> {
        with_language(Language::PtBr, || labels(&DesktopMenu::new(kind, facts).entries))
    }

    #[test]
    fn the_desktops_menu_is_the_finders() {
        assert_eq!(
            portuguese(&MenuKind::Desktop, &MenuFacts::default()),
            [
                "Nova Pasta",
                "-",
                "Obter Informações",
                "Alterar Imagem de Fundo…",
                "-",
                "Usar Conjuntos",
                "> Ordenar por",
                "Alinhar",
                "> Alinhar por",
                "Mostrar Opções de Visualização",
                "-",
                "Abrir no Terminal",
                "Mostrar Mais Opções",
            ]
        );
    }

    #[test]
    fn stacks_and_orders_take_the_cleaning_up_away() {
        let mut facts = MenuFacts::default();
        facts.prefs.use_stacks = true;
        let menu = portuguese(&MenuKind::Desktop, &facts);
        assert!(menu.contains(&"> Agrupar Conjuntos por".into()));
        assert!(!menu.iter().any(|label| label.contains("Alinhar")));
        facts.prefs.use_stacks = false;
        facts.prefs.sort_by = DesktopSort::Name;
        let menu = portuguese(&MenuKind::Desktop, &facts);
        assert!(menu.contains(&"> Ordenar por".into()));
        assert!(!menu.iter().any(|label| label.contains("Alinhar")));
    }

    #[test]
    fn a_files_menu_is_in_the_order_of_the_finders() {
        let kind = MenuKind::File {
            path: PathBuf::from("a.txt"),
            name: "a.txt".into(),
            tags: vec![TagColor::Blue],
        };
        let facts = MenuFacts {
            open_with: vec!["Bloco de Notas".into(), "Word".into()],
            ..MenuFacts::default()
        };
        assert_eq!(
            portuguese(&kind, &facts),
            [
                "Abrir",
                "> Abrir Com",
                "-",
                "Mover para o Lixo",
                "-",
                "Obter Informações",
                "Renomear",
                "Comprimir “a.txt”",
                "Duplicar",
                "Criar Atalho",
                "Visualização Rápida",
                "-",
                "Copiar",
                "-",
                "> Etiquetas",
                "-",
                "Abrir no Terminal",
                "Mostrar Mais Opções",
            ]
        );
    }

    #[test]
    fn several_items_go_into_a_new_folder_first() {
        let kind = MenuKind::Several {
            files: 3,
            tags: Vec::new(),
        };
        let menu = portuguese(&kind, &MenuFacts::default());
        assert_eq!(menu[0], "Nova Pasta com Seleção (3 Itens)");
        assert_eq!(menu[1], "Abrir");
        assert!(menu.contains(&"Comprimir".into()));
        assert!(!menu.contains(&"Renomear".into()));
    }

    #[test]
    fn a_disk_is_ejected_and_never_thrown_away() {
        let kind = MenuKind::Disk {
            name: "PENDRIVE".into(),
            ejects: true,
        };
        let menu = portuguese(&kind, &MenuFacts::default());
        assert!(menu.contains(&"Ejetar “PENDRIVE”".into()));
        assert!(!menu.contains(&"Mover para o Lixo".into()));
    }

    #[test]
    fn every_entry_of_every_menu_does_something_and_no_line_is_stray() {
        fn check(menu: &DesktopMenu, entries: &[GlassMenuEntry]) {
            assert!(!matches!(
                (entries.first(), entries.last()),
                (Some(GlassMenuEntry::Separator), _) | (_, Some(GlassMenuEntry::Separator))
            ));
            for pair in entries.windows(2) {
                assert!(
                    pair.iter().any(GlassMenuEntry::is_interactive),
                    "two lines in a row"
                );
            }
            for entry in entries {
                match entry {
                    GlassMenuEntry::Item { id, label, .. } => {
                        assert!(menu.action(*id).is_some(), "{label} does nothing");
                        assert!(!label.contains('{'), "{label}");
                    }
                    GlassMenuEntry::Submenu { items, .. } => check(menu, items),
                    GlassMenuEntry::Section { .. } | GlassMenuEntry::Separator => {}
                }
            }
        }
        let kinds = [
            MenuKind::Desktop,
            MenuKind::File {
                path: PathBuf::new(),
                name: "x".into(),
                tags: Vec::new(),
            },
            MenuKind::Folder {
                name: "x".into(),
                tags: Vec::new(),
            },
            MenuKind::Disk {
                name: "x".into(),
                ejects: false,
            },
            MenuKind::Several {
                files: 2,
                tags: Vec::new(),
            },
            MenuKind::Several {
                files: 0,
                tags: Vec::new(),
            },
        ];
        let facts = MenuFacts {
            pasteable: 3,
            undo: Some("Undo"),
            redo: Some("Redo"),
            open_with: vec!["One".into()],
            ..MenuFacts::default()
        };
        for language in Language::ALL {
            with_language(language, || {
                for kind in &kinds {
                    let menu = DesktopMenu::new(kind, &facts);
                    check(&menu, &menu.entries);
                    assert_eq!(GlassMenuEntry::same_icon_twice(&menu.entries), None);
                    assert_eq!(menu.action(0), None);
                }
            });
        }
    }

    #[test]
    fn a_long_name_keeps_both_its_ends() {
        let name = short("Relatório anual de vendas da empresa 2026.xlsx");
        assert!(name.starts_with("Relatório") && name.ends_with("2026.xlsx"));
        assert!(name.chars().count() <= 28);
    }
}
