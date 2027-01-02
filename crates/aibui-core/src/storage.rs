//! XDG-Pfade und lokale SQLite-Persistenz (`rusqlite` mit `bundled`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use jiff::{SignedDuration, Timestamp};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::CoreError;
use crate::file_cache::CachedFile;
use crate::legacy_import::read_legacy_batch_jobs;
use crate::provider::{ExecutionMode, Provider};
use crate::records::{JobEntry, JobRow, JobStatus, RowFile, TokenUsage};

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS schema_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS jobs (
    name TEXT PRIMARY KEY,
    provider TEXT NOT NULL,
    mode TEXT NOT NULL,
    label TEXT NOT NULL,
    model TEXT NOT NULL,
    files_json TEXT NOT NULL,
    file_paths_json TEXT,
    prompts_json TEXT NOT NULL,
    system_prompt TEXT NOT NULL,
    think TEXT NOT NULL,
    max_out INTEGER NOT NULL,
    cache_enabled INTEGER,
    code_enabled INTEGER,
    interactions_json TEXT,
    description TEXT,
    created TEXT NOT NULL,
    status TEXT NOT NULL,
    provider_state TEXT,
    api_model TEXT,
    container_id TEXT,
    error_json TEXT
);

CREATE TABLE IF NOT EXISTS job_rows (
    job_name TEXT NOT NULL,
    row_key TEXT NOT NULL,
    prompt TEXT NOT NULL,
    text TEXT NOT NULL,
    thinking TEXT,
    model TEXT NOT NULL,
    finish TEXT NOT NULL,
    in_tokens INTEGER NOT NULL,
    cached_tokens INTEGER NOT NULL,
    think_tokens INTEGER NOT NULL,
    out_tokens INTEGER NOT NULL,
    tool_tokens INTEGER NOT NULL,
    usage_json TEXT NOT NULL,
    error_json TEXT,
    secs INTEGER,
    replay_steps_json TEXT,
    PRIMARY KEY (job_name, row_key),
    FOREIGN KEY (job_name) REFERENCES jobs(name) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS row_files (
    job_name TEXT NOT NULL,
    row_key TEXT NOT NULL,
    file_id TEXT NOT NULL,
    name TEXT,
    path TEXT,
    size INTEGER,
    error TEXT,
    PRIMARY KEY (job_name, row_key, file_id),
    FOREIGN KEY (job_name, row_key) REFERENCES job_rows(job_name, row_key) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS file_upload_cache (
    provider TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    remote_file_id TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    original_name TEXT NOT NULL,
    created_at TEXT NOT NULL,
    expires_at TEXT,
    PRIMARY KEY (provider, sha256)
);

CREATE INDEX IF NOT EXISTS idx_file_upload_cache_expires
    ON file_upload_cache (expires_at);
"#;

/// Aufgelöste Konfigurations- und Datenpfade (XDG-konform auf Ubuntu).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub prices_file: PathBuf,
    pub credentials_file: PathBuf,
    pub db_file: PathBuf,
    pub artifacts_dir: PathBuf,
    pub drive_imports_dir: PathBuf,
    pub logs_dir: PathBuf,
}

impl AppPaths {
    /// Ermittelt die Anwendungspfade.
    ///
    /// Ist `AI_BATCH_RUSTY_UI_HOME` gesetzt, liegen `conf/` und `data/` darunter
    /// (analog `AI_BATCH_UI_HOME`); andernfalls gelten die XDG-Verzeichnisse.
    pub fn resolve() -> Result<Self, CoreError> {
        if let Ok(home) = std::env::var("AI_BATCH_RUSTY_UI_HOME")
            && !home.trim().is_empty()
        {
            let base = PathBuf::from(home.trim());
            let config_dir = base.join("conf");
            let data_dir = base.join("data");
            return Ok(Self::from_dirs(config_dir, data_dir));
        }

        let dirs =
            ProjectDirs::from("de", "longliveenduro", "ai-batch-rusty-ui").ok_or_else(|| {
                CoreError::Storage("XDG-Verzeichnisse konnten nicht ermittelt werden.".to_string())
            })?;

        Ok(Self::from_dirs(
            dirs.config_dir().to_path_buf(),
            dirs.data_dir().to_path_buf(),
        ))
    }

    pub fn from_dirs(config_dir: PathBuf, data_dir: PathBuf) -> Self {
        let prices_file = config_dir.join("prices.toml");
        let credentials_file = config_dir.join("credentials.json");
        let db_file = data_dir.join("ai-batch-rusty-ui.sqlite");
        let artifacts_dir = data_dir.join("artifacts");
        let drive_imports_dir = data_dir.join("drive-imports");
        let logs_dir = data_dir.join("logs");
        Self {
            config_dir,
            data_dir,
            prices_file,
            credentials_file,
            db_file,
            artifacts_dir,
            drive_imports_dir,
            logs_dir,
        }
    }

    pub fn ensure_dirs(&self) -> Result<(), CoreError> {
        std::fs::create_dir_all(&self.config_dir)?;
        std::fs::create_dir_all(&self.data_dir)?;
        std::fs::create_dir_all(&self.artifacts_dir)?;
        std::fs::create_dir_all(&self.drive_imports_dir)?;
        std::fs::create_dir_all(&self.logs_dir)?;
        Ok(())
    }
}

/// Ergebnis eines `batch_jobs.json`-Imports.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportReport {
    pub imported: usize,
    pub updated: usize,
    pub total: usize,
}

/// SQLite-gestützter Verlaufsspeicher.
pub struct JobStore {
    conn: Connection,
}

impl JobStore {
    pub fn open(path: &Path) -> Result<Self, CoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self, CoreError> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self, CoreError> {
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        conn.execute_batch(SCHEMA_SQL)?;
        migrate_columns(&conn)?;
        conn.execute(
            "INSERT OR REPLACE INTO schema_meta (key, value) VALUES ('schema_version', '6')",
            [],
        )?;
        Ok(Self { conn })
    }

