//! XDG-Pfade und lokale SQLite-Persistenz (`rusqlite` mit `bundled`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::CoreError;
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
    error_json TEXT
);

CREATE TABLE IF NOT EXISTS job_rows (
    job_name TEXT NOT NULL,
    row_key TEXT NOT NULL,
    prompt TEXT NOT NULL,
    text TEXT NOT NULL,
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
"#;

/// Aufgelöste Konfigurations- und Datenpfade (XDG-konform auf Ubuntu).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub prices_file: PathBuf,
    pub db_file: PathBuf,
    pub artifacts_dir: PathBuf,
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
        let db_file = data_dir.join("ai-batch-rusty-ui.sqlite");
        let artifacts_dir = data_dir.join("artifacts");
        let logs_dir = data_dir.join("logs");
        Self {
            config_dir,
            data_dir,
            prices_file,
            db_file,
            artifacts_dir,
            logs_dir,
        }
    }

    pub fn ensure_dirs(&self) -> Result<(), CoreError> {
        std::fs::create_dir_all(&self.config_dir)?;
        std::fs::create_dir_all(&self.data_dir)?;
        std::fs::create_dir_all(&self.artifacts_dir)?;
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
        conn.execute(
            "INSERT OR REPLACE INTO schema_meta (key, value) VALUES ('schema_version', '1')",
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
        let files_json =
            serde_json::to_string(&job.files).map_err(|e| CoreError::Storage(e.to_string()))?;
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
                name, provider, mode, label, model, files_json, prompts_json,
                system_prompt, think, max_out, cache_enabled, code_enabled,
                interactions_json, description, created, status, provider_state,
                api_model, error_json
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7,
                ?8, ?9, ?10, ?11, ?12,
                ?13, ?14, ?15, ?16, ?17,
                ?18, ?19
            )
            "#,
            params![
                job.name,
                job.provider.display_name(),
                job.mode.as_legacy_str(),
                job.label,
                job.model,
                files_json,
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
            ],
        )?;

        tx.execute(
            "DELETE FROM job_rows WHERE job_name = ?1",
            params![&job.name],
        )?;

        for row in &job.rows {
            let usage_json = serde_json::to_string(&row.usage.raw)
                .map_err(|e| CoreError::Storage(e.to_string()))?;
            let row_error_json = row
                .error
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(|e| CoreError::Storage(e.to_string()))?;
            tx.execute(
                r#"
                INSERT INTO job_rows (
                    job_name, row_key, prompt, text, model, finish,
                    in_tokens, cached_tokens, think_tokens, out_tokens, tool_tokens,
                    usage_json, error_json, secs
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                "#,
                params![
                    job.name,
                    row.key,
                    row.prompt,
                    row.text,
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
                ],
            )?;

            for file in &row.files {
                tx.execute(
                    r#"
                    INSERT INTO row_files (job_name, row_key, file_id, name, path, size, error)
                    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                    "#,
                    params![
                        job.name, row.key, file.id, file.name, file.path, file.size, file.error,
                    ],
                )?;
            }
        }

        tx.commit()?;
        Ok(existed)
    }

    /// Listet gespeicherte Jobs (neueste zuerst), optional gefiltert nach Suchbegriff.
    pub fn list_jobs(&self, search: Option<&str>) -> Result<Vec<JobEntry>, CoreError> {
        let query = search.map(str::trim).filter(|s| !s.is_empty());
        let mut stmt = self.conn.prepare(
            r#"
            SELECT name, provider, mode, label, model, files_json, prompts_json,
                   system_prompt, think, max_out, cache_enabled, code_enabled,
                   interactions_json, description, created, status, provider_state,
                   api_model, error_json
            FROM jobs
            ORDER BY created DESC, name DESC
            "#,
        )?;

        let mut jobs = Vec::new();
        let rows = stmt.query_map([], read_job_header)?;
        for job_res in rows {
            let mut job = job_res?;
            if let Some(needle) = query {
                let needle_lower = needle.to_lowercase();
                let matches = job.label.to_lowercase().contains(&needle_lower)
                    || job.name.to_lowercase().contains(&needle_lower)
                    || job.model.to_lowercase().contains(&needle_lower)
                    || job
                        .description
                        .as_deref()
                        .is_some_and(|d| d.to_lowercase().contains(&needle_lower))
                    || job
                        .files
                        .iter()
                        .any(|f| f.to_lowercase().contains(&needle_lower));
                if !matches {
                    continue;
                }
            }
            job.rows = self.load_rows(&job.name)?;
            jobs.push(job);
        }
        Ok(jobs)
    }

    pub fn get_job(&self, name: &str) -> Result<Option<JobEntry>, CoreError> {
        let mut job = self
            .conn
            .query_row(
                r#"
                SELECT name, provider, mode, label, model, files_json, prompts_json,
                       system_prompt, think, max_out, cache_enabled, code_enabled,
                       interactions_json, description, created, status, provider_state,
                       api_model, error_json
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
            SELECT row_key, prompt, text, model, finish,
                   in_tokens, cached_tokens, think_tokens, out_tokens, tool_tokens,
                   usage_json, error_json, secs
            FROM job_rows
            WHERE job_name = ?1
            ORDER BY row_key ASC
            "#,
        )?;

        let mut rows = Vec::new();
        let mapped = stmt.query_map(params![job_name], |row| {
            let row_key: String = row.get(0)?;
            let usage_str: String = row.get(10)?;
            let error_str: Option<String> = row.get(11)?;
            let raw = serde_json::from_str(&usage_str).unwrap_or(serde_json::Value::Null);
            let error = error_str
                .as_deref()
                .and_then(|s| serde_json::from_str(s).ok());
            Ok(JobRow {
                key: row_key,
                prompt: row.get(1)?,
                text: row.get(2)?,
                model: row.get(3)?,
                finish: row.get(4)?,
                usage: TokenUsage {
                    input: row.get(5)?,
                    cached: row.get(6)?,
                    thinking: row.get(7)?,
                    output: row.get(8)?,
                    tool: row.get(9)?,
                    raw,
                },
                error,
                secs: row.get(12)?,
                files: Vec::new(),
            })
        })?;

        for row_res in mapped {
            let mut job_row = row_res?;
            job_row.files = self.load_row_files(job_name, &job_row.key)?;
            rows.push(job_row);
        }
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

fn read_job_header(row: &rusqlite::Row<'_>) -> rusqlite::Result<JobEntry> {
    let provider_str: String = row.get(1)?;
    let mode_str: String = row.get(2)?;
    let files_json: String = row.get(5)?;
    let prompts_json: String = row.get(6)?;
    let interactions_json: Option<String> = row.get(12)?;
    let status_str: String = row.get(15)?;
    let error_json: Option<String> = row.get(18)?;

    let provider = Provider::from_name_ci(&provider_str).unwrap_or(Provider::Gemini);
    let mode = match mode_str.as_str() {
        "background" => ExecutionMode::Background,
        "live_chat" => ExecutionMode::LiveChat,
        _ => ExecutionMode::Batch,
    };
    let files: Vec<String> = serde_json::from_str(&files_json).unwrap_or_default();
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
        prompts,
        system: row.get(7)?,
        think: row.get(8)?,
        max_out: row.get(9)?,
        cache: row.get(10)?,
        code: row.get(11)?,
        interactions,
        description: row.get(13)?,
        created: row.get(14)?,
        status: JobStatus::from_db_str(&status_str),
        provider_state: row.get(16)?,
        api_model: row.get(17)?,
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
}
