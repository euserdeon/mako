//! Which program something picked to be opened starts, to tell whether it is running already: its
//! window then comes forward, with the same motion as from the Dock, rather than the program being
//! started again for it to do so by itself.

/// The program a shortcut, a path or a packaged app's id starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartedApp {
    /// This one, started as it is.
    Program(String),
    /// The one called `exe` somewhere under `folder`, started by its updater (Discord and others).
    Updated { folder: String, exe: String },
    /// A packaged app: its name and its publisher's id.
    Package { name: String, publisher: String },
}

fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

fn starts_with(text: &str, start: &str) -> bool {
    text.get(..start.len()).is_some_and(|head| head.eq_ignore_ascii_case(start))
}

fn ends_with(text: &str, end: &str) -> bool {
    let at = text.len().checked_sub(end.len());
    at.and_then(|at| text.get(at..)).is_some_and(|tail| tail.eq_ignore_ascii_case(end))
}

impl StartedApp {
    /// What running `path` with `args` starts. `None` when that cannot be told, or is something
    /// of its own in a program that does many things: a site in a browser, a profile, a folder.
    pub fn of(path: &str, args: &str) -> Option<Self> {
        let path = path.trim().trim_matches('"');
        if !ends_with(path, ".exe") || file_name(path).eq_ignore_ascii_case("explorer.exe") {
            return None;
        }
        let args = args.trim();
        if args.is_empty() {
            return Some(Self::Program(path.to_owned()));
        }
        let (_, after) = args.split_once("--processStart")?;
        let after = after.trim_start_matches([' ', '=']);
        let exe = match after.strip_prefix('"') {
            Some(quoted) => quoted.split('"').next()?,
            None => after.split_whitespace().next()?,
        };
        let folder = path.strip_suffix(file_name(path))?;
        ends_with(exe, ".exe").then(|| Self::Updated {
            folder: folder.to_owned(),
            exe: file_name(exe).to_owned(),
        })
    }

    /// The same for `shell:AppsFolder\\<name>_<publisher>!<app>`.
    pub fn of_package(target: &str) -> Option<Self> {
        const FOLDER: &str = "shell:AppsFolder\\";
        let id = starts_with(target, FOLDER).then(|| &target[FOLDER.len()..])?;
        let (name, publisher) = id.split_once('!')?.0.rsplit_once('_')?;
        (!name.is_empty() && !publisher.is_empty()).then(|| Self::Package {
            name: name.to_owned(),
            publisher: publisher.to_owned(),
        })
    }

    /// Whether the program at `exe_path` is this one.
    pub fn is(&self, exe_path: &str) -> bool {
        match self {
            Self::Program(path) => path.eq_ignore_ascii_case(exe_path),
            Self::Updated { folder, exe } => {
                starts_with(exe_path, folder) && file_name(exe_path).eq_ignore_ascii_case(exe)
            }
            // `<name>_<version>_<architecture>__<publisher>`, a folder of its own.
            Self::Package { name, publisher } => exe_path.split(['\\', '/']).any(|part| {
                starts_with(part, name)
                    && part[name.len()..].starts_with('_')
                    && ends_with(part, publisher)
                    && part[..part.len() - publisher.len()].ends_with("__")
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shortcut_is_matched_to_the_program_that_runs() {
        let firefox = r"C:\Program Files\Mozilla Firefox\firefox.exe";
        let app = StartedApp::of(firefox, "").unwrap();
        assert!(app.is(r"c:\program files\mozilla firefox\FIREFOX.exe"));
        assert!(!app.is(r"C:\Other\firefox.exe"));

        let discord = r"C:\Users\A\AppData\Local\Discord\Update.exe";
        for args in ["--processStart Discord.exe", "--processStart \"Discord.exe\" --x"] {
            let app = StartedApp::of(discord, args).unwrap();
            assert!(app.is(r"C:\Users\A\AppData\Local\Discord\app-1.0.9270\Discord.exe"));
            assert!(!app.is(r"C:\Users\A\AppData\Local\Slack\app-4\Discord.exe"));
            assert!(!app.is(discord));
        }

        let app = StartedApp::of_package(r"shell:AppsFolder\5319275A.WhatsAppDesktop_cv1g1gvanyjgm!App");
        let app = app.unwrap();
        let folder = r"C:\Program Files\WindowsApps\5319275A.WhatsAppDesktop_2.2610.4.0_x64__cv1g1gvanyjgm";
        assert!(app.is(&format!(r"{folder}\WhatsApp.Root.exe")));
        assert!(!app.is(r"C:\Program Files\WindowsApps\5319275A.WhatsAppBeta_2.0_x64__cv1g1gvanyjgm\W.exe"));
    }

    /// What opens something of its own is started, whatever runs already.
    #[test]
    fn a_site_a_folder_and_a_file_are_opened_as_ever() {
        let chrome = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
        assert_eq!(StartedApp::of(chrome, "--profile-directory=Default --app-id=abc"), None);
        assert_eq!(StartedApp::of(r"C:\Windows\explorer.exe", ""), None);
        assert_eq!(StartedApp::of(r"C:\Users\A\note.txt", ""), None);
        assert_eq!(StartedApp::of_package("ms-settings:display"), None);
        assert_eq!(StartedApp::of_package("é"), None);
    }
}