    /// Speichert oder aktualisiert einen Job samt Ergebniszeilen und Artefakt-Metadaten.
    pub fn upsert_job(&mut self, job: &JobEntry) -> Result<bool, CoreError> {
        let existed: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM jobs WHERE name = ?1)",
            params![&job.name],
            |row| row.get(0),
        )?;

        let tx = self.conn.transaction()?;
        write_job(&tx, job)?;
        tx.commit()?;
        Ok(existed)
    }

    /// Ersetzt einen bestehenden Job (z. B. lokalen Start-Platzhalter) atomar durch einen neuen.
    pub fn replace_job(&mut self, old_name: &str, job: &JobEntry) -> Result<(), CoreError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM jobs WHERE name = ?1", params![old_name])?;
        write_job(&tx, job)?;
        tx.commit()?;
        Ok(())
    }

    /// Liefert alle gespeicherten Jobs mit einem bestimmten normalisierten Status.
    pub fn jobs_with_status(&self, status: JobStatus) -> Result<Vec<JobEntry>, CoreError> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT name, provider, mode, label, model, files_json, file_paths_json, prompts_json,
                   system_prompt, think, max_out, cache_enabled, code_enabled,
                   interactions_json, description, created, status, provider_state,
                   api_model, error_json, container_id
            FROM jobs
            WHERE status = ?1
            ORDER BY created DESC, name DESC
            "#,
        )?;
        let mut jobs = Vec::new();
        let rows = stmt.query_map(params![status.as_str()], read_job_header)?;
        for job_res in rows {
            let mut job = job_res?;
            job.rows = self.load_rows(&job.name)?;
            jobs.push(job);
        }
        Ok(jobs)
    }

    /// Listet gespeicherte Jobs (neueste zuerst), optional gefiltert nach Suchbegriff.
    pub fn list_jobs(&self, search: Option<&str>) -> Result<Vec<JobEntry>, CoreError> {
        let query = search.unwrap_or_default().trim();
        let mut stmt = self.conn.prepare(
            r#"
            SELECT name, provider, mode, label, model, files_json, file_paths_json, prompts_json,
                   system_prompt, think, max_out, cache_enabled, code_enabled,
                   interactions_json, description, created, status, provider_state,
                   api_model, error_json, container_id
            FROM jobs
            ORDER BY created DESC, name DESC
            "#,
        )?;

        let mut jobs = Vec::new();
        let rows = stmt.query_map([], read_job_header)?;
        for job_res in rows {
            let mut job = job_res?;
            if !query.is_empty() && !job_matches_query(&job, query) {
                continue;
            }
            job.rows = self.load_rows(&job.name)?;
            jobs.push(job);
        }
        Ok(jobs)
    }

    /// Aktualisiert gezielt eine einzelne Datei-Zeile in `row_files`, ohne Job, Text oder andere Dateien zu ändern.
    pub fn update_row_file(
        &self,
        job_name: &str,
        row_key: &str,
        file: &RowFile,
    ) -> Result<bool, CoreError> {
        let updated = self.conn.execute(
            r#"
            UPDATE row_files
            SET name = ?1, path = ?2, size = ?3, error = ?4
            WHERE job_name = ?5 AND row_key = ?6 AND file_id = ?7
            "#,
            params![
                file.name, file.path, file.size, file.error, job_name, row_key, file.id
            ],
        )?;
        Ok(updated > 0)
    }

    /// Aktualisiert gezielt Titel und Beschreibung eines Jobs (ohne Zeilen/Status zu berühren).
    pub fn update_job_details(
        &self,
        name: &str,
        label: &str,
        description: Option<&str>,
    ) -> Result<bool, CoreError> {
        let updated = self.conn.execute(
            "UPDATE jobs SET label = ?1, description = ?2 WHERE name = ?3",
            params![label, description, name],
        )?;
        Ok(updated > 0)
    }

    /// Aktualisiert gezielt nur den Titel eines Jobs (Beschreibung, Zeilen und Status bleiben unverändert).
    pub fn update_job_label(&self, name: &str, label: &str) -> Result<bool, CoreError> {
        let updated = self.conn.execute(
            "UPDATE jobs SET label = ?1 WHERE name = ?2",
            params![label, name],
        )?;
        Ok(updated > 0)
    }

    pub fn get_job(&self, name: &str) -> Result<Option<JobEntry>, CoreError> {
        let mut job = self
            .conn
            .query_row(
                r#"
                SELECT name, provider, mode, label, model, files_json, file_paths_json, prompts_json,
                       system_prompt, think, max_out, cache_enabled, code_enabled,
                       interactions_json, description, created, status, provider_state,
                       api_model, error_json, container_id
                FROM jobs
                WHERE name = ?1
                "#,
                params![name],
                read_job_header,
            )
            .optional()?;
        if let Some(ref mut entry) = job {
            entry.rows = self.load_rows(&entry.name)?;
        }
        Ok(job)
    }

    pub fn delete_job(&self, name: &str) -> Result<bool, CoreError> {
        let deleted = self
            .conn
            .execute("DELETE FROM jobs WHERE name = ?1", params![name])?;
        Ok(deleted > 0)
    }

    /// Liest einen gespeicherten Datei-Upload-Cache-Eintrag (ohne TTL-Prüfung).
    pub fn get_cached_file(
        &self,
        provider: Provider,
        sha256: &str,
    ) -> Result<Option<CachedFile>, CoreError> {
        let entry = self
            .conn
            .query_row(
                r#"
                SELECT provider, sha256, remote_file_id, mime_type, original_name,
                       created_at, expires_at
                FROM file_upload_cache
                WHERE provider = ?1 AND sha256 = ?2
                "#,
                params![provider.display_name(), sha256],
                read_cached_file,
            )
            .optional()?;
        Ok(entry)
    }

    /// Liest einen Datei-Cache-Eintrag nur, wenn er zum Zeitpunkt `now` noch
    /// mindestens `min_remaining` gültig ist.
    pub fn get_valid_cached_file(
        &self,
        provider: Provider,
        sha256: &str,
        now: Timestamp,
        min_remaining: SignedDuration,
    ) -> Result<Option<CachedFile>, CoreError> {
        Ok(self
            .get_cached_file(provider, sha256)?
            .filter(|entry| entry.is_valid_at(now, min_remaining)))
    }

    /// Speichert oder überschreibt einen Datei-Upload-Cache-Eintrag.
    pub fn put_cached_file(&self, entry: &CachedFile) -> Result<(), CoreError> {
        let created_at = format_utc(entry.created_at);
        let expires_at = entry.expires_at.map(format_utc);
        self.conn.execute(
            r#"
            INSERT OR REPLACE INTO file_upload_cache (
                provider, sha256, remote_file_id, mime_type, original_name,
                created_at, expires_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            "#,
            params![
                entry.provider.display_name(),
                entry.sha256,
                entry.remote_file_id,
                entry.mime_type,
                entry.original_name,
                created_at,
                expires_at,
            ],
        )?;
        Ok(())
    }

    /// Löscht einen einzelnen Datei-Cache-Eintrag.
    pub fn delete_cached_file(&self, provider: Provider, sha256: &str) -> Result<bool, CoreError> {
        let deleted = self.conn.execute(
            "DELETE FROM file_upload_cache WHERE provider = ?1 AND sha256 = ?2",
            params![provider.display_name(), sha256],
        )?;
        Ok(deleted > 0)
    }

    /// Entfernt alle abgelaufenen Datei-Cache-Einträge (`expires_at <= now`).
    pub fn prune_expired_files(&self, now: Timestamp) -> Result<usize, CoreError> {
        let expired_keys = self.collect_expired_file_keys(now)?;
        let mut removed = 0usize;
        for (provider, sha256) in expired_keys {
            removed += self.conn.execute(
                "DELETE FROM file_upload_cache WHERE provider = ?1 AND sha256 = ?2",
                params![provider, sha256],
            )?;
        }
        Ok(removed)
    }

    fn collect_expired_file_keys(
        &self,
        now: Timestamp,
    ) -> Result<Vec<(String, String)>, CoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT provider, sha256, expires_at FROM file_upload_cache WHERE expires_at IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut expired = Vec::new();
        for row_res in rows {
            let (provider, sha256, expires_raw) = row_res?;
            if parse_utc(&expires_raw, 2).is_ok_and(|exp| exp <= now) {
                expired.push((provider, sha256));
            }
        }
        Ok(expired)
    }

    /// Importiert eine bestehende `batch_jobs.json`-Datei aus `ai-batch-ui`.
    pub fn import_legacy_json(&mut self, path: &Path) -> Result<ImportReport, CoreError> {
        let entries = read_legacy_batch_jobs(path)?;
        let mut report = ImportReport {
            total: entries.len(),
            ..ImportReport::default()
        };
        for entry in &entries {
            let existed = self.upsert_job(entry)?;
            if existed {
                report.updated += 1;
            } else {
                report.imported += 1;
            }
        }
        Ok(report)
    }

    fn load_rows(&self, job_name: &str) -> Result<Vec<JobRow>, CoreError> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT row_key, prompt, text, thinking, model, finish,
                   in_tokens, cached_tokens, think_tokens, out_tokens, tool_tokens,
                   usage_json, error_json, secs, replay_steps_json
            FROM job_rows
            WHERE job_name = ?1
            ORDER BY row_key ASC
            "#,
        )?;

        let mut rows = Vec::new();
        let mapped = stmt.query_map(params![job_name], |row| {
            let row_key: String = row.get(0)?;
            let usage_str: String = row.get(11)?;
            let error_str: Option<String> = row.get(12)?;
            let raw = serde_json::from_str(&usage_str).unwrap_or(serde_json::Value::Null);
            let error = error_str
                .as_deref()
                .and_then(|s| serde_json::from_str(s).ok());
            let replay_str: Option<String> = row.get(14)?;
            let replay_steps = replay_str
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default();
            Ok(JobRow {
                key: row_key,
                prompt: row.get(1)?,
                text: row.get(2)?,
                thinking: row.get(3)?,
                model: row.get(4)?,
                finish: row.get(5)?,
                usage: TokenUsage {
                    input: row.get(6)?,
                    cached: row.get(7)?,
                    thinking: row.get(8)?,
                    output: row.get(9)?,
                    tool: row.get(10)?,
                    raw,
                },
                error,
                secs: row.get(13)?,
                files: Vec::new(),
                replay_steps,
            })
        })?;

        for row_res in mapped {
            let mut job_row = row_res?;
            job_row.files = self.load_row_files(job_name, &job_row.key)?;
            rows.push(job_row);
        }
        crate::records::sort_rows(&mut rows);
        Ok(rows)
    }

    fn load_row_files(&self, job_name: &str, row_key: &str) -> Result<Vec<RowFile>, CoreError> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT file_id, name, path, size, error
            FROM row_files
            WHERE job_name = ?1 AND row_key = ?2
            ORDER BY file_id ASC
            "#,
        )?;
        let mapped = stmt.query_map(params![job_name, row_key], |row| {
            Ok(RowFile {
                id: row.get(0)?,
                name: row.get(1)?,
                path: row.get(2)?,
                size: row.get(3)?,
                error: row.get(4)?,
            })
        })?;
        let mut files = Vec::new();
        for f in mapped {
            files.push(f?);
        }
        Ok(files)
    }
}

