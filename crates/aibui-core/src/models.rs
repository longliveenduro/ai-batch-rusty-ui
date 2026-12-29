//! Eingebaute Modelltabelle (Stand 18.12.2026), exakt übernommen aus
//! `ai-batch-ui/src/aibui/models.py`.
//!
//! Die Anbieter liefern Preise, Denktiefen und Rangfolge nicht maschinenlesbar
//! über ihre APIs; deshalb liegen sie hier als typsichere Tabelle vor. Eigene
//! Preise aus `conf/prices.toml` überlagern diese Daten zur Laufzeit über
//! [`crate::pricing::PriceBook`].

use std::collections::BTreeMap;

use jiff::civil::Date;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::{Deserialize, Serialize};

use crate::provider::Provider;

/// Datum des letzten Abgleichs der Preise mit den Anbieter-Seiten.
pub const PRICES_AS_OF: (i32, u32, u32) = (2026, 12, 18);

/// Datum des letzten Abgleichs der Denktiefen mit den Anbieter-Seiten.
pub const EFFORTS_AS_OF: (i32, u32, u32) = (2026, 12, 18);

/// Maximale Anzahl auswählbarer Modelle je Anbieter in der eingebauten Tabelle.
pub const MAX_MODELS_PER_PROVIDER: usize = 5;

/// Eine Preisstufe in USD je 1 Mio. Token im Standardtarif (Batch = × 0,5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceTier {
    #[serde(with = "rust_decimal::serde::str")]
    pub input: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub output: Decimal,
    #[serde(with = "rust_decimal::serde::str")]
    pub cache: Decimal,
    /// Prompt-Obergrenze in Token; `None` bedeutet letzte, offene Stufe.
    pub up_to: Option<u64>,
}

/// Ein Preisstand ab `since` (`None` = gilt von jeher bis zum nächsten Stand).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PricePeriod {
    pub since: Option<Date>,
    pub tiers: Vec<PriceTier>,
}

/// Ein Eintrag der Modelltabelle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelSpec {
    pub provider: Provider,
    pub name: String,
    pub periods: Vec<PricePeriod>,
    pub efforts: Vec<String>,
    /// Bevorzugte Standard-Denktiefe in der UI (`None` = „Standard“ / Anbieter-Vorgabe).
    #[serde(default)]
    pub default_effort: Option<String>,
    pub best: bool,
    pub retired: bool,
}

const fn d(y: i16, m: i8, day: i8) -> Date {
    Date::constant(y, m, day)
}

fn efforts(levels: &[&str]) -> Vec<String> {
    levels.iter().map(|s| (*s).to_string()).collect()
}

fn gemini_carbon_argon_periods() -> Vec<PricePeriod> {
    vec![
        PricePeriod {
            since: None,
            tiers: vec![PriceTier {
                input: dec!(2),
                output: dec!(10),
                cache: dec!(0.10),
                up_to: None,
            }],
        },
        PricePeriod {
            since: Some(d(2026, 12, 1)),
            tiers: vec![PriceTier {
                input: dec!(4),
                output: dec!(20),
                cache: dec!(0.20),
                up_to: None,
            }],
        },
    ]
}

fn gemini_helium_hydrogen_periods() -> Vec<PricePeriod> {
    vec![PricePeriod {
        since: None,
        tiers: vec![PriceTier {
            input: dec!(1.50),
            output: dec!(7.50),
            cache: dec!(0.075),
            up_to: None,
        }],
    }]
}

fn two_tier_period(
    low: (Decimal, Decimal, Decimal, u64),
    high: (Decimal, Decimal, Decimal),
) -> Vec<PricePeriod> {
    vec![PricePeriod {
        since: None,
        tiers: vec![
            PriceTier {
                input: low.0,
                output: low.1,
                cache: low.2,
                up_to: Some(low.3),
            },
            PriceTier {
                input: high.0,
                output: high.1,
                cache: high.2,
                up_to: None,
            },
        ],
    }]
}

fn single_tier_period(input: Decimal, output: Decimal, cache: Decimal) -> Vec<PricePeriod> {
    vec![PricePeriod {
        since: None,
        tiers: vec![PriceTier {
            input,
            output,
            cache,
            up_to: None,
        }],
    }]
}

