//! Lightweight, zero-dependency syntax tokenizer for Quick Look Pro code previews.
//!
//! Produces per-line `(slice, TokenKind)` spans so the Quick Look sheet can render crisp
//! Xcode-inspired Light & Dark syntax highlighting without any external crates or allocations
//! outside the visible viewport.

/// Semantic highlight category for a source code token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxTokenKind {
    Plain,
    Keyword,
    String,
    Comment,
    Number,
    TypeName,
    Attribute,
}

/// Xcode-inspired syntax palette tuned for legibility on both Dark and Light Liquid Glass sheets.
#[derive(Debug, Clone, Copy)]
pub struct SyntaxPalette {
    pub plain: u32,
    pub keyword: u32,
    pub string: u32,
    pub comment: u32,
    pub number: u32,
    pub type_name: u32,
    pub attribute: u32,
    pub line_number: u32,
}

impl SyntaxPalette {
    pub const fn for_theme(dark: bool, fallback_plain: u32, fallback_muted: u32) -> Self {
        if dark {
            Self {
                plain: fallback_plain,
                keyword: 0xFF_FF7AB2,   // Xcode Dark magenta
                string: 0xFF_FC6A5D,    // Xcode Dark coral
                comment: 0xFF_7F8C98,   // Muted slate
                number: 0xFF_D0BF69,    // Warm gold
                type_name: 0xFF_5DD8FF, // Bright cyan
                attribute: 0xFF_FFA14F, // Amber
                line_number: fallback_muted,
            }
        } else {
            Self {
                plain: fallback_plain,
                keyword: 0xFF_9B2393,   // Xcode Light magenta
                string: 0xFF_C41A16,    // Xcode Light crimson
                comment: 0xFF_5D6C79,   // Slate gray
                number: 0xFF_1C00CF,    // Deep cobalt
                type_name: 0xFF_0B4F79, // Deep teal
                attribute: 0xFF_643820, // Sienna
                line_number: fallback_muted,
            }
        }
    }

    #[inline]
    pub const fn color(self, kind: SyntaxTokenKind) -> u32 {
        match kind {
            SyntaxTokenKind::Plain => self.plain,
            SyntaxTokenKind::Keyword => self.keyword,
            SyntaxTokenKind::String => self.string,
            SyntaxTokenKind::Comment => self.comment,
            SyntaxTokenKind::Number => self.number,
            SyntaxTokenKind::TypeName => self.type_name,
            SyntaxTokenKind::Attribute => self.attribute,
        }
    }
}

/// Returns `true` if `ext` benefits from syntax highlighting in Quick Look.
pub fn supports_highlighting(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "rs" | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "py"
            | "c"
            | "h"
            | "cpp"
            | "hpp"
            | "cs"
            | "go"
            | "java"
            | "kt"
            | "swift"
            | "json"
            | "toml"
            | "yaml"
            | "yml"
            | "sh"
            | "ps1"
            | "sql"
            | "css"
            | "scss"
            | "html"
            | "xml"
            | "md"
            | "markdown"
            | "lua"
            | "zig"
    )
}