fn table_has_column(conn: &Connection, table: &str, target: &str) -> Result<bool, CoreError> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let cols = stmt.query_map([], |row| row.get::<_, String>(1))?;
    for col in cols {
        if col? == target {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Spalten, die nach dem ersten Schema hinzukamen: (Tabelle, Spalte, Typ).
const ADDED_COLUMNS: &[(&str, &str, &str)] = &[
    ("jobs", "file_paths_json", "TEXT"),
    ("jobs", "container_id", "TEXT"),
    ("job_rows", "thinking", "TEXT"),
    ("job_rows", "replay_steps_json", "TEXT"),
];

fn ensure_column(
    conn: &Connection,
    table: &str,
    column: &str,
    kind: &str,
) -> Result<(), CoreError> {
    if !table_has_column(conn, table, column)? {
        conn.execute(
            &format!("ALTER TABLE {table} ADD COLUMN {column} {kind}"),
            [],
        )?;
    }
    Ok(())
}

fn migrate_columns(conn: &Connection) -> Result<(), CoreError> {
    for (table, column, kind) in ADDED_COLUMNS {
        ensure_column(conn, table, column, kind)?;
    }
    Ok(())
}

fn write_job(tx: &rusqlite::Transaction<'_>, job: &JobEntry) -> Result<(), CoreError> {
    let files_json =
        serde_json::to_string(&job.files).map_err(|e| CoreError::Storage(e.to_string()))?;
    let file_paths_json =
        serde_json::to_string(&job.file_paths).map_err(|e| CoreError::Storage(e.to_string()))?;
    let prompts_json =
        serde_json::to_string(&job.prompts).map_err(|e| CoreError::Storage(e.to_string()))?;
    let interactions_json = job
        .interactions
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|e| CoreError::Storage(e.to_string()))?;
    let error_json = job
        .error
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|e| CoreError::Storage(e.to_string()))?;

    tx.execute(
        r#"
        INSERT OR REPLACE INTO jobs (
            name, provider, mode, label, model, files_json, file_paths_json, prompts_json,
            system_prompt, think, max_out, cache_enabled, code_enabled,
            interactions_json, description, created, status, provider_state,
            api_model, error_json, container_id
        ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
            ?9, ?10, ?11, ?12, ?13,
            ?14, ?15, ?16, ?17, ?18,
            ?19, ?20, ?21
        )
        "#,
        params![
            job.name,
            job.provider.display_name(),
            job.mode.as_legacy_str(),
            job.label,
            job.model,
            files_json,
            file_paths_json,
            prompts_json,
            job.system,
            job.think,
            job.max_out,
            job.cache,
            job.code,
            interactions_json,
            job.description,
            job.created,
            job.status.as_str(),
            job.provider_state,
            job.api_model,
            error_json,
            job.container_id,
        ],
    )?;

    tx.execute(
        "DELETE FROM job_rows WHERE job_name = ?1",
        params![&job.name],
    )?;
    insert_job_rows(tx, job)?;
    Ok(())
}

fn insert_job_rows(tx: &rusqlite::Transaction<'_>, job: &JobEntry) -> Result<(), CoreError> {
    for row in &job.rows {
        let usage_json =
            serde_json::to_string(&row.usage.raw).map_err(|e| CoreError::Storage(e.to_string()))?;
        let row_error_json = row
            .error
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        let replay_json = (!row.replay_steps.is_empty())
            .then(|| serde_json::to_string(&row.replay_steps))
            .transpose()
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        tx.execute(
            r#"
            INSERT INTO job_rows (
                job_name, row_key, prompt, text, thinking, model, finish,
                in_tokens, cached_tokens, think_tokens, out_tokens, tool_tokens,
                usage_json, error_json, secs, replay_steps_json
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
            "#,
            params![
                job.name,
                row.key,
                row.prompt,
                row.text,
                row.thinking,
                row.model,
                row.finish,
                row.usage.input,
                row.usage.cached,
                row.usage.thinking,
                row.usage.output,
                row.usage.tool,
                usage_json,
                row_error_json,
                row.secs,
                replay_json,
            ],
        )?;
        insert_row_files(tx, &job.name, row)?;
    }
    Ok(())
}

fn insert_row_files(
    tx: &rusqlite::Transaction<'_>,
    job_name: &str,
    row: &JobRow,
) -> Result<(), CoreError> {
    for file in &row.files {
        tx.execute(
            r#"
            INSERT INTO row_files (job_name, row_key, file_id, name, path, size, error)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            "#,
            params![
                job_name, row.key, file.id, file.name, file.path, file.size, file.error,
            ],
        )?;
    }
    Ok(())
}

fn job_search_text(job: &JobEntry) -> String {
    let fields = [job.label.as_str(), job.name.as_str(), job.model.as_str()];
    fields
        .into_iter()
        .chain(job.description.as_deref())
        .chain(job.files.iter().map(String::as_str))
        .chain(job.prompts.values().map(String::as_str))
        .collect::<Vec<_>>()
        .join("\n")
        .to_lowercase()
}

/// Prüft, ob alle Suchwörter (Reihenfolge sowie Groß-/Kleinschreibung egal) im Job vorkommen.
pub fn job_matches_query(job: &JobEntry, query: &str) -> bool {
    let haystack = job_search_text(job);
    query
        .split_whitespace()
        .all(|word| haystack.contains(&word.to_lowercase()))
}

fn format_utc(ts: Timestamp) -> String {
    format!("{ts:.0}")
}

fn parse_utc(raw: &str, col: usize) -> rusqlite::Result<Timestamp> {
    raw.parse::<Timestamp>().map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(col, rusqlite::types::Type::Text, Box::new(err))
    })
}

