//! Links as they travel between programs when they are dragged: what counts as one, the
//! shortcut file (`.url`) Windows keeps one in, and the address of a file on this computer.

/// A page and what it is called, dragged from one place to another.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Link {
    pub url: String,
    pub title: String,
}

/// The longest name a shortcut is given, before its ending.
const LONGEST_NAME: usize = 80;

/// What a page can show by itself, by a file's ending. The rest a page would only download again.
const SHOWN: [&str; 33] = [
    "html", "htm", "xhtml", "mhtml", "mht", "svg", "png", "jpg", "jpeg", "gif", "webp", "bmp", "avif", "ico", "pdf", "txt",
    "md", "log", "json", "xml", "csv", "css", "js", "mp4", "webm", "m4v", "mov", "mp3", "m4a", "wav", "ogg", "flac", "opus",
];

/// The address in `text`, when that is all it holds and a page can be there: no script, nor
/// anything else that would run by being dropped.
pub fn address_in(text: &str) -> Option<&str> {
    let text = text.trim();
    let lower = text.get(..8).unwrap_or(text).to_ascii_lowercase();
    let known = ["https://", "http://", "file:///"].iter().find(|scheme| lower.starts_with(**scheme))?;
    (text.len() > known.len() && !text.chars().any(|c| c.is_whitespace() || c.is_control())).then_some(text)
}

/// The address a shortcut file points to, from what is in it.
pub fn shortcut_address(content: &str) -> Option<String> {
    let mut inside = false;
    for line in content.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line.eq_ignore_ascii_case("[InternetShortcut]");
        } else if inside
            && let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("url")
        {
            return address_in(value).map(str::to_string);
        }
    }
    None
}

/// What is in the shortcut file of `url`.
pub fn shortcut_file(url: &str) -> String {
    format!("[InternetShortcut]\r\nURL={url}\r\n")
}

/// A shortcut's file name: the page's title without what a name cannot have, or its site's.
pub fn shortcut_name(link: &Link) -> String {
    let clean = |text: &str| -> String {
        let text: String = text
            .chars()
            .map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { ' ' } else { c })
            .collect();
        let words: Vec<&str> = text.split_whitespace().collect();
        let short: String = words.join(" ").chars().take(LONGEST_NAME).collect();
        short.trim_matches(|c: char| c == '.' || c.is_whitespace()).to_string()
    };
    let title = clean(&link.title);
    let name = if title.is_empty() { clean(&super::display_address(&link.url)) } else { title };
    let name = if name.is_empty() { "link".to_string() } else { name };
    // Windows keeps these names for devices, whatever follows them.
    let device = name.split('.').next().unwrap_or_default().trim().to_ascii_uppercase();
    let numbered = device.len() == 4 && (device.starts_with("COM") || device.starts_with("LPT")) && device.ends_with(|c: char| c.is_ascii_digit());
    let taken = numbered || matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL");
    if taken { format!("_{name}.url") } else { format!("{name}.url") }
}

/// Whether a page can show the file named `name`.
pub fn is_shown(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, kind)| SHOWN.contains(&kind.to_ascii_lowercase().as_str()))
}