fn openai_frontier_periods() -> Vec<PricePeriod> {
    two_tier_period(
        (dec!(8), dec!(40), dec!(0.40), 272_000),
        (dec!(16), dec!(60), dec!(0.80)),
    )
}

fn gemini_models() -> Vec<ModelSpec> {
    const GEMINI_4: &[&str] = &["low", "medium", "high"];
    const GEMINI_4_XHIGH: &[&str] = &["low", "medium", "high", "xhigh"];
    const GEMINI_ALL: &[&str] = &["minimal", "low", "medium", "high", "xhigh"];

    vec![
        ModelSpec {
            provider: Provider::Gemini,
            name: "gemini-4-carbon".to_string(),
            periods: gemini_carbon_argon_periods(),
            efforts: efforts(GEMINI_4),
            // Googles API-Vorgabe für Carbon ist `medium`; die UI startet bewusst auf `high`.
            default_effort: Some("high".to_string()),
            best: true,
            retired: false,
        },
        ModelSpec {
            provider: Provider::Gemini,
            name: "gemini-4-neon".to_string(),
            periods: single_tier_period(dec!(3), dec!(15), dec!(0.15)),
            efforts: efforts(GEMINI_4_XHIGH),
            default_effort: None,
            best: false,
            retired: false,
        },
        ModelSpec {
            provider: Provider::Gemini,
            name: "gemini-helium".to_string(),
            periods: gemini_helium_hydrogen_periods(),
            efforts: efforts(GEMINI_ALL),
            default_effort: None,
            best: false,
            retired: false,
        },
        ModelSpec {
            provider: Provider::Gemini,
            name: "gemini-4-hydrogen".to_string(),
            periods: gemini_helium_hydrogen_periods(),
            efforts: efforts(GEMINI_4_XHIGH),
            default_effort: None,
            best: false,
            retired: false,
        },
        ModelSpec {
            provider: Provider::Gemini,
            name: "gemini-4-argon".to_string(),
            periods: gemini_carbon_argon_periods(),
            efforts: efforts(GEMINI_4),
            default_effort: None,
            best: false,
            retired: true,
        },
    ]
}

fn openai_models() -> Vec<ModelSpec> {
    const OPENAI_NO_NONE: &[&str] = &["low", "medium", "high", "xhigh", "max"];
    const OPENAI_ALL: &[&str] = &["none", "low", "medium", "high", "xhigh", "max"];

    vec![
        ModelSpec {
            provider: Provider::OpenAi,
            name: "gpt-6-astra".to_string(),
            periods: two_tier_period(
                (dec!(10), dec!(50), dec!(1), 272_000),
                (dec!(20), dec!(75), dec!(2)),
            ),
            efforts: efforts(OPENAI_NO_NONE),
            default_effort: None,
            best: false,
            retired: false,
        },
        ModelSpec {
            provider: Provider::OpenAi,
            name: "gpt-6.3-astra".to_string(),
            periods: openai_frontier_periods(),
            efforts: efforts(OPENAI_NO_NONE),
            default_effort: None,
            best: true,
            retired: false,
        },
        ModelSpec {
            provider: Provider::OpenAi,
            name: "gpt-6.2-sol".to_string(),
            periods: two_tier_period(
                (dec!(2), dec!(10), dec!(0.10), 272_000),
                (dec!(4), dec!(15), dec!(0.20)),
            ),
            efforts: efforts(OPENAI_NO_NONE),
            default_effort: None,
            best: false,
            retired: false,
        },
        ModelSpec {
            provider: Provider::OpenAi,
            name: "gpt-6.1-terra".to_string(),
            periods: two_tier_period(
                (dec!(1), dec!(5), dec!(0.05), 272_000),
                (dec!(2), dec!(7.50), dec!(0.10)),
            ),
            efforts: efforts(OPENAI_ALL),
            default_effort: None,
            best: false,
            retired: false,
        },
        ModelSpec {
            provider: Provider::OpenAi,
            name: "gpt-6-luna".to_string(),
            periods: two_tier_period(
                (dec!(0.10), dec!(0.50), dec!(0.01), 272_000),
                (dec!(0.20), dec!(0.75), dec!(0.02)),
            ),
            efforts: efforts(OPENAI_ALL),
            default_effort: None,
            best: false,
            retired: false,
        },
        ModelSpec {
            provider: Provider::OpenAi,
            name: "gpt-6.2-astra".to_string(),
            periods: openai_frontier_periods(),
            efforts: efforts(OPENAI_NO_NONE),
            default_effort: None,
            best: false,
            retired: true,
        },
    ]
}

