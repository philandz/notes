//! All SQL of the notes service. Org data is always read with the org the caller was resolved in
//! (ADR-0001 §8).

use sqlx::{MySql, MySqlPool, Row, Transaction};

#[derive(Debug, Clone, PartialEq)]
pub struct NoteRow {
    pub id: String,
    pub org_id: String,
    pub title: String,
    /// Empty when read for a list.
    pub body: String,
    pub excerpt: String,
    pub pinned: bool,
    pub archived: bool,
    pub created_by: String,
    pub updated_by: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub version: i32,
    pub tags: Vec<String>,
    pub links: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VersionRow {
    pub version: i32,
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub created_by: String,
    pub created_at: i64,
    pub size: i32,
}

#[derive(Debug, Clone, Default)]
pub struct NoteFilter {
    pub q: String,
    pub tag: String,
    pub link: Option<(String, String)>,
    pub include_archived: bool,
    pub limit: i64,
}

/// Snapshots kept per note.
pub const MAX_VERSIONS: i64 = 50;

const COLS: &str = "id, org_id, title, pinned, archived, created_by, updated_by, created_at, \
     updated_at, version";

fn note_from_row(r: &sqlx::mysql::MySqlRow, with_body: bool) -> Result<NoteRow, sqlx::Error> {
    let body: String = if with_body {
        r.try_get("body")?
    } else {
        String::new()
    };
    let excerpt: String = r.try_get("head")?;
    Ok(NoteRow {
        id: r.try_get("id")?,
        org_id: r.try_get("org_id")?,
        title: r.try_get("title")?,
        body,
        excerpt,
        pinned: r.try_get::<bool, _>("pinned")?,
        archived: r.try_get::<bool, _>("archived")?,
        created_by: r.try_get("created_by")?,
        updated_by: r.try_get("updated_by")?,
        created_at: r.try_get("created_at")?,
        updated_at: r.try_get("updated_at")?,
        version: r.try_get("version")?,
        tags: Vec::new(),
        links: Vec::new(),
    })
}

fn split_tags(s: &str) -> Vec<String> {
    s.split('\n')
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

/// `%` and `_` typed by the user match themselves.
fn like_pattern(q: &str) -> String {
    let escaped = q
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
}

#[derive(Clone)]
pub struct NotesRepository {
    pool: MySqlPool,
}

impl NotesRepository {
    /// Connects and applies migrations (`./migrations`).
    pub async fn new(database_url: &str) -> anyhow::Result<Self> {
        let pool = MySqlPool::connect(database_url).await?;
        philand_storage::migrate::run_idempotent(&pool, "./migrations").await?;
        Ok(Self { pool })
    }

    pub fn from_pool(pool: MySqlPool) -> Self {
        Self { pool }
    }

    pub fn pool(&self) -> &MySqlPool {
        &self.pool
    }

    async fn attach(&self, notes: &mut [NoteRow]) -> Result<(), sqlx::Error> {
        if notes.is_empty() {
            return Ok(());
        }
        let marks = vec!["?"; notes.len()].join(", ");
        let tag_sql =
            format!("SELECT note_id, tag FROM notes_tags WHERE note_id IN ({marks}) ORDER BY tag");
        let link_sql =
            format!("SELECT note_id, kind, ref_id FROM notes_links WHERE note_id IN ({marks}) ORDER BY kind, ref_id");
        let ids: Vec<String> = notes.iter().map(|n| n.id.clone()).collect();
        let mut tq = sqlx::query(&tag_sql);
        let mut lq = sqlx::query(&link_sql);
        for id in &ids {
            tq = tq.bind(id);
            lq = lq.bind(id);
        }
        for r in tq.fetch_all(&self.pool).await? {
            let id: String = r.try_get("note_id")?;
            if let Some(n) = notes.iter_mut().find(|n| n.id == id) {
                n.tags.push(r.try_get("tag")?);
            }
        }
        for r in lq.fetch_all(&self.pool).await? {
            let id: String = r.try_get("note_id")?;
            if let Some(n) = notes.iter_mut().find(|n| n.id == id) {
                n.links.push((r.try_get("kind")?, r.try_get("ref_id")?));
            }
        }
        Ok(())
    }

    /// A live note with its body, tags and links.
    pub async fn get(&self, id: &str) -> Result<Option<NoteRow>, sqlx::Error> {
        let row = sqlx::query(&format!(
            "SELECT {COLS}, body, LEFT(body, 600) AS head FROM notes_notes WHERE id = ? AND deleted_at IS NULL"
        ))
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else { return Ok(None) };
        let mut notes = vec![note_from_row(&row, true)?];
        self.attach(&mut notes).await?;
        Ok(notes.pop())
    }

    /// Notes of an org without their bodies (`excerpt` holds the start), pinned first, newest first.
    pub async fn list(&self, org_id: &str, f: &NoteFilter) -> Result<Vec<NoteRow>, sqlx::Error> {
        let mut sql = format!(
            "SELECT {COLS}, LEFT(body, 600) AS head FROM notes_notes n WHERE org_id = ? AND deleted_at IS NULL"
        );
        if !f.include_archived {
            sql.push_str(" AND archived = 0");
        }
        let words: Vec<&str> = f.q.split_whitespace().take(8).collect();
        for _ in &words {
            sql.push_str(" AND (title LIKE ? OR body LIKE ?)");
        }
        if !f.tag.is_empty() {
            sql.push_str(
                " AND EXISTS (SELECT 1 FROM notes_tags t WHERE t.note_id = n.id AND t.tag = ?)",
            );
        }
        if f.link.is_some() {
            sql.push_str(
                " AND EXISTS (SELECT 1 FROM notes_links l WHERE l.note_id = n.id AND l.kind = ? AND l.ref_id = ?)",
            );
        }
        sql.push_str(" ORDER BY pinned DESC, updated_at DESC LIMIT ?");
        let mut q = sqlx::query(&sql).bind(org_id);
        for w in &words {
            let p = like_pattern(w);
            q = q.bind(p.clone()).bind(p);
        }
        if !f.tag.is_empty() {
            q = q.bind(&f.tag);
        }
        if let Some((kind, id)) = &f.link {
            q = q.bind(kind).bind(id);
        }
        let mut notes = q
            .bind(f.limit)
            .fetch_all(&self.pool)
            .await?
            .iter()
            .map(|r| note_from_row(r, false))
            .collect::<Result<Vec<_>, _>>()?;
        self.attach(&mut notes).await?;
        Ok(notes)
    }

    /// Brings the note's tags and links to `n`'s. Deletes only the rows that went, by their full
    /// key: a `DELETE … WHERE note_id = ?` that matches nothing takes a gap lock, and two notes
    /// saved at once then deadlock on their inserts (seen on MySQL 8). The caller holds the
    /// note's row lock (save) or created the note in this transaction (insert).
    async fn replace_tags_links(
        tx: &mut Transaction<'_, MySql>,
        n: &NoteRow,
    ) -> Result<(), sqlx::Error> {
        let old_tags: Vec<String> =
            sqlx::query_scalar("SELECT tag FROM notes_tags WHERE note_id = ?")
                .bind(&n.id)
                .fetch_all(&mut **tx)
                .await?;
        for t in old_tags.iter().filter(|t| !n.tags.contains(t)) {
            sqlx::query("DELETE FROM notes_tags WHERE note_id = ? AND tag = ?")
                .bind(&n.id)
                .bind(t)
                .execute(&mut **tx)
                .await?;
        }
        for t in n.tags.iter().filter(|t| !old_tags.contains(t)) {
            // IGNORE: two spellings the collation sees as one tag.
            sqlx::query("INSERT IGNORE INTO notes_tags (note_id, org_id, tag) VALUES (?, ?, ?)")
                .bind(&n.id)
                .bind(&n.org_id)
                .bind(t)
                .execute(&mut **tx)
                .await?;
        }

        let old_links: Vec<(String, String)> =
            sqlx::query_as("SELECT kind, ref_id FROM notes_links WHERE note_id = ?")
                .bind(&n.id)
                .fetch_all(&mut **tx)
                .await?;
        for (kind, ref_id) in old_links.iter().filter(|l| !n.links.contains(l)) {
            sqlx::query("DELETE FROM notes_links WHERE note_id = ? AND kind = ? AND ref_id = ?")
                .bind(&n.id)
                .bind(kind)
                .bind(ref_id)
                .execute(&mut **tx)
                .await?;
        }
        for (kind, ref_id) in n.links.iter().filter(|l| !old_links.contains(l)) {
            sqlx::query("INSERT IGNORE INTO notes_links (note_id, org_id, kind, ref_id) VALUES (?, ?, ?, ?)")
                .bind(&n.id)
                .bind(&n.org_id)
                .bind(kind)
                .bind(ref_id)
                .execute(&mut **tx)
                .await?;
        }
        Ok(())
    }

    pub async fn insert(&self, n: &NoteRow) -> Result<(), sqlx::Error> {
        retry_deadlock(|| self.insert_once(n)).await
    }

    async fn insert_once(&self, n: &NoteRow) -> Result<(), sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "INSERT INTO notes_notes (id, org_id, title, body, pinned, archived, created_by, updated_by, \
             created_at, updated_at, version) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1)",
        )
        .bind(&n.id)
        .bind(&n.org_id)
        .bind(&n.title)
        .bind(&n.body)
        .bind(n.pinned)
        .bind(n.archived)
        .bind(&n.created_by)
        .bind(&n.updated_by)
        .bind(n.created_at)
        .bind(n.updated_at)
        .execute(&mut *tx)
        .await?;
        Self::replace_tags_links(&mut tx, n).await?;
        tx.commit().await
    }

