//! Input validation. Everything here is pure; biz adds the checks that need the database.

use tonic::Status;

use crate::pb::service::notes as pb;

pub const LINK_KINDS: [&str; 6] = ["task", "date", "project", "event", "budget", "habit"];
pub const MAX_TITLE: usize = 200;
/// Characters of markdown (MEDIUMTEXT holds far more; this keeps responses sane).
pub const MAX_BODY: usize = 200_000;
pub const MAX_TAGS: usize = 20;
pub const MAX_TAG: usize = 40;
pub const MAX_LINKS: usize = 20;

pub fn user_id_from_metadata(meta: &tonic::metadata::MetadataMap) -> Result<String, Status> {
    meta.get("x-user-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Status::unauthenticated("missing x-user-id metadata"))
}

pub fn id(field: &str, v: &str) -> Result<(), Status> {
    if v.is_empty() || v.len() > 36 {
        return Err(Status::invalid_argument(format!("{field} is required")));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub struct NoteFields {
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub pinned: bool,
    pub archived: bool,
    pub links: Vec<(String, String)>,
}

/// A tag as stored: trimmed, inner spaces collapsed, a leading '#' dropped.
pub fn normalize_tag(t: &str) -> String {
    t.trim()
        .trim_start_matches('#')
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// An untitled note takes its first non-empty line (without markdown heading marks).
pub fn title_from_body(body: &str) -> String {
    body.lines()
        .map(|l| l.trim().trim_start_matches('#').trim())
        .find(|l| !l.is_empty())
        .map(|l| l.chars().take(MAX_TITLE).collect())
        .unwrap_or_default()
}

pub fn note_input(input: Option<&pb::NoteInput>) -> Result<NoteFields, Status> {
    let n = input.ok_or_else(|| Status::invalid_argument("note is required"))?;
    if n.body.chars().count() > MAX_BODY {
        return Err(Status::invalid_argument(
            "the note is too long (200,000 characters at most)",
        ));
    }
    let mut title = n.title.trim().to_string();
    if title.is_empty() {
        title = title_from_body(&n.body);
    }
    if title.chars().count() > MAX_TITLE {
        return Err(Status::invalid_argument(
            "title must be at most 200 characters",
        ));
    }
    if title.is_empty() && n.body.trim().is_empty() {
        return Err(Status::invalid_argument("an empty note can't be saved"));
    }

    let mut tags: Vec<String> = Vec::new();
    for t in &n.tags {
        let t = normalize_tag(t);
        if t.is_empty() {
            continue;
        }
        if t.chars().count() > MAX_TAG {
            return Err(Status::invalid_argument("a tag is at most 40 characters"));
        }
        // Same tag in another case: keep the first spelling.
        if !tags.iter().any(|x| x.to_lowercase() == t.to_lowercase()) {
            tags.push(t);
        }
    }
    if tags.len() > MAX_TAGS {
        return Err(Status::invalid_argument("20 tags at most"));
    }

    let mut links: Vec<(String, String)> = Vec::new();
    for l in &n.links {
        if !LINK_KINDS.contains(&l.kind.as_str()) {
            return Err(Status::invalid_argument(format!(
                "unknown link kind {:?}",
                l.kind
            )));
        }
        id("link ref_id", l.ref_id.trim())?;
        let pair = (l.kind.clone(), l.ref_id.trim().to_string());
        if !links.contains(&pair) {
            links.push(pair);
        }
    }
    if links.len() > MAX_LINKS {
        return Err(Status::invalid_argument("20 links at most"));
    }
    Ok(NoteFields {
        title,
        body: n.body.clone(),
        tags,
        pinned: n.pinned,
        archived: n.archived,
        links,
    })
}

/// A plain excerpt of markdown: markup characters dropped, whitespace collapsed.
pub fn excerpt(body: &str, max: usize) -> String {
    let plain: String = body
        .lines()
        .map(|l| {
            l.trim()
                .trim_start_matches(['#', '>', '-', '*', '+'])
                .trim_start()
                .trim_start_matches("[ ]")
                .trim_start_matches("[x]")
                .trim()
        })
        .filter(|l| !l.is_empty() && !l.starts_with("```"))
        .collect::<Vec<_>>()
        .join(" ")
        .replace(['*', '_', '`'], "");
    let mut out: String = plain.chars().take(max).collect();
    if plain.chars().count() > max {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> pb::NoteInput {
        pb::NoteInput {
            title: "".into(),
            body: "# Họp gia đình\n\n- [ ] Đặt vé\n- **Ngân sách** Tết".into(),
            tags: vec![
                " #Gia đình ".into(),
                "gia  ĐÌNH".into(),
                "".into(),
                "Tết".into(),
            ],
            links: vec![
                pb::NoteLink {
                    kind: "task".into(),
                    ref_id: "t1".into(),
                },
                pb::NoteLink {
                    kind: "task".into(),
                    ref_id: "t1".into(),
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn normalises_notes() {
        let f = note_input(Some(&input())).unwrap();
        assert_eq!(f.title, "Họp gia đình");
        assert_eq!(f.tags, vec!["Gia đình", "Tết"]);
        assert_eq!(f.links, vec![("task".to_string(), "t1".to_string())]);
        assert_eq!(excerpt(&f.body, 200), "Họp gia đình Đặt vé Ngân sách Tết");
        assert_eq!(excerpt("abcdef", 3), "abc…");
    }

    #[test]
    fn rejects_bad_notes() {
        assert!(note_input(None).is_err());
        assert!(note_input(Some(&pb::NoteInput::default())).is_err());
        let bad_link = pb::NoteInput {
            links: vec![pb::NoteLink {
                kind: "wiki".into(),
                ref_id: "x".into(),
            }],
            ..input()
        };
        assert!(note_input(Some(&bad_link)).is_err());
        let many = pb::NoteInput {
            tags: (0..21).map(|i| format!("t{i}")).collect(),
            ..input()
        };
        assert!(note_input(Some(&many)).is_err());
        let long = pb::NoteInput {
            body: "a".repeat(MAX_BODY + 1),
            ..input()
        };
        assert!(note_input(Some(&long)).is_err());
    }
}
