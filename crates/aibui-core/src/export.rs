//! Vollständiger Markdown-Export eines gespeicherten Jobs inkl. Token- und Kostenübersicht.

use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde_json::Value;

use crate::logging::size_text;
use crate::naming::file_stem;
use crate::pricing::{PriceBook, RunCostEstimate, estimate_run_cost};
use crate::provider::{ExecutionMode, Provider};
use crate::records::{JobEntry, JobRow, JobStatus, RowFile, finish_notice};

const STATUS_LABELS: &[(JobStatus, &str)] = &[
    (JobStatus::Submitting, "Wird gestartet"),
    (JobStatus::Running, "Läuft"),
    (JobStatus::Succeeded, "Fertig"),
    (JobStatus::Failed, "Fehlgeschlagen"),
    (JobStatus::Cancelled, "Abgebrochen"),
    (JobStatus::Expired, "Abgelaufen"),
    (JobStatus::LegacySync, "Alt (synchron)"),
    (JobStatus::Unknown, "Unbekannt"),
];

const MODE_LABELS: &[(ExecutionMode, &str)] = &[
    (ExecutionMode::Batch, "Batch"),
    (ExecutionMode::Background, "Hintergrund (Long Decode)"),
    (ExecutionMode::LiveChat, "Live-Chat"),
];

const COST_MODE_PHRASES: &[(ExecutionMode, &str)] = &[
    (ExecutionMode::Batch, "als Batch"),
    (
        ExecutionMode::Background,
        "im Hintergrund-Modus (Standardpreis)",
    ),
    (ExecutionMode::LiveChat, "im Live-Chat"),
];

/// Liefert den sicheren Standard-Dateinamen (`<file_stem>.md`) für den Markdown-Export.
pub fn export_filename(label: &str) -> String {
    format!("{}.md", file_stem(label))
}

fn status_label_de(status: JobStatus) -> &'static str {
    STATUS_LABELS
        .iter()
        .find(|(s, _)| *s == status)
        .map_or("Unbekannt", |(_, label)| *label)
}

fn mode_label_de(mode: ExecutionMode, status: JobStatus) -> &'static str {
    if status == JobStatus::LegacySync {
        return "Alt (synchron)";
    }
    MODE_LABELS
        .iter()
        .find(|(m, _)| *m == mode)
        .map_or("Unbekannt", |(_, label)| *label)
}

fn cost_mode_phrase_de(mode: ExecutionMode, status: JobStatus) -> &'static str {
    if status == JobStatus::LegacySync {
        return "zum Standardpreis (älterer synchroner Lauf)";
    }
    COST_MODE_PHRASES
        .iter()
        .find(|(m, _)| *m == mode)
        .map_or("", |(_, phrase)| *phrase)
}

fn format_u64_de(value: u64) -> String {
    let digits = value.to_string();
    let len = digits.len();
    let mut out = String::with_capacity(len + len / 3);
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push('.');
        }
        out.push(ch);
    }
    out
}

fn format_usd_de(value: Decimal) -> String {
    if value > Decimal::ZERO && value < dec!(0.0001) {
        return "< 0,0001".to_string();
    }
    let rounded = format!("{:.4}", value.round_dp(4));
    let trimmed = rounded.trim_end_matches('0');
    let frac_len = trimmed.split('.').nth(1).map_or(0, str::len);
    let normalized = if frac_len < 2 {
        format!("{:.2}", value.round_dp(4))
    } else {
        trimmed.trim_end_matches('.').to_string()
    };
    normalized.replace('.', ",")
}

fn parse_usd_text(raw: &str) -> Option<Decimal> {
    raw.trim()
        .parse::<Decimal>()
        .ok()
        .filter(|d| !d.is_sign_negative())
}

fn format_created_de(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "unbekannt".to_string();
    }
    let Some((date_part, time_part)) = trimmed.split_once(['T', ' ']) else {
        return format_date_part_de(trimmed).unwrap_or_else(|| trimmed.to_string());
    };
    let Some(date_de) = format_date_part_de(date_part) else {
        return trimmed.to_string();
    };
    let hhmm: String = time_part.chars().take(5).collect();
    if hhmm.len() == 5 && hhmm.as_bytes()[2] == b':' {
        format!("{date_de}, {hhmm}")
    } else {
        date_de
    }
}

