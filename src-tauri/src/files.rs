//! The files attached to letters, for the information panel and the AI: from
//! the cached body when there is one, else from the server's BODYSTRUCTURE,
//! which names the parts without downloading them.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use async_imap::imap_proto::{
    BodyContentCommon, BodyContentSinglePart, BodyParams, BodyStructure, ContentEncoding,
};
use serde::Serialize;
use tauri::State;

use crate::{imap_op, AppState};

/// A file as the server describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub name: String,
    pub mime: String,
    pub size: usize,
}

/// A file of a letter. `index` is its place among the letter's attachments
/// when the letter has been read; otherwise it is found by name on opening.
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FileRef {
    pub message_id: i64,
    pub index: Option<usize>,
    pub name: String,
    pub mime: String,
    pub size: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Files {
    pub files: Vec<FileRef>,
    /// Letters with files that could not be asked about now (no connection).
    pub missing: usize,
}

/// What the server said, while the app runs: letters' files do not change.
fn known() -> &'static Mutex<HashMap<i64, Vec<Part>>> {
    static K: OnceLock<Mutex<HashMap<i64, Vec<Part>>>> = OnceLock::new();
    K.get_or_init(Default::default)
}

/// Most letters asked about at once.
const MAX: usize = 300;

#[tauri::command]
pub async fn message_files(state: State<'_, AppState>, ids: Vec<i64>) -> Result<Files, String> {
    files_of(&state, &ids).await.map_err(|e| format!("{e:#}"))
}

pub async fn files_of(st: &AppState, ids: &[i64]) -> anyhow::Result<Files> {
    let mut by_id: HashMap<i64, Vec<FileRef>> = HashMap::new();
    // (account, folder) → (uid, message id) still to ask the server about.
    let mut ask: HashMap<(String, String), Vec<(u32, i64)>> = HashMap::new();
    for &id in ids.iter().take(MAX) {
        let Some(s) = st.db.summary(id)? else {
            continue;
        };
        if let Some(body) = st.db.body(id)? {
            let list = body
                .attachments
                .iter()
                .map(|a| FileRef {
                    message_id: id,
                    index: Some(a.index),
                    name: a.filename.clone(),
                    mime: a.content_type.clone(),
                    size: a.size,
                })
                .collect();
            by_id.insert(id, list);
        } else if let Some(parts) = known().lock().unwrap().get(&id) {
            by_id.insert(id, refs(id, parts));
        } else if s.has_attachments {
            ask.entry((s.account_id.clone(), s.folder.clone()))
                .or_default()
                .push((s.uid, id));
        }
    }
    let mut missing = 0;
    for ((account_id, folder), list) in ask {
        let got = async {
            let account = st.store.account(&account_id)?;
            let conns = st.pool.get(&account_id, &account.imap, st.auth(&account)?);
            let mut conn = conns.fg.lock().await;
            let uids: Vec<u32> = list.iter().map(|(u, _)| *u).collect();
            let r: anyhow::Result<Vec<(u32, Vec<Part>)>> = imap_op!(
                conn,
                conn.fetch_files(&folder, &crate::imap::uid_set(&uids))
            );
            r
        }
        .await;
        match got {
            Ok(found) => {
                let mut k = known().lock().unwrap();
                for (uid, parts) in found {
                    if let Some((_, id)) = list.iter().find(|(u, _)| *u == uid) {
                        by_id.insert(*id, refs(*id, &parts));
                        k.insert(*id, parts);
                    }
                }
            }
            Err(e) => {
                log::info!("files of {} letters in {folder}: {e:#}", list.len());
                missing += list.len();
            }
        }
    }
    let files = ids
        .iter()
        .filter_map(|id| by_id.remove(id))
        .flatten()
        .collect();
    Ok(Files { files, missing })
}

fn refs(id: i64, parts: &[Part]) -> Vec<FileRef> {
    parts
        .iter()
        .map(|p| FileRef {
            message_id: id,
            index: None,
            name: p.name.clone(),
            mime: p.mime.clone(),
            size: p.size,
        })
        .collect()
}

