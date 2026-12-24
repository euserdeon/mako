//! What Notes says to the menu bar.

use shell_core::app_menus::{AppMenu, AppMenuRow, text_rows};
use shell_core::i18n::{app_menu_strings, ui_strings};

use super::format_popover::FormatAction;
use super::layout::Hit;
use super::*;

/// What its menus do: what its own menus do, a format, or the press of a button of its toolbar.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum BarAction {
    Do(MenuAction),
    Format(FormatAction),
    Press(Hit),
}

impl NotesApp {
    pub(super) fn app_menus(&mut self) -> Vec<AppMenu> {
        let lang = self.lang();
        let (s, ui, t) = (self.strings(), ui_strings(lang), app_menu_strings(lang));
        let actions = &mut self.menu_actions;
        // A card over the window has the keyboard.
        let card = self.settings_open
            || self.link_modal_open
            || self.lock_modal.is_some()
            || self.rename_modal.is_some()
            || self.smart_folder_modal.is_some();
        let free = !card;
        let note = self.selected_note.and_then(|id| self.notes.iter().find(|note| note.id == id));
        let chosen = free && note.is_some();
        let locked = note.is_some_and(|note| note.locked);
        let deleted = note.is_some_and(notes_core::Note::is_deleted);
        let readable = chosen && !locked;
        let writable = readable && !deleted && !self.markup_active;
        let writing = writable && self.editor_focused;
        let field = card || self.search_focused || self.find_focused || self.replace_focused;
        let mut act = |label: &str, action: MenuAction| actions.row(label, &BarAction::Do(action));

        let pin = if note.is_some_and(|note| note.pinned) { s.action_unpin } else { s.action_pin };
        let lock = if locked { s.action_unlock_note } else { s.action_lock_note };
        let mut file = vec![
            AppMenuRow::on_keys(s.new_note, "Ctrl+N").enabled_if(free),
            AppMenuRow::on_keys(s.sidebar_new_folder, "Ctrl+Shift+N").enabled_if(free),
            act(s.sidebar_new_smart_folder, MenuAction::NewSmartFolder).enabled_if(free),
            AppMenuRow::Separator,
            act(s.action_import, MenuAction::ImportNote).enabled_if(free),
            act(s.action_export, MenuAction::ExportNote).enabled_if(readable),
            AppMenuRow::Separator,
            act(pin, MenuAction::PinToggle).enabled_if(chosen),
            AppMenuRow::on_keys(lock, "Ctrl+Shift+K").enabled_if(chosen),
            act(s.action_duplicate, MenuAction::DuplicateNote).enabled_if(chosen),
        ];
        if deleted {
            file.extend([
                act(s.action_restore, MenuAction::DeleteOrRestoreNote).enabled_if(chosen),
                act(s.action_delete_permanently, MenuAction::DeletePermanently).enabled_if(chosen),
            ]);
        } else {
            file.push(act(s.action_delete, MenuAction::DeleteOrRestoreNote).enabled_if(chosen));
        }
        file.extend([
            AppMenuRow::Separator,
            act(s.settings_title, MenuAction::OpenSettings).enabled_if(free),
            AppMenuRow::on_keys(ui.close_window, "Alt+F4"),
        ]);

        let mut edit = vec![
            AppMenuRow::on_keys(ui.undo, "Ctrl+Z").enabled_if(writing && self.editor.undo.can_undo()),
            AppMenuRow::on_keys(ui.redo, "Ctrl+Y").enabled_if(writing && self.editor.undo.can_redo()),
            AppMenuRow::Separator,
        ];
        edit.extend(text_rows(ui, writing || field));
        edit.extend([
            act(s.action_copy_as_markdown, MenuAction::CopyAsMarkdown).enabled_if(readable),
            AppMenuRow::Separator,
            AppMenuRow::on_keys(ui.find, "Ctrl+F").enabled_if(free),
            AppMenuRow::on_keys(t.replace, "Ctrl+H").enabled_if(writable),
            AppMenuRow::on_keys(s.find_in_all_notes, "Ctrl+Shift+F").enabled_if(free),
        ]);

        let kind = self.editor.active_block_kind();
        let align = self.editor.active_block_align();
        let style = self.editor.active_inline_style();
        let marked = writing && !self.editor.selection.is_collapsed();
        let mut put = |label: &str, action: FormatAction| {
            actions.row(label, &BarAction::Format(action)).enabled_if(writable)
        };
        let paragraphs = [
            (s.format_title, ParagraphKind::Title),
            (s.format_heading, ParagraphKind::Heading),
            (s.format_subheading, ParagraphKind::Subheading),
            (s.format_body, ParagraphKind::Body),
            (s.format_mono, ParagraphKind::Code),
            (s.format_quote, ParagraphKind::Quote),
        ];
        let mut format: Vec<_> = paragraphs
            .into_iter()
            .map(|(label, of)| {
                let on = kind == of;
                put(label, FormatAction::Paragraph(of)).checked_if(readable && on)
            })
            .collect();
        format.push(AppMenuRow::Separator);
        let lists = [
            (
                s.format_bullet_list,
                ParagraphKind::BulletList { indent: 0 },
                matches!(kind, ParagraphKind::BulletList { .. }),
            ),
            (
                s.format_dashed_list,
                ParagraphKind::DashedList { indent: 0 },
                matches!(kind, ParagraphKind::DashedList { .. }),
            ),
            (
                s.format_numbered_list,
                ParagraphKind::NumberedList { indent: 0 },
                matches!(kind, ParagraphKind::NumberedList { .. }),
            ),
        ];
        format.extend(lists.into_iter().map(|(label, of, on)| {
            put(label, FormatAction::Paragraph(of)).checked_if(readable && on)
        }));
        let (list, deep) = (kind.is_list(), kind.indent());
        format.extend([
            AppMenuRow::on_keys(s.format_checklist, "Ctrl+Shift+L")
                .checked_if(readable && kind.is_checklist())
                .enabled_if(writing),
            put(s.format_indent, FormatAction::Indent).enabled_if(writable && list && deep < 6),
            put(s.format_outdent, FormatAction::Outdent).enabled_if(writable && list && deep > 0),
            AppMenuRow::Separator,
        ]);
        let styles = [
            (s.format_bold, "Ctrl+B", style.bold),
            (s.format_italic, "Ctrl+I", style.italic),
            (s.format_underline, "Ctrl+U", style.underline),
            (s.format_strikethrough, "Ctrl+Shift+X", style.strikethrough),
        ];
        format.extend(styles.into_iter().map(|(label, keys, on)| {
            AppMenuRow::on_keys(label, keys).checked_if(marked && on).enabled_if(marked)
        }));
        format.push(AppMenuRow::Separator);
        let sides = [
            (s.format_align_left, notes_core::TextAlign::Left),
            (s.format_align_center, notes_core::TextAlign::Center),
            (s.format_align_right, notes_core::TextAlign::Right),
        ];
        format.extend(sides.into_iter().map(|(label, side)| {
            put(label, FormatAction::Align(side)).checked_if(readable && align == side)
        }));
        format.extend([
            AppMenuRow::Separator,
            actions.row(s.format_table, &BarAction::Press(Hit::Table)).enabled_if(writable),
            AppMenuRow::on_keys(s.format_divider, "Ctrl+L").enabled_if(writing),
            AppMenuRow::on_keys(s.format_link, "Ctrl+K").enabled_if(writable),
            actions.row(s.format_attach, &BarAction::Press(Hit::Attach)).enabled_if(writable),
            actions.row(s.format_record_audio, &BarAction::Do(MenuAction::RecordAudio)).enabled_if(writable),
            actions
                .row(s.format_markup, &BarAction::Press(Hit::Markup))
                .checked_if(self.markup_active)
                .enabled_if(readable && !deleted),
        ]);

        let mut act = |label: &str, action: MenuAction| actions.row(label, &BarAction::Do(action));
        let gallery = self.prefs.view_mode == ViewMode::Gallery;
        let attachments =
            self.active_sidebar == SidebarSelection::System(SystemView::AttachmentsBrowser);
        let sort = self.prefs.default_sort;
        let mut by: Vec<_> = [
            (s.sort_date_edited, SortBy::DateEdited),
            (s.sort_date_created, SortBy::DateCreated),
            (s.sort_title, SortBy::Title),
        ]
        .into_iter()
        .map(|(label, by)| act(label, MenuAction::SortBy(by)).checked_if(sort.by == by))
        .collect();
        let newest = sort.direction == SortDirection::Descending;
        by.extend([
            AppMenuRow::Separator,
            act(s.sort_newest_first, MenuAction::ToggleSortDirection).checked_if(newest),
            act(s.sort_group_by_date, MenuAction::ToggleGroupByDate).checked_if(sort.group_by_date),
        ]);
        let view = vec![
            act(if gallery { s.view_as_list } else { s.view_as_gallery }, MenuAction::ToggleViewMode)
                .enabled_if(free),
            AppMenuRow::Submenu { label: s.sort_by.to_string(), rows: by },
            AppMenuRow::Separator,
            AppMenuRow::on_keys(t.sidebar, "Ctrl+Shift+S")
                .checked_if(self.prefs.sidebar_visible)
                .enabled_if(free),
            AppMenuRow::on_keys(s.sidebar_attachments, "Ctrl+3")
                .checked_if(attachments)
                .enabled_if(free),
            AppMenuRow::Separator,
            AppMenuRow::on_keys(t.back, "Alt+Left").enabled_if(free && self.history.can_go_back()),
            AppMenuRow::on_keys(t.forward, "Alt+Right")
                .enabled_if(free && self.history.can_go_forward()),
            AppMenuRow::Separator,
            act(s.action_keep_on_top, MenuAction::ToggleKeepOnTop).checked_if(self.keep_on_top),
        ];

        vec![
            AppMenu::new(ui.menu_file, file),
            AppMenu::new(ui.menu_edit, edit),
            AppMenu::new(t.menu_format, format),
            AppMenu::new(ui.menu_view, view),
        ]
    }

    pub(super) fn run_bar_action(&mut self, action: BarAction) {
        match action {
            BarAction::Do(action) => self.apply_menu_action(action),
            BarAction::Format(action) => self.apply_format_action(action),
            BarAction::Press(hit) => self.activate_hit(hit, 0.0, 0.0),
        }
        self.damage = Damage::FULL;
    }
}
