//! Portable Import/Export codecs for Mako Notes (`.md`, `.txt`, `.html`, `.pdf`, `.enex`).
//!
//! Zero external crates; HTML/ENEX importers strip scripts/tags safely without execution.

use std::fmt::Write as _;

use notes_core::{Block, BlockKind, Note, NoteDoc, ParagraphKind, doc_to_markdown, markdown_to_doc};

/// Exports a single unlocked note to bytes according to file extension.
pub(super) fn export_note(note: &Note, ext: &str) -> Result<Vec<u8>, ()> {
    if note.locked {
        return Err(());
    }
    match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
        "md" | "markdown" => Ok(doc_to_markdown(&note.doc).into_bytes()),
        "txt" => Ok(note.doc.plain_text().into_bytes()),
        "html" | "htm" => Ok(export_html(note).into_bytes()),
        "pdf" => Ok(export_pdf(note)),
        _ => Ok(doc_to_markdown(&note.doc).into_bytes()),
    }
}

/// Imports a note document from `.md`, `.txt`, `.html`, or `.enex` bytes.
pub(super) fn import_document(ext: &str, text: &str) -> NoteDoc {
    match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
        "md" | "markdown" => markdown_to_doc(text),
        "html" | "htm" => html_to_doc(text),
        "enex" => enex_to_doc(text),
        _ => txt_to_doc(text),
    }
}

/// Renders a standalone semantic HTML5 document with escaped user text.
pub(super) fn export_html(note: &Note) -> String {
    let mut body = String::new();
    for block in &note.doc.blocks {
        match &block.kind {
            BlockKind::Text { kind, .. } => {
                let txt = escape_html(&block.plain_text());
                match kind {
                    ParagraphKind::Title => {
                        let _ = writeln!(body, "<h1>{txt}</h1>");
                    }
                    ParagraphKind::Heading => {
                        let _ = writeln!(body, "<h2>{txt}</h2>");
                    }
                    ParagraphKind::Subheading => {
                        let _ = writeln!(body, "<h3>{txt}</h3>");
                    }
                    ParagraphKind::Quote => {
                        let _ = writeln!(body, "<blockquote>{txt}</blockquote>");
                    }
                    ParagraphKind::Code => {
                        let _ = writeln!(body, "<pre><code>{txt}</code></pre>");
                    }
                    ParagraphKind::Checklist { checked, .. } => {
                        let attr = if *checked { "checked" } else { "" };
                        let _ = writeln!(
                            body,
                            "<label><input type=\"checkbox\" {attr} disabled> {txt}</label><br>"
                        );
                    }
                    ParagraphKind::BulletList { .. }
                    | ParagraphKind::DashedList { .. }
                    | ParagraphKind::NumberedList { .. } => {
                        let _ = writeln!(body, "<li>{txt}</li>");
                    }
                    ParagraphKind::Body => {
                        let _ = writeln!(body, "<p>{txt}</p>");
                    }
                }
            }
            BlockKind::Divider => {
                let _ = writeln!(body, "<hr>");
            }
            BlockKind::Table(tbl) => {
                let _ = writeln!(body, "<table>");
                for row in &tbl.rows {
                    let _ = write!(body, "<tr>");
                    for cell in row {
                        let _ = write!(body, "<td>{}</td>", escape_html(&cell.plain_text()));
                    }
                    let _ = writeln!(body, "</tr>");
                }
                let _ = writeln!(body, "</table>");
            }
            BlockKind::Attachment(att) => {
                let _ = writeln!(body, "<p>[{}]</p>", escape_html(&att.display_name));
            }
            BlockKind::Audio(aud) => {
                let _ = writeln!(body, "<p>[{}]</p>", escape_html(&aud.title));
            }
            BlockKind::LinkCard(card) => {
                let label = escape_html(card.title.as_deref().unwrap_or(&card.url));
                let href = escape_html(&card.url);
                let _ = writeln!(body, "<p><a href=\"{href}\">{label}</a></p>");
            }
            BlockKind::Drawing(_) => {}
        }
    }
    let title = escape_html(&note.title);
    format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>{title}</title><style>body{{font-family:\"Mako iPanema\",system-ui,sans-serif;max-width:720px;margin:2rem auto;padding:0 1rem;line-height:1.5;color:#1d1d22}}table{{border-collapse:collapse;width:100%}}td{{border:1px solid #d8d6d0;padding:6px 10px}}pre{{background:#f3f3f5;padding:12px;border-radius:6px}}</style></head><body>\n{body}</body></html>\n"
    )
}

/// Minimal zero-dependency PDF 1.4 writer producing clean multi-line Letter pages.
pub(super) fn export_pdf(note: &Note) -> Vec<u8> {
    let mut lines: Vec<(bool, String)> = Vec::new();
    for block in &note.doc.blocks {
        let is_bold = matches!(
            block.paragraph_kind(),
            Some(ParagraphKind::Title | ParagraphKind::Heading | ParagraphKind::Subheading)
        );
        let raw = match &block.kind {
            BlockKind::Divider => "________________________________________".to_string(),
            BlockKind::Table(t) => t.to_tsv(),
            _ => block.plain_text(),
        };
        for part in raw.lines() {
            for wrapped in wrap_ascii(part, 82) {
                lines.push((is_bold, pdf_escape(&wrapped)));
            }
        }
        if raw.is_empty() {
            lines.push((false, String::new()));
        }
    }

    let mut content = String::from("BT\n");
    let mut y = 740.0_f32;
    for (bold, line) in lines.iter().take(48) {
        let font = if *bold { "/F2 14 Tf" } else { "/F1 11 Tf" };
        let _ = writeln!(content, "{font}\n1 0 0 1 54 {y:.1} Tm ({line}) Tj");
        y -= if *bold { 20.0 } else { 15.0 };
        if y < 54.0 {
            break;
        }
    }
    content.push_str("ET\n");
    let content_bytes = content.into_bytes();

    let objs: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R /F2 5 0 R >> >> /Contents 6 0 R >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>".to_vec(),
        format!(
            "<< /Length {} >>\nstream\n{}endstream",
            content_bytes.len(),
            String::from_utf8_lossy(&content_bytes)
        )
        .into_bytes(),
    ];

    let mut out = Vec::with_capacity(1024 + content_bytes.len());
    out.extend_from_slice(b"%PDF-1.4\n");
    let mut offsets = Vec::with_capacity(objs.len() + 1);
    offsets.push(0usize);
    for (i, obj) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice((i + 1).to_string().as_bytes());
        out.extend_from_slice(b" 0 obj\n");
        out.extend_from_slice(obj);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref_pos = out.len();
    out.extend_from_slice(b"xref\n0 ");
    out.extend_from_slice((objs.len() + 1).to_string().as_bytes());
    out.extend_from_slice(b"\n0000000000 65535 f \n");
    for off in &offsets[1..] {
        let row = format!("{off:010} 00000 n \n");
        out.extend_from_slice(row.as_bytes());
    }
    let trailer = format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n",
        objs.len() + 1
    );
    out.extend_from_slice(trailer.as_bytes());
    out
}