/// The files in a message's structure, in order: parts with a file name or
/// marked as attachments, without the pictures shown inside the letter and
/// without the parts PGP adds.
pub fn parts(b: &BodyStructure) -> Vec<Part> {
    let mut out = Vec::new();
    walk(b, false, &mut out);
    out
}

fn walk(b: &BodyStructure, related: bool, out: &mut Vec<Part>) {
    match b {
        BodyStructure::Multipart { common, bodies, .. } => {
            let related = common.ty.subtype.eq_ignore_ascii_case("related");
            for x in bodies {
                walk(x, related, out);
            }
        }
        BodyStructure::Basic { common, other, .. } | BodyStructure::Text { common, other, .. } => {
            leaf(common, other, related, out)
        }
        // A letter sent on as a file: one file, not opened up.
        BodyStructure::Message {
            common,
            other,
            envelope,
            ..
        } => {
            let name = file_name(common).unwrap_or_else(|| {
                let subject = envelope
                    .subject
                    .as_deref()
                    .map(|s| decode_words(&String::from_utf8_lossy(s)))
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "message".into());
                format!("{subject}.eml")
            });
            out.push(Part {
                name,
                mime: "message/rfc822".into(),
                size: size_of(other),
            });
        }
    }
}

fn leaf(
    common: &BodyContentCommon,
    other: &BodyContentSinglePart,
    related: bool,
    out: &mut Vec<Part>,
) {
    let mime = format!("{}/{}", common.ty.ty, common.ty.subtype).to_ascii_lowercase();
    if matches!(
        mime.as_str(),
        "application/pgp-signature" | "application/pgp-encrypted"
    ) {
        return;
    }
    let attachment = common
        .disposition
        .as_ref()
        .is_some_and(|d| d.ty.eq_ignore_ascii_case("attachment"));
    let name = file_name(common);
    // The letter's own text, and pictures it shows inside itself.
    if name.is_none() && !attachment || !attachment && related && other.id.is_some() {
        return;
    }
    let name = name.unwrap_or_else(|| format!("attachment-{}", out.len() + 1));
    out.push(Part {
        name,
        mime,
        size: size_of(other),
    });
}

/// Base64 takes a third more room than the file.
fn size_of(p: &BodyContentSinglePart) -> usize {
    let n = p.octets as usize;
    if matches!(p.transfer_encoding, ContentEncoding::Base64) {
        n / 4 * 3
    } else {
        n
    }
}

/// The part's file name, decoded as a mail program would: the server passes
/// the parameters on as written, so RFC 2231 (`filename*=utf-8''…`, split in
/// `filename*0*`, `filename*1*`…) and RFC 2047 words are rebuilt into a header
/// for mail-parser to read.
fn file_name(common: &BodyContentCommon) -> Option<String> {
    let mut head = format!("Content-Type: {}/{}", common.ty.ty, common.ty.subtype);
    push_params(&mut head, &common.ty.params);
    if let Some(d) = &common.disposition {
        head.push_str(&format!("\r\nContent-Disposition: {}", d.ty));
        push_params(&mut head, &d.params);
    }
    head.push_str("\r\n\r\n");
    let msg = mail_parser::MessageParser::default().parse(head.as_bytes())?;
    msg.attachment_name()
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
}

fn push_params(head: &mut String, params: &BodyParams) {
    for (k, v) in params.iter().flatten() {
        // Extended values are written bare: quoting them would hide the charset.
        if k.ends_with('*') {
            head.push_str(&format!(";\r\n {k}={v}"));
        } else {
            let v = v.replace('\\', "\\\\").replace('"', "\\\"");
            head.push_str(&format!(";\r\n {k}=\"{v}\""));
        }
    }
}