fn format_date_part_de(date_part: &str) -> Option<String> {
    let mut parts = date_part.split('-');
    let year = parts.next()?;
    let month = parts.next()?;
    let day = parts.next()?;
    (year.len() == 4 && month.len() == 2 && day.len() == 2).then(|| format!("{day}.{month}.{year}"))
}

fn format_error_value(error: &Value) -> String {
    if let Some(text) = error.as_str() {
        return text.to_string();
    }
    if let Some(msg) = error
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return msg.to_string();
    }
    error.to_string()
}

struct TokenTotals {
    input: u64,
    cached: u64,
    thinking: u64,
    output: u64,
    tool: u64,
}

fn sum_row_tokens(rows: &[JobRow]) -> TokenTotals {
    let mut totals = TokenTotals {
        input: 0,
        cached: 0,
        thinking: 0,
        output: 0,
        tool: 0,
    };
    for row in rows {
        totals.input = totals.input.saturating_add(row.usage.input);
        totals.cached = totals.cached.saturating_add(row.usage.cached);
        totals.thinking = totals.thinking.saturating_add(row.usage.thinking);
        totals.output = totals.output.saturating_add(row.usage.output);
        totals.tool = totals.tool.saturating_add(row.usage.tool);
    }
    totals
}

fn overview_section(job: &JobEntry) -> String {
    let files_text = if job.files.is_empty() {
        "keine".to_string()
    } else {
        job.files.join(", ")
    };
    let think_text = if job.think.trim().is_empty() {
        "unbekannt"
    } else {
        job.think.trim()
    };
    let max_out_text = if job.max_out > 0 {
        format!("{} Token", format_u64_de(u64::from(job.max_out)))
    } else {
        "unbekannt".to_string()
    };
    let mut lines = vec![
        "## Übersicht".to_string(),
        String::new(),
        format!("- **Anbieter:** {}", job.provider.display_name()),
        format!("- **Betriebsart:** {}", mode_label_de(job.mode, job.status)),
        format!(
            "- **Modell:** {}",
            if job.model.trim().is_empty() {
                "unbekannt"
            } else {
                job.model.trim()
            }
        ),
        format!("- **Status:** {}", status_label_de(job.status)),
        format!("- **Gestartet:** {}", format_created_de(&job.created)),
        format!("- **Denktiefe:** {think_text}"),
        format!("- **Max. Ausgabe:** {max_out_text}"),
        format!("- **Dateien:** {files_text}"),
    ];
    append_job_options(&mut lines, job);
    lines.join("\n")
}

fn prompt_cache_export_label(provider: Provider) -> &'static str {
    match provider {
        Provider::Gemini => "Prompt-Cache (5 Min.)",
        Provider::OpenAi | Provider::Claude => "Prompt-Cache (1 Std.)",
    }
}

fn append_job_options(lines: &mut Vec<String>, job: &JobEntry) {
    let mut options = Vec::new();
    if job.cache == Some(true) {
        options.push(prompt_cache_export_label(job.provider));
    }
    if job.code == Some(true) {
        options.push("Code-Ausführung");
    }
    if !options.is_empty() {
        lines.push(format!("- **Optionen:** {}", options.join(", ")));
    }
}

fn summary_section(job: &JobEntry, estimate: Option<&RunCostEstimate>) -> String {
    let mut lines = vec![
        "## Token- und Kostenzusammenfassung".to_string(),
        String::new(),
    ];
    if job.rows.is_empty() {
        lines.push("Noch keine Ergebniszeilen vorhanden.".to_string());
        return lines.join("\n");
    }
    lines.push(cost_summary_line(job, estimate));
    let totals = sum_row_tokens(&job.rows);
    lines.push(token_summary_line(&totals));
    lines.join("\n")
}

