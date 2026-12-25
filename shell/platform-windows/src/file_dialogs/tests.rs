use std::path::{Path, PathBuf};

use finder_core::{PickerFilter, PickerMode};

use super::is_in_the_folder_of;
use super::places::{folder_of, shown_in};
use super::theirs::{Part, field_of, filter_of, lists_of, typed};

fn part(hwnd: isize, class: &str, id: i32, parent: isize, parent_class: &str) -> Part {
    Part { hwnd, class: class.into(), parent, parent_class: parent_class.into(), id }
}

/// What Windows 11 has in each, as read from its own.
fn to_open() -> Vec<Part> {
    vec![
        part(2, "ComboBoxEx32", 1148, 1, "#32770"),
        part(3, "ComboBox", 1148, 2, "ComboBoxEx32"),
        part(4, "Edit", 1148, 3, "ComboBox"),
        part(5, "ComboBox", 1136, 1, "#32770"),
        part(6, "Button", 1, 1, "#32770"),
        part(7, "Edit", 41477, 8, "ComboBoxEx32"),
    ]
}

fn to_save() -> Vec<Part> {
    vec![
        part(2, "FloatNotifySink", 0, 1, "DirectUIHWND"),
        part(3, "ComboBox", 0, 2, "FloatNotifySink"),
        part(4, "Edit", 1001, 3, "ComboBox"),
        part(5, "FloatNotifySink", 0, 1, "DirectUIHWND"),
        part(6, "ComboBox", 0, 5, "FloatNotifySink"),
    ]
}

#[test]
fn each_dialog_is_told_by_the_field_of_its_name() {
    assert_eq!(field_of(&to_open()), Some((PickerMode::OpenFile, 4)));
    assert_eq!(field_of(&to_save()), Some((PickerMode::SaveFile, 4)));
    let folder = [part(2, "Edit", 1152, 1, "#32770")];
    assert_eq!(field_of(&folder), Some((PickerMode::PickFolder, 2)));
}

#[test]
fn a_dialog_that_asks_for_something_else_is_left_to_windows() {
    assert_eq!(field_of(&[]), None);
    // An app's own dialog may have a field with the number of one of these.
    assert_eq!(field_of(&[part(2, "Edit", 1001, 1, "#32770")]), None);
    assert_eq!(field_of(&[part(2, "Static", 1152, 1, "#32770")]), None);
}

#[test]
fn the_list_of_names_is_not_taken_for_the_one_of_kinds() {
    let handles = |parts: &[Part], mode, field| -> Vec<isize> {
        lists_of(parts, mode, field).iter().map(|part| part.hwnd).collect()
    };
    assert_eq!(handles(&to_open(), PickerMode::OpenFile, 4), [5]);
    assert_eq!(handles(&to_save(), PickerMode::SaveFile, 4), [6]);
    assert!(handles(&to_open(), PickerMode::PickFolder, 4).is_empty());
}

#[test]
fn a_row_of_the_list_is_the_filter_it_stands_for() {
    assert_eq!(filter_of("Imagens (*.png;*.jpg)"), PickerFilter::new("Imagens", "*.png;*.jpg"));
    // Only the last brackets are Windows' own.
    let named = filter_of("Projeto (antigo) (*.psd)");
    assert_eq!(named, PickerFilter::new("Projeto (antigo)", "*.psd"));
    assert!(filter_of("Todos os arquivos (*.*)").is_wildcard_all());
    // With the extensions hidden nothing says which they are: none is kept from being seen.
    let hidden = filter_of("Documento (antigo)");
    assert_eq!(hidden.label, "Documento (antigo)");
    assert!(hidden.is_wildcard_all());
}

#[test]
fn several_files_are_typed_each_in_quotes() {
    let paths = [PathBuf::from(r"C:\a b\1.txt"), PathBuf::from(r"D:\2.txt")];
    assert_eq!(typed(&paths[..1]), r"C:\a b\1.txt");
    assert_eq!(typed(&paths), r#""C:\a b\1.txt" "D:\2.txt""#);
}

#[test]
fn the_address_says_the_folder_in_any_language() {
    assert_eq!(shown_in(r"Endereço: C:\Work"), r"C:\Work");
    assert_eq!(shown_in("Address: Downloads"), "Downloads");
    assert_eq!(shown_in("Adresse\u{a0}: Images"), "Images");
    assert_eq!(shown_in(r"C:\Work"), r"C:\Work");

    let here = env!("CARGO_MANIFEST_DIR");
    assert_eq!(folder_of(&format!("Endereço: {here}")), Some(PathBuf::from(here)));
    assert_eq!(folder_of(&format!(r"Endereço: {here}\not-there")), None);
    assert_eq!(folder_of("Endereço: Este Computador, ou outro lugar sem pasta"), None);
}

#[test]
fn only_makos_own_programs_are_left_alone() {
    let ours = Path::new(r"D:\Mako\dist\mako-shell.exe");
    assert!(is_in_the_folder_of(Path::new(r"d:\mako\DIST\mako-notes.exe"), ours));
    assert!(!is_in_the_folder_of(Path::new(r"D:\Mako\dist\sub\app.exe"), ours));
    assert!(!is_in_the_folder_of(Path::new(r"C:\Apps\Discord.exe"), ours));
}

/// With `MAKO_DIALOG_ASKS`, a command that opens one of Windows' dialogs and says what came of it;
/// the Finder has to be next to this test. For a desktop nobody sees: `scripts` has none to open it.
#[test]
#[ignore = "opens windows: only on a desktop of its own"]
fn a_dialog_of_another_program_is_answered_by_the_finder() {
    let asks = std::env::var("MAKO_DIALOG_ASKS").expect("the command that opens a dialog");
    super::follow(true);
    let said = std::process::Command::new("cmd").args(["/c", &asks]).output().expect("it runs");
    super::end();
    println!("{}", String::from_utf8_lossy(&said.stdout));
}