/// `=?charset?B|Q?…?=` words, as a mail header would have them.
fn decode_words(v: &str) -> String {
    if !v.contains("=?") {
        return v.to_string();
    }
    let raw = format!("Subject: {v}\r\n\r\n");
    mail_parser::MessageParser::default()
        .parse(raw.as_bytes())
        .and_then(|m| m.subject().map(str::to_string))
        .unwrap_or_else(|| v.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_imap::imap_proto::{ContentDisposition, ContentType};
    use std::borrow::Cow;

    fn leaf_part(
        ty: &'static str,
        sub: &'static str,
        params: &[(&'static str, &'static str)],
        disp: Option<(&'static str, &[(&'static str, &'static str)])>,
        id: Option<&'static str>,
        octets: u32,
    ) -> BodyStructure<'static> {
        let p = |l: &[(&'static str, &'static str)]| {
            (!l.is_empty()).then(|| {
                l.iter()
                    .map(|(k, v)| (Cow::Borrowed(*k), Cow::Borrowed(*v)))
                    .collect()
            })
        };
        BodyStructure::Basic {
            common: BodyContentCommon {
                ty: ContentType {
                    ty: Cow::Borrowed(ty),
                    subtype: Cow::Borrowed(sub),
                    params: p(params),
                },
                disposition: disp.map(|(t, ps)| ContentDisposition {
                    ty: Cow::Borrowed(t),
                    params: p(ps),
                }),
                language: None,
                location: None,
            },
            other: BodyContentSinglePart {
                id: id.map(Cow::Borrowed),
                md5: None,
                description: None,
                transfer_encoding: ContentEncoding::Base64,
                octets,
            },
            extension: None,
        }
    }

    fn multi(sub: &'static str, bodies: Vec<BodyStructure<'static>>) -> BodyStructure<'static> {
        BodyStructure::Multipart {
            common: BodyContentCommon {
                ty: ContentType {
                    ty: Cow::Borrowed("multipart"),
                    subtype: Cow::Borrowed(sub),
                    params: None,
                },
                disposition: None,
                language: None,
                location: None,
            },
            bodies,
            extension: None,
        }
    }

    #[test]
    fn files_in_a_structure() {
        let b = multi(
            "mixed",
            vec![
                multi(
                    "related",
                    vec![
                        leaf_part("text", "html", &[("charset", "utf-8")], None, None, 900),
                        // A picture inside the letter: not a file of it.
                        leaf_part(
                            "image",
                            "png",
                            &[("name", "logo.png")],
                            Some(("inline", &[])),
                            Some("<logo>"),
                            400,
                        ),
                    ],
                ),
                leaf_part(
                    "application",
                    "pdf",
                    &[],
                    Some((
                        "attachment",
                        &[(
                            "filename*",
                            "utf-8''%D0%A0%D0%B0%D1%85%D1%83%D0%BD%D0%BE%D0%BA.pdf",
                        )],
                    )),
                    None,
                    4000,
                ),
                leaf_part(
                    "application",
                    "vnd.openxmlformats-officedocument.wordprocessingml.document",
                    &[("name", "=?UTF-8?B?0JTQvtCz0L7QstGW0YAuZG9jeA==?=")],
                    None,
                    None,
                    800,
                ),
                leaf_part(
                    "application",
                    "pgp-signature",
                    &[("name", "signature.asc")],
                    None,
                    None,
                    100,
                ),
                leaf_part(
                    "text",
                    "plain",
                    &[],
                    Some((
                        "attachment",
                        &[
                            ("filename*0*", "utf-8''long%20"),
                            ("filename*1", "name.txt"),
                        ],
                    )),
                    None,
                    40,
                ),
            ],
        );
        let got: Vec<_> = parts(&b).into_iter().map(|p| (p.name, p.size)).collect();
        assert_eq!(
            got,
            [
                ("Рахунок.pdf".to_string(), 3000),
                ("Договір.docx".to_string(), 600),
                ("long name.txt".to_string(), 30),
            ]
        );
    }
}