fn cost_summary_line(job: &JobEntry, estimate: Option<&RunCostEstimate>) -> String {
    let Some(est) = estimate else {
        let model_name = if job.model.trim().is_empty() {
            "unbekannt"
        } else {
            job.model.trim()
        };
        return format!(
            "- **Kosten:** Für „{model_name}“ ist kein Preis hinterlegt – sie lassen sich nicht schätzen."
        );
    };
    let partial = if !job.prompts.is_empty() && job.rows.len() < job.prompts.len() {
        format!(
            " der bisher fertigen Prompts ({} von {})",
            format_u64_de(job.rows.len() as u64),
            format_u64_de(job.prompts.len() as u64)
        )
    } else {
        String::new()
    };
    let comparison = comparison_sentence(est);
    format!(
        "- **Geschätzte Kosten{partial}:** {} USD {}.{}",
        format_usd_de(est.total_usd),
        cost_mode_phrase_de(job.mode, job.status),
        comparison
    )
}

fn comparison_sentence(est: &RunCostEstimate) -> String {
    let Some(label) = est.comparison_label.as_deref() else {
        return String::new();
    };
    let Some(value) = est.comparison_usd.as_deref().and_then(parse_usd_text) else {
        return String::new();
    };
    format!(
        " {label} wären es bei gleichen Token {} USD.",
        format_usd_de(value)
    )
}

fn token_summary_line(totals: &TokenTotals) -> String {
    let cache_pct = if totals.input > 0 {
        let pct = ((totals.cached as f64 / totals.input as f64) * 100.0).round() as u64;
        format!(" ({pct} %)")
    } else {
        String::new()
    };
    let tool_part = if totals.tool > 0 {
        format!(", Werkzeug-Eingabe: {}", format_u64_de(totals.tool))
    } else {
        String::new()
    };
    format!(
        "- **Token gesamt:** Eingabe {} (davon Cache: {}{cache_pct}), Denken {}, Ausgabe {}{tool_part}",
        format_u64_de(totals.input),
        format_u64_de(totals.cached),
        format_u64_de(totals.thinking),
        format_u64_de(totals.output)
    )
}

fn format_prompt_block(prompt: &str) -> String {
    if prompt.contains('\n') {
        format!("**Prompt:**\n\n{}", prompt.trim_end())
    } else {
        format!("**Prompt:** {prompt}")
    }
}

fn format_artifact_line(file: &RowFile) -> String {
    let label = file.name.as_deref().unwrap_or(&file.id);
    let size = file
        .size
        .map(|s| format!(" ({})", size_text(s)))
        .unwrap_or_default();
    let err = file
        .error
        .as_deref()
        .map(|e| format!(" – Fehler: {e}"))
        .unwrap_or_default();
    format!("- {label}{size}{err}")
}

fn row_footer_line(row: &JobRow, row_usd: Option<Decimal>) -> String {
    let mut parts = format!(
        "Token: In {} · Cache {} · Denk {} · Out {} · Tool {}",
        format_u64_de(row.usage.input),
        format_u64_de(row.usage.cached),
        format_u64_de(row.usage.thinking),
        format_u64_de(row.usage.output),
        format_u64_de(row.usage.tool),
    );
    if let Some(usd) = row_usd {
        parts.push_str(&format!(" · ca. {} USD", format_usd_de(usd)));
    }
    if let Some(secs) = row.secs {
        parts.push_str(&format!(" · Dauer {} s", format_u64_de(secs)));
    }
    format!("*{parts}*")
}