fn txt_to_doc(text: &str) -> NoteDoc {
    let mut blocks = Vec::new();
    let mut id = 1u64;
    for (i, line) in text.lines().enumerate() {
        let kind = if i == 0 {
            ParagraphKind::Title
        } else {
            ParagraphKind::Body
        };
        blocks.push(Block::text(id, kind, line));
        id += 1;
    }
    if blocks.is_empty() {
        blocks.push(Block::text(1, ParagraphKind::Title, ""));
        id = 2;
    }
    NoteDoc {
        blocks,
        next_block_id: id,
    }
}

fn html_to_doc(html: &str) -> NoteDoc {
    let stripped = strip_script_and_tags(html);
    txt_to_doc(&stripped)
}

fn enex_to_doc(xml: &str) -> NoteDoc {
    let title = extract_xml_tag(xml, "title").unwrap_or_default();
    let content_raw = extract_xml_tag(xml, "content").unwrap_or_default();
    let content_clean = content_raw
        .replace("<![CDATA[", "")
        .replace("]]>", "");
    let body = strip_script_and_tags(&content_clean);
    let combined = if title.is_empty() {
        body
    } else if body.trim().is_empty() {
        title
    } else {
        format!("{title}\n{body}")
    };
    txt_to_doc(&combined)
}

fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].trim().to_string())
}

fn strip_script_and_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    let mut in_script = false;
    let lower = input.to_ascii_lowercase();
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if lower[i..].starts_with("<script") {
            in_script = true;
        } else if lower[i..].starts_with("</script>") {
            in_script = false;
            i += 9;
            continue;
        }
        if in_script {
            i += 1;
            continue;
        }
        let ch = input[i..].chars().next().unwrap_or(' ');
        if ch == '<' {
            if lower[i..].starts_with("</p")
                || lower[i..].starts_with("</div")
                || lower[i..].starts_with("</h")
                || lower[i..].starts_with("<br")
            {
                out.push('\n');
            }
            in_tag = true;
        } else if ch == '>' {
            in_tag = false;
        } else if !in_tag {
            out.push(ch);
        }
        i += ch.len_utf8();
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn pdf_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            '\\' => out.push_str("\\\\"),
            c if c.is_ascii() && !c.is_ascii_control() => out.push(c),
            _ => out.push('?'),
        }
    }
    out
}

fn wrap_ascii(line: &str, max_chars: usize) -> Vec<String> {
    if line.chars().count() <= max_chars {
        return vec![line.to_string()];
    }
    let mut out = Vec::new();
    let mut cur = String::new();
    for word in line.split_whitespace() {
        if !cur.is_empty() && cur.chars().count() + word.chars().count() + 1 > max_chars {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_md_html_pdf_and_import_md_txt_enex_round_trip() {
        let mut note = Note::new(1, None, ParagraphKind::Title, 1);
        note.title = "Roadmap".into();
        note.doc.blocks = vec![
            Block::text(1, ParagraphKind::Title, "Roadmap"),
            Block::text(2, ParagraphKind::Body, "Ship Bloco 10 safely."),
            Block {
                id: 3,
                kind: BlockKind::Divider,
            },
        ];

        let md = String::from_utf8(export_note(&note, "md").unwrap()).unwrap();
        assert!(md.contains("# Roadmap"));
        let back = import_document("md", &md);
        assert!(back.plain_text().contains("Ship Bloco 10 safely."));

        let html = String::from_utf8(export_note(&note, "html").unwrap()).unwrap();
        assert!(html.contains("<h1>Roadmap</h1>"));

        let pdf = export_note(&note, "pdf").unwrap();
        assert!(pdf.starts_with(b"%PDF-1.4"));
        assert!(pdf.ends_with(b"%%EOF\n"));

        // Locked notes are never exported.
        note.locked = true;
        assert!(export_note(&note, "md").is_err());

        // Safe ENEX import strips scripts and preserves text.
        let enex = "<en-export><note><title>Clip</title><content><![CDATA[<div>Hello</div><script>alert(1)</script><p>World</p>]]></content></note></en-export>";
        let doc = import_document("enex", enex);
        let plain = doc.plain_text();
        assert!(plain.contains("Clip"));
        assert!(plain.contains("Hello"));
        assert!(plain.contains("World"));
        assert!(!plain.contains("alert(1)"));
    }
}
