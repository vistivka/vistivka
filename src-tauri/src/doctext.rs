//! The text of an attachment, for AI programs: PDF, Word, Excel, PowerPoint,
//! OpenDocument, and whatever is text already (plain, CSV, HTML, a message…).
//! Pictures are handed over as they are; anything else has no text here.

use std::io::Read;

use anyhow::{anyhow, Result};

/// An archive member is read up to this much (a small file can unpack to a lot).
const MEMBER_MAX: u64 = 30 << 20;
/// Pictures up to this size are handed to AI programs.
pub const IMAGE_MAX: usize = 4 << 20;

pub enum Content {
    Text(String),
    /// A picture: its MIME type.
    Image(&'static str),
    /// No text in it that can be read here.
    Opaque,
}

fn ext(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

/// What can be made of this file.
pub fn read(name: &str, ctype: &str, data: &[u8]) -> Result<Content> {
    let ext = ext(name);
    let ctype = ctype.to_ascii_lowercase();
    let image = match (ext.as_str(), ctype.as_str()) {
        ("png", _) | (_, "image/png") => Some("image/png"),
        ("jpg" | "jpeg", _) | (_, "image/jpeg") => Some("image/jpeg"),
        ("gif", _) | (_, "image/gif") => Some("image/gif"),
        ("webp", _) | (_, "image/webp") => Some("image/webp"),
        _ => None,
    };
    if let Some(m) = image {
        return Ok(Content::Image(m));
    }
    let text = match ext.as_str() {
        "pdf" => pdf(data)?,
        "docx" | "docm" | "dotx" => docx(data)?,
        "xlsx" | "xlsm" => xlsx(data)?,
        "pptx" | "pptm" => pptx(data)?,
        "odt" | "ods" | "odp" | "ott" => odf(data)?,
        "html" | "htm" => crate::mailparse::html_to_text(&decode(data)),
        "eml" => message(data)?,
        "txt" | "csv" | "tsv" | "md" | "json" | "xml" | "ics" | "vcf" | "log" | "ini" | "yaml"
        | "yml" | "toml" | "rtf" => decode(data),
        _ if ctype == "application/pdf" => pdf(data)?,
        _ if ctype == "message/rfc822" => message(data)?,
        _ if ctype == "text/html" => crate::mailparse::html_to_text(&decode(data)),
        _ if ctype.starts_with("text/") => decode(data),
        _ => return Ok(Content::Opaque),
    };
    Ok(Content::Text(tidy(&text)))
}

/// UTF-8, or UTF-16 with a byte order mark, or else Windows-1251-ish bytes as UTF-8 lossily.
fn decode(data: &[u8]) -> String {
    let utf16 = |le: bool| {
        let units: Vec<u16> = data[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| {
                if le {
                    u16::from_le_bytes(c)
                } else {
                    u16::from_be_bytes(c)
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    };
    match data {
        [0xFF, 0xFE, ..] => utf16(true),
        [0xFE, 0xFF, ..] => utf16(false),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(data).into_owned(),
    }
}

/// No runs of blank lines, no trailing spaces.
fn tidy(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut blank = 0;
    for line in s.replace("\r\n", "\n").replace('\r', "\n").lines() {
        let line = line.trim_end();
        if line.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.trim().to_string()
}

fn pdf(data: &[u8]) -> Result<String> {
    // The parser can panic on a damaged file: that is "no text", not a crash.
    let owned = data.to_vec();
    std::panic::catch_unwind(move || pdf_extract::extract_text_from_mem(&owned))
        .map_err(|_| anyhow!("the PDF could not be read"))?
        .map_err(|e| anyhow!("the PDF could not be read: {e}"))
}

fn message(data: &[u8]) -> Result<String> {
    let m = crate::mailparse::parse_full(data)?;
    let body = m
        .body
        .text
        .filter(|t| !t.trim().is_empty())
        .or_else(|| m.body.html.as_deref().map(crate::mailparse::html_to_text))
        .unwrap_or_default();
    Ok(body)
}

// ---- Office files: zipped XML -------------------------------------------------------

struct Zip(zip::ZipArchive<std::io::Cursor<Vec<u8>>>);

impl Zip {
    fn open(data: &[u8]) -> Result<Self> {
        Ok(Self(zip::ZipArchive::new(std::io::Cursor::new(
            data.to_vec(),
        ))?))
    }

    fn names(&self) -> Vec<String> {
        self.0
            .file_names()
            .filter_map(|n| n.ok().map(|n| n.to_string()))
            .collect()
    }

    fn get(&mut self, name: &str) -> Option<String> {
        let f = self.0.by_name(name).ok()?;
        let mut s = String::new();
        f.take(MEMBER_MAX).read_to_string(&mut s).ok()?;
        Some(s)
    }
}

/// Members named `prefix<N>.xml`, by N.
fn numbered(z: &Zip, prefix: &str) -> Vec<String> {
    let mut list: Vec<(u32, String)> = z
        .names()
        .into_iter()
        .filter_map(|n| {
            let num = n.strip_prefix(prefix)?.strip_suffix(".xml")?.parse().ok()?;
            Some((num, n))
        })
        .collect();
    list.sort();
    list.into_iter().map(|(_, n)| n).collect()
}

fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';').filter(|e| *e < 12) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..end];
        let c = match ent {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => ent
                .strip_prefix("#x")
                .or_else(|| ent.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match c {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// How XML turns into text: what ends a line or a cell, what is a tab, what to skip.
struct Rules {
    lines: &'static [&'static str],
    cells: &'static [&'static str],
    tabs: &'static [&'static str],
    breaks: &'static [&'static str],
    skip: &'static [&'static str],
    /// Only the text inside these elements counts (empty: all text).
    only: &'static [&'static str],
}

fn xml_text(xml: &str, r: &Rules) -> String {
    let mut out = String::new();
    let mut skip = 0usize;
    let mut inside = 0usize;
    let mut rest = xml;
    while let Some(lt) = rest.find('<') {
        let text = &rest[..lt];
        if skip == 0 && (r.only.is_empty() || inside > 0) && !text.is_empty() {
            out.push_str(&unescape(text));
        }
        let Some(gt) = rest[lt..].find('>') else {
            break;
        };
        let tag = &rest[lt + 1..lt + gt];
        rest = &rest[lt + gt + 1..];
        if tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        let closing = tag.starts_with('/');
        let empty = tag.ends_with('/');
        let name = tag
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        if r.skip.contains(&name) {
            if closing {
                skip = skip.saturating_sub(1);
            } else if !empty {
                skip += 1;
            }
            continue;
        }
        if r.only.contains(&name) {
            if closing {
                inside = inside.saturating_sub(1);
            } else if !empty {
                inside += 1;
            }
        }
        if skip > 0 {
            continue;
        }
        if (closing || empty) && r.lines.contains(&name) {
            out.push('\n');
        } else if ((closing || empty) && r.cells.contains(&name))
            || (!closing && r.tabs.contains(&name))
        {
            out.push('\t');
        } else if !closing && r.breaks.contains(&name) {
            out.push('\n');
        }
    }
    out
}

const WORD: Rules = Rules {
    lines: &["w:p"],
    cells: &["w:tc"],
    tabs: &["w:tab"],
    breaks: &["w:br", "w:cr"],
    skip: &["w:instrText", "w:delText"],
    only: &["w:t"],
};

fn docx(data: &[u8]) -> Result<String> {
    let mut z = Zip::open(data)?;
    let body = z
        .get("word/document.xml")
        .ok_or_else(|| anyhow!("not a Word document"))?;
    let mut text = xml_text(&body, &WORD);
    for part in ["word/footnotes.xml", "word/endnotes.xml"] {
        if let Some(x) = z.get(part) {
            let t = xml_text(&x, &WORD);
            if !t.trim().is_empty() {
                text.push_str("\n\n");
                text.push_str(&t);
            }
        }
    }
    Ok(text)
}

fn pptx(data: &[u8]) -> Result<String> {
    let mut z = Zip::open(data)?;
    let rules = Rules {
        lines: &["a:p"],
        cells: &["a:tc"],
        tabs: &["a:tab"],
        breaks: &["a:br"],
        skip: &[],
        only: &["a:t"],
    };
    let mut out = String::new();
    for (i, name) in numbered(&z, "ppt/slides/slide").iter().enumerate() {
        if let Some(x) = z.get(name) {
            out.push_str(&format!("## Slide {}\n{}\n", i + 1, xml_text(&x, &rules)));
        }
    }
    if out.is_empty() {
        return Err(anyhow!("not a PowerPoint presentation"));
    }
    Ok(out)
}

fn odf(data: &[u8]) -> Result<String> {
    let mut z = Zip::open(data)?;
    let x = z
        .get("content.xml")
        .ok_or_else(|| anyhow!("not an OpenDocument file"))?;
    let rules = Rules {
        lines: &["text:p", "text:h", "table:table-row"],
        cells: &["table:table-cell"],
        tabs: &["text:tab"],
        breaks: &["text:line-break"],
        skip: &["office:annotation", "text:tracked-changes"],
        only: &[],
    };
    // Spaces ODF writes as <text:s/>.
    Ok(xml_text(&x.replace("<text:s/>", " "), &rules))
}

/// The workbook as tab-separated rows, sheet by sheet.
fn xlsx(data: &[u8]) -> Result<String> {
    let mut z = Zip::open(data)?;
    let shared: Vec<String> = z
        .get("xl/sharedStrings.xml")
        .map(|x| {
            x.split("<si>")
                .skip(1)
                .map(|si| {
                    let si = si.split("</si>").next().unwrap_or("");
                    let r = Rules {
                        lines: &[],
                        cells: &[],
                        tabs: &[],
                        breaks: &[],
                        skip: &["rPh"],
                        only: &["t"],
                    };
                    xml_text(si, &r)
                })
                .collect()
        })
        .unwrap_or_default();
    let names: Vec<String> = z
        .get("xl/workbook.xml")
        .map(|x| {
            x.split("<sheet ")
                .skip(1)
                .filter_map(|s| {
                    let v = s.split("name=\"").nth(1)?.split('"').next()?;
                    Some(unescape(v))
                })
                .collect()
        })
        .unwrap_or_default();
    let sheets = numbered(&z, "xl/worksheets/sheet");
    if sheets.is_empty() {
        return Err(anyhow!("not an Excel workbook"));
    }
    let mut out = String::new();
    for (i, name) in sheets.iter().enumerate() {
        let Some(x) = z.get(name) else { continue };
        out.push_str(&format!(
            "## {}\n",
            names
                .get(i)
                .cloned()
                .unwrap_or_else(|| format!("Sheet {}", i + 1))
        ));
        for row in x.split("<row").skip(1) {
            let row = row.split("</row>").next().unwrap_or("");
            let mut cells = Vec::new();
            for c in row.split("<c ").skip(1) {
                let (attrs, body) = c.split_once('>').unwrap_or((c, ""));
                if attrs.ends_with('/') {
                    cells.push(String::new());
                    continue;
                }
                let body = body.split("</c>").next().unwrap_or("");
                let typ = attrs
                    .split("t=\"")
                    .nth(1)
                    .and_then(|s| s.split('"').next())
                    .unwrap_or("");
                let v = body
                    .split("<v>")
                    .nth(1)
                    .and_then(|s| s.split("</v>").next())
                    .map(unescape)
                    .unwrap_or_default();
                let value = match typ {
                    "s" => v
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| shared.get(i).cloned())
                        .unwrap_or_default(),
                    "inlineStr" => body
                        .split("<t")
                        .nth(1)
                        .and_then(|s| s.split_once('>'))
                        .and_then(|(_, s)| s.split("</t>").next())
                        .map(unescape)
                        .unwrap_or_default(),
                    _ => v,
                };
                cells.push(value.replace(['\t', '\n'], " "));
            }
            while cells.last().is_some_and(String::is_empty) {
                cells.pop();
            }
            if !cells.is_empty() {
                out.push_str(&cells.join("\t"));
                out.push('\n');
            }
        }
        out.push('\n');
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_of(files: &[(&str, &str)]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, body) in files {
            w.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            w.write_all(body.as_bytes()).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    fn text(name: &str, data: &[u8]) -> String {
        match read(name, "application/octet-stream", data).unwrap() {
            Content::Text(t) => t,
            _ => panic!("no text"),
        }
    }

    #[test]
    fn word_document() {
        let doc = r#"<?xml version="1.0"?><w:document><w:body>
            <w:p><w:r><w:t>Рахунок №</w:t></w:r><w:r><w:t xml:space="preserve"> 42 &amp; ПДВ</w:t></w:r></w:p>
            <w:p><w:r><w:instrText>PAGE</w:instrText><w:t>Сума:</w:t><w:tab/><w:t>1 200 грн</w:t></w:r></w:p>
            <w:tbl><w:tr><w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
            </w:body></w:document>"#;
        let t = text("рахунок.docx", &zip_of(&[("word/document.xml", doc)]));
        assert!(t.starts_with("Рахунок № 42 & ПДВ\nСума:\t1 200 грн"), "{t}");
        assert!(!t.contains("PAGE"));
        assert!(t.contains('A') && t.contains('B'));
    }

    #[test]
    fn workbook() {
        let shared = r#"<sst><si><t>Назва</t></si><si><r><t>Ці</t></r><r><t>на</t></r></si></sst>"#;
        let book = r#"<workbook><sheets><sheet name="Прайс" sheetId="1"/></sheets></workbook>"#;
        let sheet = r#"<worksheet><sheetData>
            <row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row>
            <row r="2"><c r="A2" t="inlineStr"><is><t>Чай</t></is></c><c r="B2"><v>12.5</v></c></row>
            </sheetData></worksheet>"#;
        let t = text(
            "price.xlsx",
            &zip_of(&[
                ("xl/sharedStrings.xml", shared),
                ("xl/workbook.xml", book),
                ("xl/worksheets/sheet1.xml", sheet),
            ]),
        );
        assert_eq!(t, "## Прайс\nНазва\tЦіна\nЧай\t12.5");
    }

    #[test]
    fn slides_in_order() {
        let s = |x: &str| format!("<p:sld><a:p><a:r><a:t>{x}</a:t></a:r></a:p></p:sld>");
        let t = text(
            "deck.pptx",
            &zip_of(&[
                ("ppt/slides/slide10.xml", &s("ten")),
                ("ppt/slides/slide2.xml", &s("two")),
            ]),
        );
        assert_eq!(t, "## Slide 1\ntwo\n\n## Slide 2\nten");
    }

    #[test]
    fn text_kinds() {
        assert_eq!(text("a.csv", b"\xEF\xBB\xBFa;b\r\n1;2\r\n"), "a;b\n1;2");
        assert_eq!(text("x.txt", &[0xFF, 0xFE, b'h', 0, b'i', 0]), "hi");
        assert!(matches!(
            read("p.png", "image/png", b"..").unwrap(),
            Content::Image("image/png")
        ));
        assert!(matches!(
            read("a.bin", "application/octet-stream", b"..").unwrap(),
            Content::Opaque
        ));
        // A damaged PDF is an error, not a crash.
        assert!(read("broken.pdf", "application/pdf", b"%PDF-1.4 nonsense").is_err());
    }
}