fn row_section(job: &JobEntry, row: &JobRow, estimate: Option<&RunCostEstimate>) -> String {
    let mut blocks = vec![format!("### {}", row.key), format_prompt_block(&row.prompt)];
    if !row.text.is_empty() {
        blocks.push(row.text.trim_end().to_string());
    }
    if let Some(err) = row.error.as_ref() {
        blocks.push(format!("> **Fehler:** {}", format_error_value(err)));
    } else if row.text.is_empty() && row.files.is_empty() {
        blocks.push("*(Kein Textinhalt in dieser Zeile)*".to_string());
    }
    if !row.files.is_empty() {
        let mut file_lines = vec!["**Erzeugte Dateien:**".to_string()];
        file_lines.extend(row.files.iter().map(format_artifact_line));
        blocks.push(file_lines.join("\n"));
    }
    if let Some(notice) = finish_notice(&row.finish, job.provider, job.mode) {
        let hint = notice.hint.map(|h| format!("\n> {h}")).unwrap_or_default();
        blocks.push(format!("> **Hinweis:** {}{hint}", notice.warning));
    }
    let row_usd = estimate
        .and_then(|est| est.rows_usd.get(&row.key))
        .and_then(|raw| parse_usd_text(raw));
    blocks.push(row_footer_line(row, row_usd));
    blocks.join("\n\n")
}