fn claude_models() -> Vec<ModelSpec> {
    const CLAUDE_ALL: &[&str] = &["low", "medium", "high", "xhigh", "max"];

    vec![
        ModelSpec {
            provider: Provider::Claude,
            name: "claude-fable-5-2".to_string(),
            periods: single_tier_period(dec!(8), dec!(40), dec!(0.20)),
            efforts: efforts(CLAUDE_ALL),
            default_effort: None,
            best: true,
            retired: false,
        },
        ModelSpec {
            provider: Provider::Claude,
            name: "claude-opus-5-5".to_string(),
            periods: single_tier_period(dec!(4), dec!(20), dec!(0.20)),
            efforts: efforts(CLAUDE_ALL),
            default_effort: None,
            best: false,
            retired: false,
        },
        ModelSpec {
            provider: Provider::Claude,
            name: "claude-sonnet-5-5".to_string(),
            periods: single_tier_period(dec!(2), dec!(10), dec!(0.10)),
            efforts: efforts(CLAUDE_ALL),
            default_effort: None,
            best: false,
            retired: false,
        },
        ModelSpec {
            provider: Provider::Claude,
            name: "claude-haiku-5-5".to_string(),
            periods: two_tier_period(
                (dec!(0.10), dec!(0.50), dec!(0.01), 100_000),
                (dec!(0.50), dec!(2.50), dec!(0.05)),
            ),
            efforts: efforts(CLAUDE_ALL),
            default_effort: None,
            best: false,
            retired: false,
        },
    ]
}

/// Liefert die eingebaute Modelltabelle (Stand 18.12.2026).
pub fn built_in_models() -> Vec<ModelSpec> {
    let mut models = gemini_models();
    models.extend(openai_models());
    models.extend(claude_models());
    models
}

/// Name des empfohlenen (`best && !retired`) Modells eines Anbieters.
pub fn best_model(provider: Provider) -> Option<String> {
    built_in_models()
        .into_iter()
        .find(|m| m.provider == provider && m.best && !m.retired)
        .map(|m| m.name)
}

/// Alle auswählbaren (`!retired`) Modelle eines Anbieters in Tabellenreihenfolge.
pub fn selectable_models(provider: Provider) -> Vec<ModelSpec> {
    built_in_models()
        .into_iter()
        .filter(|m| m.provider == provider && !m.retired)
        .collect()
}

/// Prüft, ob der Modellname zur Gemini-4-Familie gehört (inkl. `gemini-helium`),
/// für die ab 12.01.2027 kostenpflichtige Cache-Schreibvorgänge (1,25×) gelten.
pub fn is_gemini_4_family(model: &str) -> bool {
    let trimmed = model.trim();
    let name = trimmed.strip_prefix("models/").unwrap_or(trimmed);
    name.starts_with("gemini-4") || name.starts_with("gemini-helium")
}

