//! Automatische und manuelle Job-Namensvergabe sowie Gesprächsverlauf-Erkennung.
//!
//! Portiert die Logik aus `ai-batch-ui/src/aibui/naming.py` sowie `parse_conversation`
//! aus `ai-batch-ui/src/aibui/talk.py`. Alle String-Operationen arbeiten UTF-8-sicher
//! auf Unicode-Zeichen statt auf Byte-Indizes.

use std::future::Future;
use std::sync::OnceLock;

use jiff::ZonedDateTime;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::CoreError;
use crate::logging::mask_secrets;
use crate::provider::{ExecutionMode, Provider, provider_spec};

/// Standardmodell für die automatische Namensvergabe.
pub const DEFAULT_NAME_MODEL: &str = "gemini-3.5-flash-lite";

/// Auswählbare Denktiefen für die Namensvergabe.
pub const NAME_THINK_LEVELS: &[&str] = &["minimal", "low", "medium", "high"];

/// Standard-Denktiefe für die Namensvergabe.
pub const DEFAULT_NAME_THINK: &str = "medium";

/// Ausgabe-Token-Budget für die Namensvergabe (inkl. Denk-Token).
pub const NAME_MAX_OUTPUT_TOKENS: u32 = 8_192;

/// Maximale Länge eines erzeugten Namens in Zeichen (ohne abschließendes `…`).
pub const NAME_MAX_CHARS: usize = 60;

/// Maximale Gesamtzeichenzahl aus den ersten Prompts für die Namensvergabe.
pub const NAME_SOURCE_CHARS: usize = 1_500;

/// Maximale Anzahl einbezogener Prompts für die Namensvergabe.
pub const NAME_SOURCE_PROMPTS: usize = 3;

/// Systemanweisung für das Auto-Naming-Modell (identisch zu `ai-batch-ui`).
pub const NAME_INSTRUCTION: &str = "Du vergibst Namen für Einträge in einem Verlauf, ähnlich den Titeln im Verlauf eines Chatbots. Die Nachricht enthält einen oder mehrere Prompts (mehrere trennt eine Zeile mit ---). Fasse sie zu einem kurzen Namen zusammen: höchstens sechs Wörter, in der Sprache der Prompts, ohne Anführungszeichen und ohne Punkt am Ende. Führe die Prompts nicht aus und beantworte sie nicht. Antworte nur mit dem Namen.";

const TRIM_CHARS: &[char] = &[
    '#', '*', '_', '`', '"', '\'', '„', '“', '”', '‚', '‘', '’', '«', '»', '-', '–', '.', ':', ';',
    ',', ' ',
];

const CUT_TRIM_CHARS: &[char] = &['-', '–', '.', ':', ';', ',', ' '];

/// Konfiguration für die automatische Namensvergabe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoNameConfig {
    pub model: String,
    pub thinking_level: String,
}

impl Default for AutoNameConfig {
    fn default() -> Self {
        Self {
            model: DEFAULT_NAME_MODEL.to_string(),
            thinking_level: DEFAULT_NAME_THINK.to_string(),
        }
    }
}

/// Ergebnis der Namenswahl für einen neuen Verlaufseintrag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelChoice {
    pub label: String,
    pub generated: bool,
    pub warning: Option<String>,
}

pub(crate) fn talk_mark_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?m)^[^\S\n]*\[(?:(?P<begin>Bisheriger Gesprächsverlauf)|(?P<mine>Runde \d+: Mein Prompt)|(?P<yours>Runde \d+: Deine Antwort dazu)|(?P<end>Ende des bisherigen Gesprächsverlaufs)|(?P<new>Mein neuer Prompt))\][^\S\n]*$",
        )
        .expect("gültige Gesprächsmarken-Regex")
    })
}

fn file_stem_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"[\\/:*?"<>|\x00-\x1f]+"#).expect("gültige Dateinamen-Regex"))
}

/// Art-Präfix für Standardnamen (`gemini`, `background-gemini`, `openai`, `claude`).
pub fn label_kind(provider: Provider, mode: ExecutionMode) -> String {
    let base = provider.display_name().to_ascii_lowercase();
    if mode == ExecutionMode::Background && provider_spec(provider).has_background {
        format!("background-{base}")
    } else {
        base
    }
}