/// Erzeugt einen vollständigen Markdown-Export eines Jobs inkl. Metadaten, Token und Kosten.
pub fn job_markdown(prices: &PriceBook, job: &JobEntry) -> String {
    let title = if job.label.trim().is_empty() {
        job.name.as_str()
    } else {
        job.label.trim()
    };
    let estimate = if job.rows.is_empty() {
        None
    } else {
        estimate_run_cost(prices, job)
    };
    let mut sections = vec![format!("# {title}")];
    if let Some(desc) = job
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        sections.push(desc.to_string());
    }
    sections.push(overview_section(job));
    sections.push(summary_section(job, estimate.as_ref()));
    sections.push("## Ergebnisse".to_string());
    if job.rows.is_empty() {
        sections.push("*(Keine Ergebnisse vorhanden)*".to_string());
    } else {
        sections.extend(
            job.rows
                .iter()
                .map(|row| row_section(job, row, estimate.as_ref())),
        );
    }
    format!("{}\n", sections.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::*;
    use crate::provider::Provider;
    use crate::records::TokenUsage;

    fn sample_row(key: &str, text: &str, finish: &str, input: u64, output: u64) -> JobRow {
        JobRow {
            key: key.to_string(),
            prompt: format!("Frage zu {key}"),
            text: text.to_string(),
            thinking: None,
            model: "gemini-4-carbon".to_string(),
            finish: finish.to_string(),
            usage: TokenUsage {
                input,
                cached: 500_000,
                thinking: 10,
                output,
                tool: 20,
                raw: Value::Null,
            },
            error: None,
            secs: Some(12),
            files: Vec::new(),
            replay_steps: Vec::new(),
        }
    }

    fn sample_job(rows: Vec<JobRow>) -> JobEntry {
        JobEntry {
            name: "batches/exp-1".to_string(),
            provider: Provider::Gemini,
            mode: ExecutionMode::Batch,
            label: "Analyse Q4".to_string(),
            model: "gemini-4-carbon".to_string(),
            files: vec!["bericht.pdf".to_string(), "daten.csv".to_string()],
            file_paths: Vec::new(),
            prompts: BTreeMap::from([
                ("prompt-1".to_string(), "Erste Frage".to_string()),
                ("prompt-2".to_string(), "Zweite Frage".to_string()),
                ("prompt-3".to_string(), "Dritte Frage".to_string()),
            ]),
            system: "Kurz antworten.".to_string(),
            think: "high".to_string(),
            max_out: 32_768,
            cache: Some(true),
            code: Some(true),
            interactions: None,
            description: Some("Zusammenfassung des Quartals.".to_string()),
            created: "2026-12-20T18:30:00".to_string(),
            status: JobStatus::Succeeded,
            provider_state: Some("JOB_STATE_SUCCEEDED".to_string()),
            api_model: None,
            container_id: None,
            error: None,
            rows,
        }
    }

    #[test]
    fn export_filename_uses_safe_file_stem_and_fallback() {
        assert_eq!(export_filename("Analyse Q4"), "Analyse Q4.md");
        assert_eq!(
            export_filename("Wie geht \"A/B\": Test?"),
            "Wie geht -A-B- Test.md"
        );
        assert_eq!(export_filename("///"), "ergebnisse.md");
        assert_eq!(export_filename("..."), "ergebnisse.md");
        assert_eq!(export_filename("   "), "ergebnisse.md");
    }

    #[test]
    fn job_markdown_includes_metadata_costs_tokens_files_errors_and_notices() {
        let mut r1 = sample_row("prompt-1", "Antworttext\n", "STOP", 1_000_000, 1_000_000);
        r1.files = vec![
            RowFile {
                id: "f1".to_string(),
                name: Some("diagramm.png".to_string()),
                path: Some("artifacts/x/diagramm.png".to_string()),
                size: Some(2048),
                error: None,
            },
            RowFile {
                id: "f2".to_string(),
                name: None,
                path: None,
                size: None,
                error: Some("Download fehlgeschlagen".to_string()),
            },
        ];
        let mut r2 = sample_row("prompt-2", "", "MAX_TOKENS", 10, 1);
        r2.prompt = "Zeile 1\nZeile 2".to_string();
        r2.error = Some(json!({ "message": "Interaktion 404" }));
        r2.usage.cached = 0;
        r2.usage.thinking = 0;
        r2.usage.tool = 0;
        r2.secs = None;

        let mut r3 = sample_row("prompt-3", "", "STOP", 0, 0);
        r3.usage.cached = 0;
        r3.usage.thinking = 0;
        r3.usage.tool = 0;
        r3.secs = None;

        let md = job_markdown(&PriceBook::built_in(), &sample_job(vec![r1, r2, r3]));
        for expected in [
            "- **Anbieter:** Gemini",
            "- **Betriebsart:** Batch",
            "- **Gestartet:** 20.12.2026, 18:30",
            "- **Max. Ausgabe:** 32.768 Token",
            "- **Dateien:** bericht.pdf, daten.csv",
            "Prompt-Cache (5 Min.), Code-Ausführung",
            "Geschätzte Kosten:",
            "Im Hintergrund-Modus wären es bei gleichen Token",
            "Werkzeug-Eingabe: 20",
            "diagramm.png (2 KB)",
            "f2 – Fehler: Download fehlgeschlagen",
            "**Prompt:**\n\nZeile 1\nZeile 2",
            "> **Fehler:** Interaktion 404",
            "> **Hinweis:** Abgeschnitten:",
            "*(Kein Textinhalt in dieser Zeile)*",
            "Dauer 12 s",
        ] {
            assert!(
                md.contains(expected),
                "Erwartet im Export: {expected}\n{md}"
            );
        }
        assert!(md.starts_with("# Analyse Q4\n\nZusammenfassung des Quartals.\n"));

        let mut claude_job = sample_job(Vec::new());
        claude_job.provider = Provider::Claude;
        assert!(
            job_markdown(&PriceBook::built_in(), &claude_job).contains("Prompt-Cache (1 Std.)")
        );
    }

    #[test]
    fn job_markdown_handles_empty_rows_partial_progress_and_unknown_model() {
        let empty = job_markdown(&PriceBook::built_in(), &sample_job(Vec::new()));
        assert!(empty.contains("Noch keine Ergebniszeilen vorhanden."));
        assert!(empty.contains("*(Keine Ergebnisse vorhanden)*"));

        let mut partial = sample_job(vec![sample_row("prompt-1", "Teil", "STOP", 10, 5)]);
        partial.model = "unbekanntes-modell".to_string();
        partial.rows[0].model = "unbekanntes-modell".to_string();
        partial.label = String::new();
        let unknown_md = job_markdown(&PriceBook::built_in(), &partial);
        assert!(unknown_md.starts_with("# batches/exp-1\n"));
        assert!(unknown_md.contains("Für „unbekanntes-modell“ ist kein Preis hinterlegt"));

        let known_partial = sample_job(vec![sample_row("prompt-1", "Teil", "STOP", 10, 5)]);
        let partial_md = job_markdown(&PriceBook::built_in(), &known_partial);
        assert!(partial_md.contains("(1 von 3)"));
    }
}