/// Findet den kanonischen Modellnamen in einer Tabelle.
///
/// Akzeptiert Groß-/Kleinschreibung, einen `models/`-Präfix und angehängte
/// Datumsstände (z. B. `gpt-6-astra-2026-09-01` -> `gpt-6-astra`).
/// Varianten mit Textsuffix (z. B. `gpt-6-astra-pro`) gelten als anderes Modell.
pub fn find_model_in(models: &BTreeMap<String, ModelSpec>, raw_name: &str) -> Option<String> {
    let lower = raw_name.trim().to_ascii_lowercase();
    let normalized = lower.strip_prefix("models/").unwrap_or(&lower);

    let mut keys: Vec<&String> = models.keys().collect();
    keys.sort_by_key(|k| std::cmp::Reverse(k.len()));

    for known in keys {
        if normalized == known.as_str() {
            return Some(known.clone());
        }
        if let Some(rest) = normalized.strip_prefix(known.as_str())
            && let Some(after_dash) = rest.strip_prefix('-')
            && after_dash
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit())
        {
            return Some(known.clone());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_provider_has_exactly_one_best_selectable_model_within_limit() {
        for provider in Provider::ALL {
            let all: Vec<_> = built_in_models()
                .into_iter()
                .filter(|m| m.provider == provider)
                .collect();
            let selectable: Vec<_> = all.iter().filter(|m| !m.retired).collect();
            assert!(
                selectable.len() <= MAX_MODELS_PER_PROVIDER,
                "Zu viele aktive Modelle für {provider:?}"
            );
            let best_count = all.iter().filter(|m| m.best).count();
            assert_eq!(best_count, 1, "Genau ein bestes Modell für {provider:?}");
            assert!(
                all.iter().filter(|m| m.retired).all(|m| !m.best),
                "Abgelöste Modelle dürfen nicht best=true sein"
            );
        }
    }

    #[test]
    fn find_model_handles_prefix_case_and_date_suffix() {
        let map: BTreeMap<String, ModelSpec> = built_in_models()
            .into_iter()
            .filter(|m| m.provider == Provider::OpenAi)
            .map(|m| (m.name.clone(), m))
            .collect();

        assert_eq!(
            find_model_in(&map, "models/GPT-6-ASTRA-2026-09-01"),
            Some("gpt-6-astra".to_string())
        );
        assert_eq!(find_model_in(&map, "gpt-6-astra-pro"), None);
        assert_eq!(
            find_model_in(&map, "gpt-6.2-astra"),
            Some("gpt-6.2-astra".to_string())
        );
    }

    #[test]
    fn gemini_4_carbon_defaults_to_high_and_all_defaults_are_valid_efforts() {
        for model in built_in_models() {
            if model.name == "gemini-4-carbon" {
                assert_eq!(model.default_effort.as_deref(), Some("high"));
            } else {
                assert_eq!(
                    model.default_effort, None,
                    "Unerwartete Standard-Denktiefe für {}",
                    model.name
                );
            }
            if let Some(ref level) = model.default_effort {
                assert!(
                    model.efforts.contains(level),
                    "default_effort {level} fehlt in efforts von {}",
                    model.name
                );
            }
        }
    }

    #[test]
    fn price_period_since_roundtrips_iso_date_and_null_in_json() {
        let dated = PricePeriod {
            since: Some(Date::constant(2026, 12, 1)),
            tiers: vec![PriceTier {
                input: dec!(4),
                output: dec!(20),
                cache: dec!(0.20),
                up_to: None,
            }],
        };
        let json = serde_json::to_value(&dated).unwrap();
        assert_eq!(json["since"], "2026-12-01");
        assert_eq!(serde_json::from_value::<PricePeriod>(json).unwrap(), dated);

        let initial = PricePeriod {
            since: None,
            tiers: dated.tiers,
        };
        let json_null = serde_json::to_value(&initial).unwrap();
        assert!(json_null["since"].is_null());
        assert_eq!(
            serde_json::from_value::<PricePeriod>(json_null).unwrap(),
            initial
        );
    }

    #[test]
    fn identifies_gemini_4_family_models() {
        for model in [
            "gemini-4-carbon",
            "gemini-4-neon",
            "gemini-4-hydrogen",
            "gemini-4-argon",
            "gemini-helium",
            "models/gemini-4-carbon",
            "  models/gemini-helium  ",
        ] {
            assert!(is_gemini_4_family(model), "erwartet Gemini 4: {model}");
        }
        for model in [
            "gemini-3.8-flash",
            "gemini-3.1-pro-preview",
            "models/gemini-2.5-pro",
            "gpt-6.3-astra",
            "claude-sonnet-5-5",
            "",
        ] {
            assert!(!is_gemini_4_family(model), "kein Gemini 4: {model}");
        }
    }
}