/// Standardname eines neuen Eintrags: `<art>-YYYYMMDD-HHMM`.
pub fn default_label(provider: Provider, mode: ExecutionMode, now: &ZonedDateTime) -> String {
    format!(
        "{}-{}",
        label_kind(provider, mode),
        now.strftime("%Y%m%d-%H%M")
    )
}

#[derive(Clone, Copy)]
enum TalkMarkKind {
    Begin,
    Mine,
    Yours,
    End,
    New,
}

struct TalkMark {
    kind: TalkMarkKind,
    start: usize,
    end: usize,
}

fn collect_talk_marks(text: &str) -> Vec<TalkMark> {
    talk_mark_regex()
        .captures_iter(text)
        .filter_map(|caps| {
            let full = caps.get(0)?;
            let kind = if caps.name("begin").is_some() {
                TalkMarkKind::Begin
            } else if caps.name("mine").is_some() {
                TalkMarkKind::Mine
            } else if caps.name("yours").is_some() {
                TalkMarkKind::Yours
            } else if caps.name("end").is_some() {
                TalkMarkKind::End
            } else if caps.name("new").is_some() {
                TalkMarkKind::New
            } else {
                return None;
            };
            Some(TalkMark {
                kind,
                start: full.start(),
                end: full.end(),
            })
        })
        .collect()
}

fn expected_next(state: TalkMarkKind, kind: TalkMarkKind) -> bool {
    matches!(
        (state, kind),
        (TalkMarkKind::Begin, TalkMarkKind::Mine)
            | (TalkMarkKind::Mine, TalkMarkKind::Yours)
            | (TalkMarkKind::Yours, TalkMarkKind::Mine | TalkMarkKind::End)
    )
}

struct ParsedTurns {
    turns: Vec<(String, String)>,
    end_pos: usize,
    next_idx: usize,
}

fn parse_turn_sequence(text: &str, marks: &[TalkMark]) -> Option<ParsedTurns> {
    let mut turns = Vec::new();
    let mut prompt = String::new();
    let mut state = TalkMarkKind::Begin;
    let mut pos = marks[0].end;

    for (offset, mark) in marks.iter().enumerate().skip(1) {
        if !expected_next(state, mark.kind) {
            return None;
        }
        let chunk = text[pos..mark.start].trim();
        match state {
            TalkMarkKind::Mine => prompt = chunk.to_string(),
            TalkMarkKind::Yours => turns.push((std::mem::take(&mut prompt), chunk.to_string())),
            _ => {}
        }
        state = mark.kind;
        pos = mark.end;
        if matches!(mark.kind, TalkMarkKind::End) {
            return Some(ParsedTurns {
                turns,
                end_pos: pos,
                next_idx: offset + 1,
            });
        }
    }
    None
}

/// Liest einen vorangestellten Gesprächsverlauf aus einem Prompt wieder aus.
///
/// Gibt `(bisherige_runden, neuer_prompt)` zurück. Bei normalem Text oder
/// beschädigter Struktur gilt der gesamte Text unverändert als neuer Prompt.
pub fn parse_conversation(text: &str) -> (Vec<(String, String)>, String) {
    let marks = collect_talk_marks(text);
    let Some(begin_idx) = marks
        .iter()
        .position(|m| matches!(m.kind, TalkMarkKind::Begin))
    else {
        return (Vec::new(), text.to_string());
    };
    let slice = &marks[begin_idx..];
    let Some(parsed) = parse_turn_sequence(text, slice) else {
        return (Vec::new(), text.to_string());
    };
    let Some(following) = slice.get(parsed.next_idx) else {
        return (parsed.turns, text[parsed.end_pos..].trim().to_string());
    };
    if matches!(following.kind, TalkMarkKind::New) {
        (parsed.turns, text[following.end..].trim().to_string())
    } else {
        (Vec::new(), text.to_string())
    }
}