/// Tokenizes a single line of source code into non-overlapping `(&str, SyntaxTokenKind)` spans.
pub fn tokenize_line<'a>(line: &'a str, ext: &str) -> Vec<(&'a str, SyntaxTokenKind)> {
    let ext_lower = ext.to_ascii_lowercase();
    if !supports_highlighting(&ext_lower) || line.is_empty() {
        return vec![(line, SyntaxTokenKind::Plain)];
    }

    // Markdown quick pass: headings & fenced code markers.
    if matches!(ext_lower.as_str(), "md" | "markdown") {
        let trimmed = line.trim_start();
        if trimmed.starts_with('#') {
            return vec![(line, SyntaxTokenKind::Keyword)];
        }
        if trimmed.starts_with("```") {
            return vec![(line, SyntaxTokenKind::Attribute)];
        }
        if trimmed.starts_with('>') {
            return vec![(line, SyntaxTokenKind::Comment)];
        }
    }

    let hash_comments = matches!(
        ext_lower.as_str(),
        "py" | "toml" | "yaml" | "yml" | "sh" | "ps1"
    );
    let slash_comments = !hash_comments && !matches!(ext_lower.as_str(), "sql" | "lua");
    let dash_comments = matches!(ext_lower.as_str(), "sql" | "lua");

    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut out = Vec::with_capacity(8);

    while i < len {
        let b = bytes[i];

        // Line comments
        if slash_comments && i + 1 < len && b == b'/' && bytes[i + 1] == b'/' {
            out.push((&line[i..], SyntaxTokenKind::Comment));
            break;
        }
        if dash_comments && i + 1 < len && b == b'-' && bytes[i + 1] == b'-' {
            out.push((&line[i..], SyntaxTokenKind::Comment));
            break;
        }
        if hash_comments && b == b'#' {
            out.push((&line[i..], SyntaxTokenKind::Comment));
            break;
        }

        // Rust attributes `#[...]` / `#![...]` or TOML `[section]`
        if (ext_lower == "rs" && b == b'#' && i + 1 < len && (bytes[i + 1] == b'[' || bytes[i + 1] == b'!'))
            || (ext_lower == "toml" && b == b'[' && line[..i].trim().is_empty())
        {
            out.push((&line[i..], SyntaxTokenKind::Attribute));
            break;
        }

        // Quoted strings ("..." or '...' or `...`)
        if b == b'"' || b == b'`' || (b == b'\'' && ext_lower != "rs") {
            let quote = b;
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push((&line[start..i], SyntaxTokenKind::String));
            continue;
        }

        // Numbers
        if b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < len
                && (bytes[i].is_ascii_alphanumeric()
                    || bytes[i] == b'_'
                    || (bytes[i] == b'.' && i + 1 < len && bytes[i + 1].is_ascii_digit()))
            {
                i += 1;
            }
            out.push((&line[start..i], SyntaxTokenKind::Number));
            continue;
        }

        // Identifiers / Keywords / Types
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &line[start..i];
            let kind = if is_keyword(word, &ext_lower) {
                SyntaxTokenKind::Keyword
            } else if word.starts_with(|c: char| c.is_ascii_uppercase())
                && word.chars().any(|c| c.is_ascii_lowercase())
            {
                SyntaxTokenKind::TypeName
            } else {
                SyntaxTokenKind::Plain
            };
            out.push((word, kind));
            continue;
        }

        // Plain punctuation / whitespace run (advance cleanly by UTF-8 char boundary)
        let start = i;
        let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
        while i < len {
            let nb = bytes[i];
            if nb.is_ascii_alphanumeric()
                || nb == b'_'
                || nb == b'"'
                || nb == b'\''
                || nb == b'`'
                || nb == b'/'
                || nb == b'#'
                || nb == b'-'
                || nb == b'['
            {
                break;
            }
            let step = line[i..].chars().next().map_or(1, char::len_utf8);
            i += step;
        }
        out.push((&line[start..i], SyntaxTokenKind::Plain));
    }

    out
}

fn is_keyword(word: &str, ext: &str) -> bool {
    match ext {
        "json" => matches!(word, "true" | "false" | "null"),
        "toml" | "yaml" | "yml" => matches!(word, "true" | "false" | "null"),
        "py" => matches!(
            word,
            "def"
                | "class"
                | "if"
                | "elif"
                | "else"
                | "for"
                | "while"
                | "in"
                | "return"
                | "import"
                | "from"
                | "as"
                | "with"
                | "try"
                | "except"
                | "finally"
                | "raise"
                | "pass"
                | "break"
                | "continue"
                | "async"
                | "await"
                | "and"
                | "or"
                | "not"
                | "True"
                | "False"
                | "None"
                | "lambda"
                | "yield"
        ),
        _ => matches!(
            word,
            "fn" | "let"
                | "mut"
                | "pub"
                | "struct"
                | "enum"
                | "impl"
                | "trait"
                | "for"
                | "in"
                | "while"
                | "loop"
                | "if"
                | "else"
                | "match"
                | "return"
                | "use"
                | "mod"
                | "const"
                | "static"
                | "type"
                | "where"
                | "async"
                | "await"
                | "move"
                | "ref"
                | "self"
                | "Self"
                | "super"
                | "crate"
                | "true"
                | "false"
                | "unsafe"
                | "extern"
                | "break"
                | "continue"
                | "function"
                | "var"
                | "class"
                | "interface"
                | "export"
                | "import"
                | "from"
                | "default"
                | "new"
                | "this"
                | "null"
                | "undefined"
                | "void"
                | "int"
                | "float"
                | "double"
                | "bool"
                | "char"
                | "switch"
                | "case"
                | "try"
                | "catch"
                | "finally"
                | "throw"
                | "package"
                | "func"
                | "defer"
                | "go"
                | "select"
                | "SELECT"
                | "FROM"
                | "WHERE"
                | "JOIN"
                | "INSERT"
                | "UPDATE"
                | "DELETE"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizes_rust_keywords_types_strings_numbers_and_comments() {
        let spans = tokenize_line(r#"pub fn count(n: usize) -> String { "ok" } // hi"#, "rs");
        assert!(spans.iter().any(|&(s, k)| s == "pub" && k == SyntaxTokenKind::Keyword));
        assert!(spans.iter().any(|&(s, k)| s == "fn" && k == SyntaxTokenKind::Keyword));
        assert!(spans.iter().any(|&(s, k)| s == "String" && k == SyntaxTokenKind::TypeName));
        assert!(spans.iter().any(|&(s, k)| s == "\"ok\"" && k == SyntaxTokenKind::String));
        assert!(spans.iter().any(|&(s, k)| s == "// hi" && k == SyntaxTokenKind::Comment));

        let num_spans = tokenize_line("let x = 42.5;", "rs");
        assert!(num_spans.iter().any(|&(s, k)| s == "42.5" && k == SyntaxTokenKind::Number));
    }
}