    /// Saves `next` over `prev` when the note is still at `prev.version`; keeps `prev` as a
    /// version when `snapshot`. Returns false when someone saved in between.
    pub async fn save(
        &self,
        prev: &NoteRow,
        next: &NoteRow,
        snapshot: bool,
    ) -> Result<bool, sqlx::Error> {
        retry_deadlock(|| self.save_once(prev, next, snapshot)).await
    }

    async fn save_once(
        &self,
        prev: &NoteRow,
        next: &NoteRow,
        snapshot: bool,
    ) -> Result<bool, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let res = sqlx::query(
            "UPDATE notes_notes SET title = ?, body = ?, pinned = ?, archived = ?, updated_by = ?, \
             updated_at = ?, version = version + 1 WHERE id = ? AND version = ? AND deleted_at IS NULL",
        )
        .bind(&next.title)
        .bind(&next.body)
        .bind(next.pinned)
        .bind(next.archived)
        .bind(&next.updated_by)
        .bind(next.updated_at)
        .bind(&prev.id)
        .bind(prev.version)
        .execute(&mut *tx)
        .await?;
        if res.rows_affected() != 1 {
            tx.rollback().await?;
            return Ok(false);
        }
        Self::replace_tags_links(&mut tx, next).await?;
        if snapshot {
            sqlx::query(
                "INSERT INTO notes_versions (note_id, version, title, body, tags, created_by, created_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?) ON DUPLICATE KEY UPDATE title = VALUES(title)",
            )
            .bind(&prev.id)
            .bind(prev.version)
            .bind(&prev.title)
            .bind(&prev.body)
            .bind(prev.tags.join("\n"))
            .bind(&prev.updated_by)
            .bind(prev.updated_at)
            .execute(&mut *tx)
            .await?;
            // Keep the newest MAX_VERSIONS.
            let cut: Option<i32> = sqlx::query_scalar(
                "SELECT version FROM notes_versions WHERE note_id = ? ORDER BY version DESC LIMIT 1 OFFSET ?",
            )
            .bind(&prev.id)
            .bind(MAX_VERSIONS)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(cut) = cut {
                sqlx::query("DELETE FROM notes_versions WHERE note_id = ? AND version <= ?")
                    .bind(&prev.id)
                    .bind(cut)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
        Ok(true)
    }

    /// When the newest kept version was made, if any.
    pub async fn last_version_at(&self, note_id: &str) -> Result<Option<i64>, sqlx::Error> {
        sqlx::query_scalar("SELECT MAX(created_at) FROM notes_versions WHERE note_id = ?")
            .bind(note_id)
            .fetch_one(&self.pool)
            .await
    }

    pub async fn versions(&self, note_id: &str) -> Result<Vec<VersionRow>, sqlx::Error> {
        sqlx::query(
            "SELECT version, title, tags, created_by, created_at, CHAR_LENGTH(body) AS size \
             FROM notes_versions WHERE note_id = ? ORDER BY version DESC",
        )
        .bind(note_id)
        .fetch_all(&self.pool)
        .await?
        .iter()
        .map(|r| {
            Ok(VersionRow {
                version: r.try_get("version")?,
                title: r.try_get("title")?,
                body: String::new(),
                tags: split_tags(&r.try_get::<String, _>("tags")?),
                created_by: r.try_get("created_by")?,
                created_at: r.try_get("created_at")?,
                size: r.try_get::<i64, _>("size")? as i32,
            })
        })
        .collect()
    }

    pub async fn version(
        &self,
        note_id: &str,
        version: i32,
    ) -> Result<Option<VersionRow>, sqlx::Error> {
        sqlx::query(
            "SELECT version, title, body, tags, created_by, created_at FROM notes_versions \
             WHERE note_id = ? AND version = ?",
        )
        .bind(note_id)
        .bind(version)
        .fetch_optional(&self.pool)
        .await?
        .map(|r| {
            let body: String = r.try_get("body")?;
            Ok(VersionRow {
                version: r.try_get("version")?,
                title: r.try_get("title")?,
                size: body.chars().count() as i32,
                body,
                tags: split_tags(&r.try_get::<String, _>("tags")?),
                created_by: r.try_get("created_by")?,
                created_at: r.try_get("created_at")?,
            })
        })
        .transpose()
    }

    pub async fn delete(&self, org_id: &str, id: &str, now: i64) -> Result<bool, sqlx::Error> {
        let res = sqlx::query("UPDATE notes_notes SET deleted_at = ? WHERE id = ? AND org_id = ? AND deleted_at IS NULL")
            .bind(now)
            .bind(id)
            .bind(org_id)
            .execute(&self.pool)
            .await?;
        Ok(res.rows_affected() == 1)
    }

    pub async fn tags(&self, org_id: &str) -> Result<Vec<(String, i64)>, sqlx::Error> {
        sqlx::query(
            "SELECT t.tag, COUNT(*) AS n FROM notes_tags t JOIN notes_notes n ON n.id = t.note_id \
             WHERE t.org_id = ? AND n.deleted_at IS NULL GROUP BY t.tag ORDER BY n DESC, t.tag LIMIT 200",
        )
        .bind(org_id)
        .fetch_all(&self.pool)
        .await?
        .iter()
        .map(|r| Ok((r.try_get("tag")?, r.try_get("n")?)))
        .collect()
    }
}

/// MySQL error 1213 (SQLSTATE 40001): InnoDB rolled the transaction back to break a deadlock.
fn is_deadlock(e: &sqlx::Error) -> bool {
    matches!(e, sqlx::Error::Database(d) if d.code().as_deref() == Some("40001"))
}

/// Runs a whole transaction again when InnoDB chose it as a deadlock victim (it was rolled back,
/// so running it again is safe), as MySQL advises; up to three more times.
async fn retry_deadlock<T, F, Fut>(mut run: F) -> Result<T, sqlx::Error>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, sqlx::Error>>,
{
    let mut tries = 0u64;
    loop {
        match run().await {
            Err(e) if tries < 3 && is_deadlock(&e) => {
                tries += 1;
                tracing::warn!("notes: deadlock, running the transaction again ({tries}/3)");
                tokio::time::sleep(std::time::Duration::from_millis(15 * tries)).await;
            }
            other => return other,
        }
    }
}