/// Extrahiert den Textauszug der ersten Prompts für die automatische Namensvergabe.
///
/// Bei fortgesetzten Gesprächen zählt ausschließlich der neue Prompt, damit der
/// alte Verlauf den Titel nicht verfälscht.
pub fn naming_source(prompts: &[String]) -> String {
    let texts: Vec<String> = prompts
        .iter()
        .take(NAME_SOURCE_PROMPTS)
        .filter_map(|prompt| {
            let (turns, own) = parse_conversation(prompt);
            let candidate = if turns.is_empty() {
                prompt.as_str()
            } else {
                own.as_str()
            };
            let trimmed = candidate.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        })
        .collect();
    if texts.is_empty() {
        return String::new();
    }
    let share = NAME_SOURCE_CHARS / texts.len();
    texts
        .into_iter()
        .map(|text| text.chars().take(share).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n---\n")
}

fn truncate_at_word_boundary(name: &str, max_chars: usize) -> String {
    if name.chars().count() <= max_chars {
        return name.to_string();
    }
    let prefix: String = name.chars().take(max_chars).collect();
    let cut = match prefix.rfind(' ') {
        Some(idx) => prefix[..idx].trim_end_matches(CUT_TRIM_CHARS),
        None => prefix.trim_end_matches(CUT_TRIM_CHARS),
    };
    format!("{cut}…")
}

/// Bereinigt eine Modellantwort zu einem kompakten, einzeiligen Verlaufsnamen.
pub fn clean_name(text: &str) -> String {
    let first_non_empty = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default();
    let collapsed = first_non_empty
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let trimmed = collapsed.trim_matches(TRIM_CHARS);
    truncate_at_word_boundary(trimmed, NAME_MAX_CHARS)
}

/// Normalisiert einen eingetippten Job-Titel (Whitespace reduzieren, einzeilig).
pub fn normalize_label_input(typed: &str) -> String {
    typed.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Normalisiert eine optionale Beschreibung (`None`, wenn leer oder nur Whitespace).
pub fn normalize_description_input(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Ermittelt die wirksame Auto-Naming-Konfiguration mit Rückfall auf die Standardwerte.
pub fn resolve_auto_name_config(model: &str, thinking_level: &str) -> AutoNameConfig {
    let trimmed_model = model.trim();
    let trimmed_think = thinking_level.trim();
    AutoNameConfig {
        model: if trimmed_model.is_empty() {
            DEFAULT_NAME_MODEL.to_string()
        } else {
            trimmed_model.to_string()
        },
        thinking_level: if trimmed_think.is_empty() {
            DEFAULT_NAME_THINK.to_string()
        } else {
            trimmed_think.to_string()
        },
    }
}

/// Wandelt einen Job-Namen in einen dateisystemsicheren Stamm ohne Endung um.
pub fn file_stem(label: &str) -> String {
    let replaced = file_stem_regex().replace_all(label, "-");
    let trimmed = replaced.trim_matches(|c| matches!(c, ' ' | '.' | '-'));
    if trimmed.is_empty() {
        "ergebnisse".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Bestimmt den Namen eines neuen Eintrags: Eingetipptes gewinnt immer, sonst Auto-Naming
/// (mit sauberem Rückfall auf [`default_label`] bei Fehlern oder leerer Antwort).
pub async fn choose_label<F, Fut>(
    typed: &str,
    provider: Provider,
    mode: ExecutionMode,
    now: &ZonedDateTime,
    auto_enabled: bool,
    generator: Option<F>,
) -> LabelChoice
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<String, CoreError>>,
{
    let typed_clean = typed.trim();
    if !typed_clean.is_empty() {
        return LabelChoice {
            label: typed_clean.to_string(),
            generated: false,
            warning: None,
        };
    }

    let fallback = default_label(provider, mode, now);
    if !auto_enabled {
        return LabelChoice {
            label: fallback,
            generated: false,
            warning: None,
        };
    }
    let Some(generate) = generator else {
        return LabelChoice {
            label: fallback,
            generated: false,
            warning: None,
        };
    };

    match generate().await {
        Ok(raw) => {
            let cleaned = clean_name(&raw);
            if cleaned.is_empty() {
                LabelChoice {
                    label: fallback,
                    generated: false,
                    warning: Some("Das Modell hat keinen Namen geliefert.".to_string()),
                }
            } else {
                LabelChoice {
                    label: cleaned,
                    generated: true,
                    warning: None,
                }
            }
        }
        Err(err) => {
            let reason = mask_secrets(&err.to_string());
            tracing::warn!(fallback = %fallback, error = %reason, "Auto-Naming fehlgeschlagen");
            LabelChoice {
                label: fallback,
                generated: false,
                warning: Some(format!(
                    "Der Name ließ sich nicht aus dem Prompt erzeugen ({reason})."
                )),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use jiff::tz::TimeZone;

    use super::*;

    fn sample_time() -> ZonedDateTime {
        jiff::civil::date(2026, 11, 15)
            .at(3, 4, 0, 0)
            .to_zoned_datetime(TimeZone::UTC)
            .expect("gültige Zeit")
    }

    fn conversation_sample(old_prompt: &str, old_answer: &str, new_prompt: &str) -> String {
        format!(
            "Einleitung\n\n[Bisheriger Gesprächsverlauf]\n\n[Runde 1: Mein Prompt]\n{old_prompt}\n\n[Runde 1: Deine Antwort dazu]\n{old_answer}\n\n[Ende des bisherigen Gesprächsverlaufs]\n\n[Mein neuer Prompt]\n{new_prompt}"
        )
    }

    #[test]
    fn default_label_uses_provider_and_background_mode() {
        let now = sample_time();
        assert_eq!(
            default_label(Provider::Gemini, ExecutionMode::Batch, &now),
            "gemini-20261115-0304"
        );
        assert_eq!(
            default_label(Provider::Gemini, ExecutionMode::Background, &now),
            "background-gemini-20261115-0304"
        );
        assert_eq!(
            default_label(Provider::OpenAi, ExecutionMode::Batch, &now),
            "openai-20261115-0304"
        );
        assert_eq!(
            default_label(Provider::Claude, ExecutionMode::Batch, &now),
            "claude-20261115-0304"
        );
    }

    #[test]
    fn parse_conversation_handles_valid_and_broken_inputs() {
        let text = conversation_sample("Alte Frage", "Alte Antwort", "Neue Frage");
        let (turns, own) = parse_conversation(&text);
        assert_eq!(
            turns,
            vec![("Alte Frage".to_string(), "Alte Antwort".to_string())]
        );
        assert_eq!(own, "Neue Frage");

        let (plain_turns, plain_own) = parse_conversation("Nur eine Frage");
        assert!(plain_turns.is_empty());
        assert_eq!(plain_own, "Nur eine Frage");

        let broken = text.replace("[Ende des bisherigen Gesprächsverlaufs]", "");
        let (broken_turns, broken_own) = parse_conversation(&broken);
        assert!(broken_turns.is_empty());
        assert_eq!(broken_own, broken);

        let no_new_mark = text.replace("[Mein neuer Prompt]\n", "");
        let (no_new_turns, no_new_own) = parse_conversation(&no_new_mark);
        assert_eq!(no_new_turns.len(), 1);
        assert_eq!(no_new_own, "Neue Frage");
    }

    #[test]
    fn naming_source_limits_prompts_budget_and_uses_only_new_turn() {
        let prompts: Vec<String> = (1..=5).map(|n| n.to_string().repeat(2000)).collect();
        let src = naming_source(&prompts);
        let parts: Vec<&str> = src.split("\n---\n").collect();
        assert_eq!(parts.len(), 3);
        assert!(parts[0].starts_with('1'));
        assert!(parts[1].starts_with('2'));
        assert!(parts[2].starts_with('3'));
        assert!(
            parts
                .iter()
                .all(|p| p.chars().count() == NAME_SOURCE_CHARS / 3)
        );

        let single = vec!["ä".repeat(5000)];
        assert_eq!(naming_source(&single).chars().count(), NAME_SOURCE_CHARS);

        let continued = vec![conversation_sample("Alt", "Antwort", "Neue Frage")];
        assert_eq!(naming_source(&continued), "Neue Frage");

        let empty_continued = vec![conversation_sample("Alt", "Antwort", "")];
        assert_eq!(naming_source(&empty_continued), "");
        assert_eq!(naming_source(&["  ".to_string(), "".to_string()]), "");
    }

    #[test]
    fn clean_name_and_file_stem_match_reference_rules() {
        assert_eq!(
            clean_name("„Kapitel 3 einfach erklärt“."),
            "Kapitel 3 einfach erklärt"
        );
        assert_eq!(clean_name("**Kapitel 3**"), "Kapitel 3");
        assert_eq!(clean_name("\n\n  Kapitel   3 \n zweite Zeile"), "Kapitel 3");
        assert_eq!(clean_name("Wie geht das?"), "Wie geht das?");
        assert_eq!(clean_name("***"), "");

        let long = clean_name(&"Wort ".repeat(30));
        assert!(long.ends_with('…'));
        assert!(long.chars().count() <= NAME_MAX_CHARS + 1);
        assert!(long.trim_end_matches('…').ends_with("Wort"));

        let hard = clean_name(&"x".repeat(100));
        assert_eq!(hard, format!("{}…", "x".repeat(NAME_MAX_CHARS)));

        assert_eq!(file_stem("Wie geht \"A/B\": Test?"), "Wie geht -A-B- Test");
        assert_eq!(file_stem("  ..Name..  "), "Name");
        assert_eq!(file_stem("///"), "ergebnisse");
    }

    #[test]
    fn normalizes_label_description_and_auto_name_config() {
        assert_eq!(
            normalize_label_input("  Kapitel 3   für\nFrau Müller "),
            "Kapitel 3 für Frau Müller"
        );
        assert_eq!(normalize_label_input("   \t  "), "");

        assert_eq!(
            normalize_description_input("  Zweite Fassung\n"),
            Some("Zweite Fassung".to_string())
        );
        assert_eq!(normalize_description_input("   \n  "), None);

        let defaults = resolve_auto_name_config("   ", "");
        assert_eq!(defaults.model, DEFAULT_NAME_MODEL);
        assert_eq!(defaults.thinking_level, DEFAULT_NAME_THINK);

        let custom = resolve_auto_name_config("  gemini-3.8-flash ", " low ");
        assert_eq!(custom.model, "gemini-3.8-flash");
        assert_eq!(custom.thinking_level, "low");
    }

    #[tokio::test]
    async fn choose_label_handles_typed_auto_and_fallbacks() {
        let now = sample_time();
        let typed = choose_label(
            "  Mein Lauf ",
            Provider::Gemini,
            ExecutionMode::Batch,
            &now,
            true,
            Some(|| async { Err(CoreError::Http("darf nicht laufen".into())) }),
        )
        .await;
        assert_eq!(typed.label, "Mein Lauf");
        assert!(!typed.generated);
        assert!(typed.warning.is_none());

        let disabled = choose_label(
            "",
            Provider::Gemini,
            ExecutionMode::Batch,
            &now,
            false,
            Some(|| async { Ok("Titel".to_string()) }),
        )
        .await;
        assert_eq!(disabled.label, "gemini-20261115-0304");
        assert!(!disabled.generated);
        assert!(disabled.warning.is_none());

        type DummyGen = fn() -> std::future::Ready<Result<String, CoreError>>;
        let no_gen: Option<DummyGen> = None;
        let without_client = choose_label(
            "",
            Provider::OpenAi,
            ExecutionMode::Batch,
            &now,
            true,
            no_gen,
        )
        .await;
        assert_eq!(without_client.label, "openai-20261115-0304");
        assert!(without_client.warning.is_none());

        let failed = choose_label(
            "",
            Provider::Gemini,
            ExecutionMode::Background,
            &now,
            true,
            Some(|| async { Err(CoreError::Http("429 Quota".into())) }),
        )
        .await;
        assert_eq!(failed.label, "background-gemini-20261115-0304");
        assert!(!failed.generated);
        assert!(failed.warning.unwrap().contains("429 Quota"));

        let empty = choose_label(
            "",
            Provider::Gemini,
            ExecutionMode::Batch,
            &now,
            true,
            Some(|| async { Ok("   ".to_string()) }),
        )
        .await;
        assert_eq!(empty.label, "gemini-20261115-0304");
        assert!(!empty.generated);
        assert!(empty.warning.unwrap().contains("keinen Namen"));
    }
}
