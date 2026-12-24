//! The style sheet of the user's own that every page wears, chosen in the settings (Advanced).

use std::path::Path;

/// The largest one read.
const MOST: u64 = 1 << 20;

/// The words of the sheet at `path`, when there is one that can be read.
pub(super) fn read(path: &str) -> Option<String> {
    let path = Path::new(path);
    let fits = !path.as_os_str().is_empty() && std::fs::metadata(path).is_ok_and(|about| about.is_file() && about.len() <= MOST);
    let raw = fits.then(|| std::fs::read(path).ok())??;
    let css = String::from_utf8_lossy(&raw);
    let css = css.trim_start_matches('\u{feff}').trim();
    (!css.is_empty()).then(|| css.to_string())
}

/// The script that dresses a page in `css`, in the place of what it wore; with none, undresses it.
/// A page keeps the sheet by a name of ours, for another to take its place while it is open. The rules win over the page's own only where they say `!important`, as in any browser.
pub(super) fn script(css: Option<&str>) -> String {
    // As JSON it is a string of the script's language too, whatever is in it.
    let css = serde_json::to_string(&css).unwrap_or_else(|_| "null".into());
    format!(
        "(() => {{ try {{ const css = {css}, key = Symbol.for('sonari.sheet'), was = window[key]; \
         const others = [...document.adoptedStyleSheets].filter(s => s !== was); \
         if (css === null) {{ document.adoptedStyleSheets = others; delete window[key]; return; }} \
         const sheet = new CSSStyleSheet(); sheet.replaceSync(css); \
         document.adoptedStyleSheets = [...others, sheet]; \
         Object.defineProperty(window, key, {{ value: sheet, configurable: true }}); }} catch {{}} }})();"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whatever_is_in_the_sheet_stays_a_string() {
        let js = script(Some("a::after { content: \"</script>'\\\\\"; }\n/* ` ${x} */"));
        assert!(js.contains(r#"content: \"</script>'\\\\\"; }\n/* ` ${x} */""#), "{js}");
        assert!(!js.contains('\n'), "a line of it would end the string");
        assert!(script(None).contains("const css = null"));
    }

    #[test]
    fn only_a_sheet_that_is_there_is_worn() {
        let file = std::env::temp_dir().join(format!("mako-sheet-{}.css", std::process::id()));
        std::fs::write(&file, "\u{feff}body { color: red !important; }\n").unwrap();
        assert_eq!(read(&file.to_string_lossy()).as_deref(), Some("body { color: red !important; }"));
        std::fs::write(&file, "  \n").unwrap();
        assert_eq!(read(&file.to_string_lossy()), None);
        let _ = std::fs::remove_file(&file);
        assert_eq!(read(&file.to_string_lossy()), None);
        assert_eq!(read(""), None);
    }
}