fn read_cached_file(row: &rusqlite::Row<'_>) -> rusqlite::Result<CachedFile> {
    let provider_str: String = row.get(0)?;
    let provider = Provider::from_name_ci(&provider_str).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("Unbekannter Anbieter im Datei-Cache: {provider_str}"),
            )),
        )
    })?;
    let created_raw: String = row.get(5)?;
    let expires_raw: Option<String> = row.get(6)?;
    let created_at = parse_utc(&created_raw, 5)?;
    let expires_at = expires_raw
        .as_deref()
        .map(|raw| parse_utc(raw, 6))
        .transpose()?;

    Ok(CachedFile {
        provider,
        sha256: row.get(1)?,
        remote_file_id: row.get(2)?,
        mime_type: row.get(3)?,
        original_name: row.get(4)?,
        created_at,
        expires_at,
    })
}

fn read_job_header(row: &rusqlite::Row<'_>) -> rusqlite::Result<JobEntry> {
    let provider_str: String = row.get(1)?;
    let mode_str: String = row.get(2)?;
    let files_json: String = row.get(5)?;
    let file_paths_json: Option<String> = row.get(6)?;
    let prompts_json: String = row.get(7)?;
    let interactions_json: Option<String> = row.get(13)?;
    let status_str: String = row.get(16)?;
    let error_json: Option<String> = row.get(19)?;

    let provider = Provider::from_name_ci(&provider_str).unwrap_or(Provider::Gemini);
    let mode = match mode_str.as_str() {
        "background" => ExecutionMode::Background,
        "live_chat" => ExecutionMode::LiveChat,
        _ => ExecutionMode::Batch,
    };
    let files: Vec<String> = serde_json::from_str(&files_json).unwrap_or_default();
    let file_paths: Vec<String> = file_paths_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let prompts: BTreeMap<String, String> = serde_json::from_str(&prompts_json).unwrap_or_default();
    let interactions: Option<BTreeMap<String, String>> = interactions_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok());
    let error: Option<serde_json::Value> = error_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok());

    Ok(JobEntry {
        name: row.get(0)?,
        provider,
        mode,
        label: row.get(3)?,
        model: row.get(4)?,
        files,
        file_paths,
        prompts,
        system: row.get(8)?,
        think: row.get(9)?,
        max_out: row.get(10)?,
        cache: row.get(11)?,
        code: row.get(12)?,
        interactions,
        description: row.get(14)?,
        created: row.get(15)?,
        status: JobStatus::from_db_str(&status_str),
        provider_state: row.get(17)?,
        api_model: row.get(18)?,
        container_id: row.get(20)?,
        error,
        rows: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_crud_and_legacy_reimport_work() {
        let mut store = JobStore::open_in_memory().expect("In-Memory SQLite");
        let dir = tempfile::tempdir().unwrap();
        let legacy = dir.path().join("batch_jobs.json");
        std::fs::write(
            &legacy,
            r#"[
  {
    "name": "batches/demo-1",
    "provider": "Gemini",
    "mode": "batch",
    "label": "PDF Analyse",
    "model": "gemini-4-carbon",
    "pdfs": ["bericht.pdf"],
    "prompts": { "prompt-1": "Zusammenfassen" },
    "created": "2026-12-18T10:00:00",
    "state": "JOB_STATE_SUCCEEDED",
    "rows": [
      {
        "key": "prompt-1",
        "prompt": "Zusammenfassen",
        "text": "Alles erledigt",
        "model": "gemini-4-carbon",
        "finish": "STOP",
        "in": 1000,
        "cached": 0,
        "think": 100,
        "out": 200,
        "error": null,
        "files": [
          { "id": "img-1", "name": "plot.png", "path": "artifacts/demo-1/plot.png", "size": 2048 }
        ]
      }
    ]
  }
]"#,
        )
        .unwrap();

        let first = store.import_legacy_json(&legacy).unwrap();
        assert_eq!(
            first,
            ImportReport {
                imported: 1,
                updated: 0,
                total: 1
            }
        );

        let second = store.import_legacy_json(&legacy).unwrap();
        assert_eq!(
            second,
            ImportReport {
                imported: 0,
                updated: 1,
                total: 1
            }
        );

        let listed = store.list_jobs(Some("PDF")).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].rows[0].files[0].name.as_deref(), Some("plot.png"));
        assert!(
            store
                .list_jobs(Some("nichts-passendes"))
                .unwrap()
                .is_empty()
        );

        assert!(store.delete_job("batches/demo-1").unwrap());
        assert!(store.get_job("batches/demo-1").unwrap().is_none());
    }

    #[test]
    fn upgrades_schema_v1_database_without_losing_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("legacy.sqlite");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                r#"
                CREATE TABLE schema_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                INSERT INTO schema_meta (key, value) VALUES ('schema_version', '1');
                CREATE TABLE jobs (
                    name TEXT PRIMARY KEY, provider TEXT NOT NULL, mode TEXT NOT NULL,
                    label TEXT NOT NULL, model TEXT NOT NULL, files_json TEXT NOT NULL,
                    prompts_json TEXT NOT NULL, system_prompt TEXT NOT NULL, think TEXT NOT NULL,
                    max_out INTEGER NOT NULL, cache_enabled INTEGER, code_enabled INTEGER,
                    interactions_json TEXT, description TEXT, created TEXT NOT NULL,
                    status TEXT NOT NULL, provider_state TEXT, api_model TEXT, error_json TEXT
                );
                CREATE TABLE job_rows (
                    job_name TEXT NOT NULL, row_key TEXT NOT NULL, prompt TEXT NOT NULL,
                    text TEXT NOT NULL, model TEXT NOT NULL, finish TEXT NOT NULL,
                    in_tokens INTEGER NOT NULL, cached_tokens INTEGER NOT NULL,
                    think_tokens INTEGER NOT NULL, out_tokens INTEGER NOT NULL,
                    tool_tokens INTEGER NOT NULL, usage_json TEXT NOT NULL,
                    error_json TEXT, secs INTEGER, PRIMARY KEY (job_name, row_key)
                );
                CREATE TABLE row_files (
                    job_name TEXT NOT NULL, row_key TEXT NOT NULL, file_id TEXT NOT NULL,
                    name TEXT, path TEXT, size INTEGER, error TEXT,
                    PRIMARY KEY (job_name, row_key, file_id)
                );
                INSERT INTO jobs (
                    name, provider, mode, label, model, files_json, prompts_json,
                    system_prompt, think, max_out, created, status
                ) VALUES (
                    'batches/v1', 'Gemini', 'batch', 'Alt', 'gemini-4-carbon', '[]', '{}',
                    '', 'high', 32768, '2026-12-01T10:00:00', 'succeeded'
                );
                "#,
            )
            .unwrap();
        }

        let store = JobStore::open(&db_path).unwrap();
        let version: String = store
            .conn
            .query_row(
                "SELECT value FROM schema_meta WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(version, "6");
        let legacy_job = store.get_job("batches/v1").unwrap().unwrap();
        assert!(legacy_job.file_paths.is_empty());
        assert_eq!(legacy_job.container_id, None);

        let now = Timestamp::now();
        let cached = CachedFile {
            provider: Provider::Gemini,
            sha256: "abc123".to_string(),
            remote_file_id: "files/v2".to_string(),
            mime_type: "application/pdf".to_string(),
            original_name: "test.pdf".to_string(),
            created_at: now,
            expires_at: Some(now + SignedDuration::from_hours(1)),
        };
        store.put_cached_file(&cached).unwrap();
        assert!(
            store
                .get_valid_cached_file(Provider::Gemini, "abc123", now, SignedDuration::ZERO)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn upgrades_schema_v2_and_persists_file_paths_and_replace_job() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("v2.sqlite");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                r#"
                CREATE TABLE schema_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                INSERT INTO schema_meta (key, value) VALUES ('schema_version', '2');
                CREATE TABLE jobs (
                    name TEXT PRIMARY KEY, provider TEXT NOT NULL, mode TEXT NOT NULL,
                    label TEXT NOT NULL, model TEXT NOT NULL, files_json TEXT NOT NULL,
                    prompts_json TEXT NOT NULL, system_prompt TEXT NOT NULL, think TEXT NOT NULL,
                    max_out INTEGER NOT NULL, cache_enabled INTEGER, code_enabled INTEGER,
                    interactions_json TEXT, description TEXT, created TEXT NOT NULL,
                    status TEXT NOT NULL, provider_state TEXT, api_model TEXT, error_json TEXT
                );
                CREATE TABLE job_rows (
                    job_name TEXT NOT NULL, row_key TEXT NOT NULL, prompt TEXT NOT NULL,
                    text TEXT NOT NULL, model TEXT NOT NULL, finish TEXT NOT NULL,
                    in_tokens INTEGER NOT NULL, cached_tokens INTEGER NOT NULL,
                    think_tokens INTEGER NOT NULL, out_tokens INTEGER NOT NULL,
                    tool_tokens INTEGER NOT NULL, usage_json TEXT NOT NULL,
                    error_json TEXT, secs INTEGER, PRIMARY KEY (job_name, row_key)
                );
                CREATE TABLE row_files (
                    job_name TEXT NOT NULL, row_key TEXT NOT NULL, file_id TEXT NOT NULL,
                    name TEXT, path TEXT, size INTEGER, error TEXT,
                    PRIMARY KEY (job_name, row_key, file_id)
                );
                INSERT INTO jobs (
                    name, provider, mode, label, model, files_json, prompts_json,
                    system_prompt, think, max_out, created, status
                ) VALUES (
                    'batches/v2', 'Gemini', 'batch', 'V2', 'gemini-4-carbon', '["a.pdf"]', '{}',
                    '', 'high', 32768, '2026-12-10T10:00:00', 'running'
                );
                "#,
            )
            .unwrap();
        }

        let mut store = JobStore::open(&db_path).unwrap();
        let old = store.get_job("batches/v2").unwrap().unwrap();
        assert!(old.file_paths.is_empty());

        let placeholder = JobEntry {
            name: "lokal/tmp-1".to_string(),
            provider: Provider::Gemini,
            mode: ExecutionMode::Batch,
            label: "Neu".to_string(),
            model: "gemini-4-carbon".to_string(),
            files: vec!["bericht.pdf".to_string()],
            file_paths: vec!["/tmp/bericht.pdf".to_string()],
            prompts: BTreeMap::from([("prompt-1".to_string(), "Hallo".to_string())]),
            system: String::new(),
            think: "Standard".to_string(),
            max_out: 32_768,
            cache: None,
            code: Some(false),
            interactions: None,
            description: None,
            created: "2026-12-20T12:00:00".to_string(),
            status: JobStatus::Submitting,
            provider_state: None,
            api_model: None,
            container_id: None,
            error: None,
            rows: Vec::new(),
        };
        assert!(!store.upsert_job(&placeholder).unwrap());
        assert_eq!(
            store.jobs_with_status(JobStatus::Submitting).unwrap().len(),
            1
        );

        let mut started = placeholder;
        started.name = "batches/remote-1".to_string();
        started.status = JobStatus::Running;
        store.replace_job("lokal/tmp-1", &started).unwrap();

        assert!(store.get_job("lokal/tmp-1").unwrap().is_none());
        let loaded = store.get_job("batches/remote-1").unwrap().unwrap();
        assert_eq!(loaded.file_paths, vec!["/tmp/bericht.pdf"]);
        assert_eq!(
            store.jobs_with_status(JobStatus::Submitting).unwrap().len(),
            0
        );
        assert_eq!(store.jobs_with_status(JobStatus::Running).unwrap().len(), 2);
    }

    fn make_search_job(
        name: &str,
        label: &str,
        description: Option<&str>,
        files: Vec<&str>,
        prompt: &str,
        created: &str,
    ) -> JobEntry {
        JobEntry {
            name: name.to_string(),
            provider: Provider::Gemini,
            mode: ExecutionMode::Batch,
            label: label.to_string(),
            model: "gemini-4-carbon".to_string(),
            files: files.into_iter().map(str::to_string).collect(),
            file_paths: Vec::new(),
            prompts: BTreeMap::from([("prompt-1".to_string(), prompt.to_string())]),
            system: String::new(),
            think: "Standard".to_string(),
            max_out: 32_768,
            cache: None,
            code: None,
            interactions: None,
            description: description.map(str::to_string),
            created: created.to_string(),
            status: JobStatus::Succeeded,
            provider_state: None,
            api_model: None,
            container_id: None,
            error: None,
            rows: vec![JobRow {
                key: "prompt-1".to_string(),
                prompt: prompt.to_string(),
                text: "Antwort bleibt erhalten".to_string(),
                thinking: None,
                model: "gemini-4-carbon".to_string(),
                finish: "STOP".to_string(),
                usage: TokenUsage::default(),
                error: None,
                secs: None,
                files: Vec::new(),
                replay_steps: Vec::new(),
            }],
        }
    }

    fn seed_search_store() -> JobStore {
        let mut store = JobStore::open_in_memory().unwrap();
        let jobs = [
            make_search_job(
                "batches/aaa111",
                "Zusammenfassung Kapitel 3",
                Some("Für Frau Müller"),
                vec!["Lehrbuch.pdf"],
                "Fasse zusammen",
                "2026-11-03T10:00:00",
            ),
            make_search_job(
                "batches/bbb222",
                "gemini-20261102-1200",
                None,
                Vec::new(),
                "Übersetze den Text ins Englische",
                "2026-11-02T12:00:00",
            ),
            make_search_job(
                "batches/ccc333",
                "Tabellen prüfen",
                None,
                vec!["Zahlen.pdf", "Anhang.pdf"],
                "Prüfe die Tabellen",
                "2026-11-01T09:00:00",
            ),
        ];
        for job in &jobs {
            store.upsert_job(job).unwrap();
        }
        store
    }

    #[test]
    fn searches_multiword_across_fields_and_legacy_entries() {
        let store = seed_search_store();
        let labels = |q: Option<&str>| -> Vec<String> {
            store
                .list_jobs(q)
                .unwrap()
                .into_iter()
                .map(|j| j.label)
                .collect()
        };

        assert_eq!(labels(Some("kapitel")), vec!["Zusammenfassung Kapitel 3"]);
        assert_eq!(labels(Some("MÜLLER")), vec!["Zusammenfassung Kapitel 3"]);
        assert_eq!(labels(Some("englische")), vec!["gemini-20261102-1200"]);
        assert_eq!(labels(Some("anhang")), vec!["Tabellen prüfen"]);
        assert_eq!(labels(Some("bbb222")), vec!["gemini-20261102-1200"]);
        assert_eq!(labels(Some("gemini-4-carbon")).len(), 3);
        assert_eq!(
            labels(Some("frau kapitel")),
            vec!["Zusammenfassung Kapitel 3"]
        );
        assert!(labels(Some("kapitel englische")).is_empty());
        assert_eq!(labels(Some("")).len(), 3);
        assert_eq!(labels(Some("   ")).len(), 3);

        let mut legacy = make_search_job(
            "batches/legacy",
            "Alt",
            None,
            Vec::new(),
            "",
            "2026-10-01T08:00:00",
        );
        legacy.prompts.clear();
        assert!(job_matches_query(&legacy, "alt"));
        assert!(!job_matches_query(&legacy, "neu"));
    }

    #[test]
    fn updates_job_details_and_label_selectively() {
        let store = seed_search_store();

        assert!(
            store
                .update_job_details("batches/aaa111", "Neuer Titel", Some("Neue Notiz"))
                .unwrap()
        );
        assert!(!store.update_job_details("gibts-nicht", "X", None).unwrap());
        let updated = store.get_job("batches/aaa111").unwrap().unwrap();
        assert_eq!(updated.label, "Neuer Titel");
        assert_eq!(updated.description.as_deref(), Some("Neue Notiz"));
        assert_eq!(updated.prompts["prompt-1"], "Fasse zusammen");
        assert_eq!(updated.rows[0].text, "Antwort bleibt erhalten");

        assert!(
            store
                .update_job_label("batches/aaa111", "Nur neuer Titel")
                .unwrap()
        );
        let relabeled = store.get_job("batches/aaa111").unwrap().unwrap();
        assert_eq!(relabeled.label, "Nur neuer Titel");
        assert_eq!(relabeled.description.as_deref(), Some("Neue Notiz"));

        assert!(
            store
                .update_job_details("batches/aaa111", "Nur neuer Titel", None)
                .unwrap()
        );
        assert!(
            store
                .get_job("batches/aaa111")
                .unwrap()
                .unwrap()
                .description
                .is_none()
        );
    }

    #[test]
    fn persists_u64_fields_and_rejects_overflow_above_i64_max() {
        let mut store = JobStore::open_in_memory().unwrap();
        let mut job = make_search_job(
            "batches/u64-ok",
            "Große Zahlen",
            None,
            Vec::new(),
            "Test",
            "2026-12-23T04:00:00",
        );
        job.rows[0].usage = TokenUsage {
            input: 12_345,
            cached: 678,
            thinking: 910,
            output: 2_345,
            tool: 42,
            raw: serde_json::Value::Null,
        };
        job.rows[0].secs = Some(3_601);
        job.rows[0].files = vec![RowFile {
            id: "file-1".to_string(),
            name: Some("report.pdf".to_string()),
            path: Some("artifacts/u64-ok/report.pdf".to_string()),
            size: Some(4_294_967_296),
            error: None,
        }];

        store.upsert_job(&job).unwrap();
        let loaded = store.get_job("batches/u64-ok").unwrap().unwrap();
        let row = &loaded.rows[0];
        assert_eq!(row.usage.input, 12_345);
        assert_eq!(row.usage.cached, 678);
        assert_eq!(row.usage.thinking, 910);
        assert_eq!(row.usage.output, 2_345);
        assert_eq!(row.usage.tool, 42);
        assert_eq!(row.secs, Some(3_601));
        assert_eq!(row.files[0].size, Some(4_294_967_296));

        let mut overflow_usage = job.clone();
        overflow_usage.name = "batches/u64-overflow-usage".to_string();
        overflow_usage.rows[0].usage.input = u64::MAX;
        assert!(matches!(
            store.upsert_job(&overflow_usage),
            Err(CoreError::Storage(_))
        ));

        let mut overflow_size = job;
        overflow_size.name = "batches/u64-overflow-size".to_string();
        overflow_size.rows[0].files[0].size = Some((i64::MAX as u64) + 1);
        assert!(matches!(
            store.upsert_job(&overflow_size),
            Err(CoreError::Storage(_))
        ));
    }

    #[test]
    fn file_upload_cache_formats_rfc3339_secs_and_parses_legacy_variants() {
        let ts: Timestamp = "2026-12-19T10:15:30.987654Z".parse().unwrap();
        assert_eq!(format_utc(ts), "2026-12-19T10:15:30Z");

        let store = JobStore::open_in_memory().unwrap();
        let cached = CachedFile {
            provider: Provider::Gemini,
            sha256: "fmt-check".to_string(),
            remote_file_id: "files/fmt".to_string(),
            mime_type: "application/pdf".to_string(),
            original_name: "fmt.pdf".to_string(),
            created_at: ts,
            expires_at: Some("2026-12-21T10:15:30.5Z".parse().unwrap()),
        };
        store.put_cached_file(&cached).unwrap();

        let (stored_created, stored_expires): (String, String) = store
            .conn
            .query_row(
                "SELECT created_at, expires_at FROM file_upload_cache WHERE sha256 = 'fmt-check'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(stored_created, "2026-12-19T10:15:30Z");
        assert_eq!(stored_expires, "2026-12-21T10:15:30Z");

        // Bestehende DB-Einträge mit Offset oder Subsekunden bleiben lesbar.
        store
            .conn
            .execute(
                r#"
                INSERT INTO file_upload_cache (
                    provider, sha256, remote_file_id, mime_type, original_name,
                    created_at, expires_at
                ) VALUES (
                    'OpenAI', 'legacy-ts', 'file-1', 'application/pdf', 'a.pdf',
                    '2026-12-19T12:15:30+02:00', '2026-12-20T10:15:30.123456Z'
                )
                "#,
                [],
            )
            .unwrap();
        let loaded = store
            .get_cached_file(Provider::OpenAi, "legacy-ts")
            .unwrap()
            .unwrap();
        assert_eq!(loaded.created_at, "2026-12-19T10:15:30Z".parse().unwrap());
        assert_eq!(
            loaded.expires_at,
            Some("2026-12-20T10:15:30.123456Z".parse().unwrap())
        );
    }

    #[test]
    fn loads_rows_in_numerical_order_and_preserves_nested_raw_usage() {
        let mut store = JobStore::open_in_memory().unwrap();
        let make_row = |key: &str, raw: serde_json::Value| JobRow {
            key: key.to_string(),
            prompt: format!("Frage {key}"),
            text: format!("Antwort {key}"),
            thinking: None,
            model: "claude-sonnet-5-5".to_string(),
            finish: "STOP".to_string(),
            usage: TokenUsage {
                input: 100,
                cached: 20,
                thinking: 0,
                output: 50,
                tool: 0,
                raw,
            },
            error: None,
            secs: None,
            files: Vec::new(),
            replay_steps: Vec::new(),
        };
        let raw_claude = serde_json::json!({
            "input_tokens": 100,
            "cache_creation": {
                "ephemeral_5m_input_tokens": 15,
                "ephemeral_1h_input_tokens": 40
            }
        });
        let mut job = make_search_job(
            "batches/order-raw",
            "Sortierung & Roh-Usage",
            None,
            vec!["zuerst.pdf", "danach.csv"],
            "Prompt 1",
            "2026-12-24T09:00:00",
        );
        job.system = "Systemanweisung im Wortlaut.".to_string();
        job.prompts = BTreeMap::from([
            ("prompt-10".to_string(), "Zehnte Frage".to_string()),
            ("prompt-2".to_string(), "Zweite Frage".to_string()),
            ("prompt-1".to_string(), "Erste Frage".to_string()),
        ]);
        job.rows = vec![
            make_row("prompt-10", serde_json::Value::Null),
            make_row("prompt-2", serde_json::json!({})),
            make_row("prompt-1", raw_claude.clone()),
        ];

        store.upsert_job(&job).unwrap();
        let loaded = store.get_job("batches/order-raw").unwrap().unwrap();
        let keys: Vec<&str> = loaded.rows.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, vec!["prompt-1", "prompt-2", "prompt-10"]);
        assert_eq!(loaded.rows[0].usage.raw, raw_claude);
        assert_eq!(loaded.rows[1].usage.raw, serde_json::json!({}));
        assert_eq!(loaded.rows[2].usage.raw, serde_json::Value::Null);
        assert_eq!(loaded.files, vec!["zuerst.pdf", "danach.csv"]);
        assert_eq!(loaded.system, "Systemanweisung im Wortlaut.");
    }

    #[test]
    fn migrates_v3_database_without_thinking_and_roundtrips_live_chat() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("legacy-v3.sqlite");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                r#"
                CREATE TABLE schema_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                INSERT INTO schema_meta (key, value) VALUES ('schema_version', '3');
                CREATE TABLE jobs (
                    name TEXT PRIMARY KEY, provider TEXT NOT NULL, mode TEXT NOT NULL,
                    label TEXT NOT NULL, model TEXT NOT NULL, files_json TEXT NOT NULL,
                    file_paths_json TEXT, prompts_json TEXT NOT NULL, system_prompt TEXT NOT NULL,
                    think TEXT NOT NULL, max_out INTEGER NOT NULL, cache_enabled INTEGER,
                    code_enabled INTEGER, interactions_json TEXT, description TEXT,
                    created TEXT NOT NULL, status TEXT NOT NULL, provider_state TEXT,
                    api_model TEXT, error_json TEXT
                );
                CREATE TABLE job_rows (
                    job_name TEXT NOT NULL, row_key TEXT NOT NULL, prompt TEXT NOT NULL,
                    text TEXT NOT NULL, model TEXT NOT NULL, finish TEXT NOT NULL,
                    in_tokens INTEGER NOT NULL, cached_tokens INTEGER NOT NULL,
                    think_tokens INTEGER NOT NULL, out_tokens INTEGER NOT NULL,
                    tool_tokens INTEGER NOT NULL, usage_json TEXT NOT NULL,
                    error_json TEXT, secs INTEGER,
                    PRIMARY KEY (job_name, row_key)
                );
                CREATE TABLE row_files (
                    job_name TEXT NOT NULL, row_key TEXT NOT NULL, file_id TEXT NOT NULL,
                    name TEXT, path TEXT, size INTEGER, error TEXT,
                    PRIMARY KEY (job_name, row_key, file_id)
                );
                INSERT INTO jobs (
                    name, provider, mode, label, model, files_json, prompts_json,
                    system_prompt, think, max_out, created, status
                ) VALUES (
                    'batches/old-v3', 'Gemini', 'batch', 'Alt v3', 'gemini-4-carbon',
                    '[]', '{"prompt-1":"Alt"}', '', 'high', 32768, '2026-12-20T10:00:00', 'succeeded'
                );
                INSERT INTO job_rows (
                    job_name, row_key, prompt, text, model, finish,
                    in_tokens, cached_tokens, think_tokens, out_tokens, tool_tokens, usage_json
                ) VALUES (
                    'batches/old-v3', 'prompt-1', 'Alt', 'Antwort alt', 'gemini-4-carbon', 'STOP',
                    10, 0, 0, 5, 0, 'null'
                );
                "#,
            )
            .unwrap();
        }

        let store = JobStore::open(&db_path).unwrap();
        let version: String = store
            .conn
            .query_row(
                "SELECT value FROM schema_meta WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(version, "6");
        let old = store.get_job("batches/old-v3").unwrap().unwrap();
        assert_eq!(old.rows[0].text, "Antwort alt");
        assert_eq!(old.rows[0].thinking, None);
        assert_eq!(old.container_id, None);
    }

    #[test]
    fn migrates_v4_database_without_container_id_and_roundtrips_container_id() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("legacy-v4.sqlite");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                r#"
                CREATE TABLE schema_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                INSERT INTO schema_meta (key, value) VALUES ('schema_version', '4');
                CREATE TABLE jobs (
                    name TEXT PRIMARY KEY, provider TEXT NOT NULL, mode TEXT NOT NULL,
                    label TEXT NOT NULL, model TEXT NOT NULL, files_json TEXT NOT NULL,
                    file_paths_json TEXT, prompts_json TEXT NOT NULL, system_prompt TEXT NOT NULL,
                    think TEXT NOT NULL, max_out INTEGER NOT NULL, cache_enabled INTEGER,
                    code_enabled INTEGER, interactions_json TEXT, description TEXT,
                    created TEXT NOT NULL, status TEXT NOT NULL, provider_state TEXT,
                    api_model TEXT, error_json TEXT
                );
                CREATE TABLE job_rows (
                    job_name TEXT NOT NULL, row_key TEXT NOT NULL, prompt TEXT NOT NULL,
                    text TEXT NOT NULL, thinking TEXT, model TEXT NOT NULL, finish TEXT NOT NULL,
                    in_tokens INTEGER NOT NULL, cached_tokens INTEGER NOT NULL,
                    think_tokens INTEGER NOT NULL, out_tokens INTEGER NOT NULL,
                    tool_tokens INTEGER NOT NULL, usage_json TEXT NOT NULL,
                    error_json TEXT, secs INTEGER,
                    PRIMARY KEY (job_name, row_key)
                );
                CREATE TABLE row_files (
                    job_name TEXT NOT NULL, row_key TEXT NOT NULL, file_id TEXT NOT NULL,
                    name TEXT, path TEXT, size INTEGER, error TEXT,
                    PRIMARY KEY (job_name, row_key, file_id)
                );
                INSERT INTO jobs (
                    name, provider, mode, label, model, files_json, prompts_json,
                    system_prompt, think, max_out, cache_enabled, code_enabled,
                    created, status
                ) VALUES (
                    'live/old-v4', 'Claude', 'live_chat', 'Alt v4', 'claude-sonnet-5-5',
                    '[]', '{"prompt-1":"Alt"}', '', 'high', 4096, 0, 1,
                    '2026-12-25T10:00:00', 'succeeded'
                );
                "#,
            )
            .unwrap();
        }

        let mut store = JobStore::open(&db_path).unwrap();
        let version: String = store
            .conn
            .query_row(
                "SELECT value FROM schema_meta WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(version, "6");

        let mut migrated = store.get_job("live/old-v4").unwrap().unwrap();
        assert_eq!(migrated.container_id, None);
        migrated.container_id = Some("cntr_01abc".to_string());
        store.upsert_job(&migrated).unwrap();
        assert_eq!(
            store
                .get_job("live/old-v4")
                .unwrap()
                .unwrap()
                .container_id
                .as_deref(),
            Some("cntr_01abc")
        );

        migrated.container_id = None;
        store.upsert_job(&migrated).unwrap();
        assert_eq!(
            store.get_job("live/old-v4").unwrap().unwrap().container_id,
            None
        );

        let thought = serde_json::json!({ "type": "thought", "signature": "c2ln" });
        migrated.rows = vec![JobRow {
            key: "prompt-1".to_string(),
            prompt: "Alt".to_string(),
            text: "Antwort".to_string(),
            thinking: None,
            model: "gemini-4-carbon".to_string(),
            finish: "STOP".to_string(),
            usage: TokenUsage::default(),
            error: None,
            secs: None,
            files: Vec::new(),
            replay_steps: vec![thought.clone()],
        }];
        store.upsert_job(&migrated).unwrap();
        let reloaded = store.get_job("live/old-v4").unwrap().unwrap();
        assert_eq!(reloaded.rows[0].replay_steps, vec![thought]);
        let dto = serde_json::to_string(&reloaded).unwrap();
        assert!(!dto.contains("c2ln"), "Signaturen nicht an die UI: {dto}");
    }

    #[test]
    fn roundtrips_live_chat_rows_with_thinking_and_cancelled_finish() {
        let mut store = JobStore::open_in_memory().unwrap();
        let mut chat = make_search_job(
            "live/chat-1",
            "Live-Chat Test",
            None,
            vec!["doc.pdf"],
            "Frage 1",
            "2026-12-25T10:00:00",
        );
        chat.mode = ExecutionMode::LiveChat;
        chat.prompts
            .insert("prompt-2".to_string(), "Frage 2".to_string());
        chat.rows = vec![
            JobRow {
                key: "prompt-1".to_string(),
                prompt: "Frage 1".to_string(),
                text: "Antwort 1".to_string(),
                thinking: Some("Überlegung 1".to_string()),
                model: "gemini-4-carbon".to_string(),
                finish: "STOP".to_string(),
                usage: TokenUsage::default(),
                error: None,
                secs: Some(2),
                files: Vec::new(),
                replay_steps: Vec::new(),
            },
            JobRow {
                key: "prompt-2".to_string(),
                prompt: "Frage 2".to_string(),
                text: "Teilantwort".to_string(),
                thinking: Some("Überlegung 2".to_string()),
                model: "gemini-4-carbon".to_string(),
                finish: "CANCELLED".to_string(),
                usage: TokenUsage::default(),
                error: None,
                secs: Some(1),
                files: Vec::new(),
                replay_steps: Vec::new(),
            },
        ];
        chat.status = JobStatus::Cancelled;
        store.upsert_job(&chat).unwrap();

        let loaded = store.get_job("live/chat-1").unwrap().unwrap();
        assert_eq!(loaded.mode, ExecutionMode::LiveChat);
        assert_eq!(loaded.rows.len(), 2);
        assert_eq!(loaded.rows[0].thinking.as_deref(), Some("Überlegung 1"));
        assert_eq!(loaded.rows[1].thinking.as_deref(), Some("Überlegung 2"));
        assert_eq!(loaded.rows[1].finish, "CANCELLED");
    }

    fn failed_file(name: &str, error: &str) -> RowFile {
        RowFile {
            id: "f_fail".to_string(),
            name: Some(name.to_string()),
            path: None,
            size: None,
            error: Some(error.to_string()),
        }
    }

    #[test]
    fn update_row_file_updates_single_artifact_atomically_without_touching_others() {
        let mut store = JobStore::open_in_memory().unwrap();
        let mut chat = make_search_job(
            "live/art-retry",
            "Artefakt-Retry",
            Some("Notiz bleibt"),
            vec!["input.pdf"],
            "Erstelle Dateien",
            "2026-12-25T10:00:00",
        );
        chat.mode = ExecutionMode::LiveChat;
        chat.provider = Provider::Claude;
        chat.prompts
            .insert("prompt-2".to_string(), "Zweite Frage".to_string());
        chat.rows = vec![
            JobRow {
                key: "prompt-1".to_string(),
                prompt: "Erstelle Dateien".to_string(),
                text: "Hier sind die Dateien.".to_string(),
                thinking: Some("Skizze".to_string()),
                model: "claude-sonnet-5-5".to_string(),
                finish: "STOP".to_string(),
                usage: TokenUsage::default(),
                error: None,
                secs: Some(4),
                files: vec![
                    failed_file("bericht.pdf", "HTTP 500"),
                    RowFile {
                        id: "f_ok".to_string(),
                        name: Some("chart.png".to_string()),
                        path: Some("artifacts/live-art-retry/prompt-1/f_ok/chart.png".to_string()),
                        size: Some(42),
                        error: None,
                    },
                ],
                replay_steps: Vec::new(),
            },
            JobRow {
                key: "prompt-2".to_string(),
                prompt: "Zweite Frage".to_string(),
                text: "Zweite Antwort".to_string(),
                thinking: None,
                model: "claude-sonnet-5-5".to_string(),
                finish: "STOP".to_string(),
                usage: TokenUsage::default(),
                error: None,
                secs: Some(2),
                files: vec![failed_file("andere.xlsx", "Unberührt")],
                replay_steps: Vec::new(),
            },
        ];
        store.upsert_job(&chat).unwrap();

        let healed = RowFile {
            id: "f_fail".to_string(),
            name: Some("bericht.pdf".to_string()),
            path: Some("artifacts/live-art-retry/prompt-1/f_fail/bericht.pdf".to_string()),
            size: Some(128),
            error: None,
        };
        assert!(
            store
                .update_row_file("live/art-retry", "prompt-1", &healed)
                .unwrap()
        );
        assert!(
            !store
                .update_row_file("live/unbekannt", "prompt-1", &healed)
                .unwrap()
        );
        assert!(
            !store
                .update_row_file("live/art-retry", "prompt-9", &healed)
                .unwrap()
        );
        let missing_file = RowFile {
            id: "f_missing".to_string(),
            ..healed.clone()
        };
        assert!(
            !store
                .update_row_file("live/art-retry", "prompt-1", &missing_file)
                .unwrap()
        );

        let reloaded = store.get_job("live/art-retry").unwrap().unwrap();
        assert_eq!(reloaded.label, "Artefakt-Retry");
        assert_eq!(reloaded.description.as_deref(), Some("Notiz bleibt"));
        assert_eq!(reloaded.rows[0].text, "Hier sind die Dateien.");
        assert_eq!(reloaded.rows[0].thinking.as_deref(), Some("Skizze"));
        assert_eq!(reloaded.rows[0].files[0], healed);
        assert_eq!(reloaded.rows[0].files[1], chat.rows[0].files[1]);
        assert_eq!(reloaded.rows[1].files[0], chat.rows[1].files[0]);
    }
}