/// The address of a file by its path on this computer, or on another of the network.
pub fn file_address(path: &str) -> String {
    let path = path.strip_prefix(r"\\?\UNC\").map_or_else(
        || path.strip_prefix(r"\\?\").unwrap_or(path).to_string(),
        |rest| format!(r"\\{rest}"),
    );
    let (start, rest) = match path.strip_prefix(r"\\") {
        Some(shared) => ("file://", shared),
        None => ("file:///", path.as_str()),
    };
    let mut address = String::from(start);
    for byte in rest.bytes() {
        match byte {
            b'\\' => address.push('/'),
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' | b':' => address.push(byte as char),
            _ => address.push_str(&format!("%{byte:02X}")),
        }
    }
    address
}

/// The reverse of [`file_address`], for a person to read. `None` for any other address.
pub fn file_named(address: &str) -> Option<String> {
    let rest = address.get(..7).filter(|scheme| scheme.eq_ignore_ascii_case("file://")).map(|_| &address[7..])?;
    let rest = rest.split(['?', '#']).next()?;
    let path = super::settings::decode_query(&rest.replace('+', "%2B")).replace('/', "\\");
    Some(path.strip_prefix('\\').map_or_else(|| format!(r"\\{path}"), str::to_string))
}

/// The address of the file or folder that `text` names in full as Windows writes it: from its drive,
/// with either slash, or from the computer it is on (`\\nas\share`). In quotes too, as Explorer
/// copies a path. Only for what a person typed or another program asks for: a page's own links and
/// words go through [`super::resolve_input`], which takes no path, or a site could lead to a file.
pub fn path_address(text: &str) -> Option<String> {
    let text = text.trim();
    let path = text.strip_prefix('"').map_or(text, |rest| rest.strip_suffix('"').unwrap_or(rest));
    let from_drive = |path: &str| matches!(path.as_bytes(), [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic());
    let from_computer = |path: &str| path.starts_with(|c: char| c.is_alphanumeric());
    let whole = if let Some(rest) = path.strip_prefix(r"\\?\") {
        from_drive(rest) || rest.strip_prefix(r"UNC\").is_some_and(from_computer)
    } else {
        from_drive(path) || path.strip_prefix(r"\\").is_some_and(from_computer)
    };
    // No path has these: it is several of them, or words with one inside.
    (whole && !path.chars().any(|c| c == '"' || c.is_control())).then(|| file_address(path))
}

/// The link as the HTML other programs paste: its title, leading there.
pub fn link_html(link: &Link) -> String {
    let safe = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let title = if link.title.trim().is_empty() { &link.url } else { &link.title };
    format!("<a href=\"{}\">{}</a>", safe(&link.url), safe(title))
}

/// `fragment` in the envelope of Windows' "HTML Format": where it and the whole start and end, in
/// bytes.
pub fn clipboard_html(fragment: &str) -> String {
    const BEFORE: &str = "<html><body>\r\n<!--StartFragment-->";
    const AFTER: &str = "<!--EndFragment-->\r\n</body></html>";
    let head = |html: usize, end: usize, from: usize, to: usize| {
        format!("Version:0.9\r\nStartHTML:{html:010}\r\nEndHTML:{end:010}\r\nStartFragment:{from:010}\r\nEndFragment:{to:010}\r\n")
    };
    let html = head(0, 0, 0, 0).len();
    let from = html + BEFORE.len();
    let to = from + fragment.len();
    format!("{}{BEFORE}{fragment}{AFTER}", head(html, to + AFTER.len(), from, to))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(url: &str, title: &str) -> Link {
        Link { url: url.into(), title: title.into() }
    }

    #[test]
    fn only_an_address_of_a_page_counts_as_one() {
        assert_eq!(address_in(" https://a.com/b c"), None, "words, not an address");
        assert_eq!(address_in("\r\nHTTPS://a.com/b\0"), None, "nothing hidden at its end");
        assert_eq!(address_in(" HTTPS://a.com/b \r\n"), Some("HTTPS://a.com/b"));
        assert_eq!(address_in("file:///C:/a.html"), Some("file:///C:/a.html"));
        for no in ["", "https://", "javascript:alert(1)", "data:text/html,x", "a.com", "mako://settings", "é", "ação ação"] {
            assert_eq!(address_in(no), None, "{no}");
        }
    }

    #[test]
    fn a_shortcut_keeps_its_address() {
        let file = shortcut_file("https://a.com/?b=c&d=e");
        assert_eq!(shortcut_address(&file).as_deref(), Some("https://a.com/?b=c&d=e"));
        let edges = "[{000214A0}]\r\nProp3=19,11\r\nURL=https://wrong.com/\r\n[internetshortcut]\r\nIDList=\r\nurl = https://right.com/\r\n";
        assert_eq!(shortcut_address(edges).as_deref(), Some("https://right.com/"));
        assert_eq!(shortcut_address("[InternetShortcut]\r\nURL=javascript:alert(1)\r\n"), None);
        assert_eq!(shortcut_address("words"), None);
    }

    #[test]
    fn a_shortcuts_name_is_one_windows_takes() {
        assert_eq!(shortcut_name(&link("https://a.com/", "What is 1/2? | A: \"half\"")), "What is 1 2 A half.url");
        assert_eq!(shortcut_name(&link("https://www.a.com/x", " . ")), "a.com.url");
        assert_eq!(shortcut_name(&link("https://a.com/", "con")), "_con.url");
        assert_eq!(shortcut_name(&link("https://a.com/", "Lpt1.txt")), "_Lpt1.txt.url");
        assert_eq!(shortcut_name(&link("https://a.com/", "Concerto")), "Concerto.url");
        assert_eq!(shortcut_name(&link("https://a.com/", &"ç".repeat(300))).chars().count(), LONGEST_NAME + 4);
    }

    #[test]
    fn a_file_has_an_address_a_page_can_open() {
        assert_eq!(file_address(r"C:\My files\100% a#b.html"), "file:///C:/My%20files/100%25%20a%23b.html");
        assert_eq!(file_address(r"\\?\D:\a.png"), "file:///D:/a.png");
        assert_eq!(file_address(r"\\nas\share\a.pdf"), "file://nas/share/a.pdf");
        assert_eq!(file_address(r"\\?\UNC\nas\share\a.pdf"), "file://nas/share/a.pdf");
        assert_eq!(file_address(r"C:\ação.txt"), "file:///C:/a%C3%A7%C3%A3o.txt");
        assert!(is_shown("A.PDF") && is_shown("a.b.html"));
        assert!(!is_shown("setup.exe") && !is_shown("a.zip") && !is_shown("html"));
    }

    #[test]
    fn a_files_address_is_read_as_its_path() {
        for path in [r"C:\Área de Trabalho\100% a+b #1.html", r"\\nas\fotos\a b.png", r"D:\"] {
            assert_eq!(file_named(&file_address(path)).as_deref(), Some(path));
        }
        assert_eq!(file_named("FILE:///C:/a.html?b#c").as_deref(), Some(r"C:\a.html"));
        for no in ["https://a.com/", "file:", "", "fíle:///a"] {
            assert_eq!(file_named(no), None, "{no}");
        }
    }

    #[test]
    fn a_path_is_told_from_words_however_it_is_written() {
        for path in [
            r"C:\Users\Ana\Downloads\conta.pdf",
            "C:/Users/Ana/Downloads/conta.pdf",
            r#""C:\Users\Ana\Downloads\conta.pdf""#,
            " \"C:\\Users\\Ana\\Downloads\\conta.pdf\"\r\n",
            // The closing quote is not typed yet.
            r#""C:\Users\Ana\Downloads\conta.pdf"#,
            r"\\?\C:\Users\Ana\Downloads\conta.pdf",
        ] {
            assert_eq!(path_address(path).as_deref(), Some("file:///C:/Users/Ana/Downloads/conta.pdf"), "{path}");
        }
        assert_eq!(path_address(r"c:\Área de Trabalho\100% ação #1.html").as_deref(), Some("file:///c:/%C3%81rea%20de%20Trabalho/100%25%20a%C3%A7%C3%A3o%20%231.html"));
        assert_eq!(path_address(r"D:\").as_deref(), Some("file:///D:/"));
        assert_eq!(path_address(r"\\nas\fotos\a b.png").as_deref(), Some("file://nas/fotos/a%20b.png"));
        for no in [
            "", "\"", "C:", "C:a.html", "index.html", "file:///C:/a.html", "https://a.com/", "//a.com/b", r"a\b", r"1:\a", r"é:\a", "what is C:\\Windows",
            r#""C:\a.html" "C:\b.html""#, "C:\\a.html\nC:\\b.html", r"\\", r"\\.\PhysicalDrive0", r"\\?\GLOBALROOT\a", "rust book",
        ] {
            assert_eq!(path_address(no), None, "{no}");
        }
    }

    #[test]
    fn the_html_says_where_it_starts_and_ends() {
        let fragment = link_html(&link("https://a.com/?a=1&b=\"2\"", "A <b> & ç"));
        assert_eq!(fragment, "<a href=\"https://a.com/?a=1&amp;b=&quot;2&quot;\">A &lt;b&gt; &amp; ç</a>");
        let all = clipboard_html(&fragment);
        let at = |name: &str| -> usize {
            let from = all.find(name).unwrap() + name.len();
            all[from..from + 10].parse().unwrap()
        };
        assert_eq!(&all[at("StartFragment:")..at("EndFragment:")], fragment);
        assert!(all[at("StartHTML:")..].starts_with("<html>"));
        assert_eq!(at("EndHTML:"), all.len());
    }
}
