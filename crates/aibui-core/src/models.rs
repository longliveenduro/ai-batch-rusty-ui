//! Eingebaute Modelltabelle (Stand 18.12.2026), exakt übernommen aus
//! `ai-batch-ui/src/aibui/models.py`.
//!
//! Die Anbieter liefern Preise, Denktiefen und Rangfolge nicht maschinenlesbar
//! über ihre APIs; deshalb liegen sie hier als typsichere Tabelle vor. Eigene
//! Preise aus `conf/prices.toml` überlagern diese Daten zur Laufzeit über
//! [`crate::pricing::PriceBook`].

use std::collections::BTreeMap;

use chrono::NaiveDate;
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
    pub since: Option<NaiveDate>,
    pub tiers: Vec<PriceTier>,
}

/// Ein Eintrag der Modelltabelle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelSpec {
    pub provider: Provider,
    pub name: String,
    pub periods: Vec<PricePeriod>,
    pub efforts: Vec<String>,
    pub best: bool,
    pub retired: bool,
}

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).expect("gültiges konstantes Datum")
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

fn openai_frontier_periods() -> Vec<PricePeriod> {
    vec![PricePeriod {
        since: None,
        tiers: vec![
            PriceTier {
                input: dec!(8),
                output: dec!(40),
                cache: dec!(0.40),
                up_to: Some(272_000),
            },
            PriceTier {
                input: dec!(16),
                output: dec!(60),
                cache: dec!(0.80),
                up_to: None,
            },
        ],
    }]
}

/// Liefert die eingebaute Modelltabelle (Stand 18.12.2026).
pub fn built_in_models() -> Vec<ModelSpec> {
    const GEMINI_4: &[&str] = &["low", "medium", "high"];
    const GEMINI_4_XHIGH: &[&str] = &["low", "medium", "high", "xhigh"];
    const GEMINI_ALL: &[&str] = &["minimal", "low", "medium", "high", "xhigh"];
    const OPENAI_NO_NONE: &[&str] = &["low", "medium", "high", "xhigh", "max"];
    const OPENAI_ALL: &[&str] = &["none", "low", "medium", "high", "xhigh", "max"];
    const CLAUDE_ALL: &[&str] = &["low", "medium", "high", "xhigh", "max"];

    vec![
        // --- Gemini ---
        ModelSpec {
            provider: Provider::Gemini,
            name: "gemini-4-carbon".to_string(),
            periods: gemini_carbon_argon_periods(),
            efforts: efforts(GEMINI_4),
            best: true,
            retired: false,
        },
        ModelSpec {
            provider: Provider::Gemini,
            name: "gemini-4-neon".to_string(),
            periods: vec![PricePeriod {
                since: None,
                tiers: vec![PriceTier {
                    input: dec!(3),
                    output: dec!(15),
                    cache: dec!(0.15),
                    up_to: None,
                }],
            }],
            efforts: efforts(GEMINI_4_XHIGH),
            best: false,
            retired: false,
        },
        ModelSpec {
            provider: Provider::Gemini,
            name: "gemini-helium".to_string(),
            periods: gemini_helium_hydrogen_periods(),
            efforts: efforts(GEMINI_ALL),
            best: false,
            retired: false,
        },
        ModelSpec {
            provider: Provider::Gemini,
            name: "gemini-4-hydrogen".to_string(),
            periods: gemini_helium_hydrogen_periods(),
            efforts: efforts(GEMINI_4_XHIGH),
            best: false,
            retired: false,
        },
        ModelSpec {
            provider: Provider::Gemini,
            name: "gemini-4-argon".to_string(),
            periods: gemini_carbon_argon_periods(),
            efforts: efforts(GEMINI_4),
            best: false,
            retired: true,
        },
        // --- OpenAI ---
        ModelSpec {
            provider: Provider::OpenAi,
            name: "gpt-6-astra".to_string(),
            periods: vec![PricePeriod {
                since: None,
                tiers: vec![
                    PriceTier {
                        input: dec!(10),
                        output: dec!(50),
                        cache: dec!(1),
                        up_to: Some(272_000),
                    },
                    PriceTier {
                        input: dec!(20),
                        output: dec!(75),
                        cache: dec!(2),
                        up_to: None,
                    },
                ],
            }],
            efforts: efforts(OPENAI_NO_NONE),
            best: false,
            retired: false,
        },
        ModelSpec {
            provider: Provider::OpenAi,
            name: "gpt-6.3-astra".to_string(),
            periods: openai_frontier_periods(),
            efforts: efforts(OPENAI_NO_NONE),
            best: true,
            retired: false,
        },
        ModelSpec {
            provider: Provider::OpenAi,
            name: "gpt-6.2-sol".to_string(),
            periods: vec![PricePeriod {
                since: None,
                tiers: vec![
                    PriceTier {
                        input: dec!(2),
                        output: dec!(10),
                        cache: dec!(0.10),
                        up_to: Some(272_000),
                    },
                    PriceTier {
                        input: dec!(4),
                        output: dec!(15),
                        cache: dec!(0.20),
                        up_to: None,
                    },
                ],
            }],
            efforts: efforts(OPENAI_NO_NONE),
            best: false,
            retired: false,
        },
        ModelSpec {
            provider: Provider::OpenAi,
            name: "gpt-6.1-terra".to_string(),
            periods: vec![PricePeriod {
                since: None,
                tiers: vec![
                    PriceTier {
                        input: dec!(1),
                        output: dec!(5),
                        cache: dec!(0.05),
                        up_to: Some(272_000),
                    },
                    PriceTier {
                        input: dec!(2),
                        output: dec!(7.50),
                        cache: dec!(0.10),
                        up_to: None,
                    },
                ],
            }],
            efforts: efforts(OPENAI_ALL),
            best: false,
            retired: false,
        },
        ModelSpec {
            provider: Provider::OpenAi,
            name: "gpt-6-luna".to_string(),
            periods: vec![PricePeriod {
                since: None,
                tiers: vec![
                    PriceTier {
                        input: dec!(0.10),
                        output: dec!(0.50),
                        cache: dec!(0.01),
                        up_to: Some(272_000),
                    },
                    PriceTier {
                        input: dec!(0.20),
                        output: dec!(0.75),
                        cache: dec!(0.02),
                        up_to: None,
                    },
                ],
            }],
            efforts: efforts(OPENAI_ALL),
            best: false,
            retired: false,
        },
        ModelSpec {
            provider: Provider::OpenAi,
            name: "gpt-6.2-astra".to_string(),
            periods: openai_frontier_periods(),
            efforts: efforts(OPENAI_NO_NONE),
            best: false,
            retired: true,
        },
        // --- Claude ---
        ModelSpec {
            provider: Provider::Claude,
            name: "claude-fable-5-2".to_string(),
            periods: vec![PricePeriod {
                since: None,
                tiers: vec![PriceTier {
                    input: dec!(8),
                    output: dec!(40),
                    cache: dec!(0.20),
                    up_to: None,
                }],
            }],
            efforts: efforts(CLAUDE_ALL),
            best: true,
            retired: false,
        },
        ModelSpec {
            provider: Provider::Claude,
            name: "claude-opus-5-5".to_string(),
            periods: vec![PricePeriod {
                since: None,
                tiers: vec![PriceTier {
                    input: dec!(4),
                    output: dec!(20),
                    cache: dec!(0.20),
                    up_to: None,
                }],
            }],
            efforts: efforts(CLAUDE_ALL),
            best: false,
            retired: false,
        },
        ModelSpec {
            provider: Provider::Claude,
            name: "claude-sonnet-5-5".to_string(),
            periods: vec![PricePeriod {
                since: None,
                tiers: vec![PriceTier {
                    input: dec!(2),
                    output: dec!(10),
                    cache: dec!(0.10),
                    up_to: None,
                }],
            }],
            efforts: efforts(CLAUDE_ALL),
            best: false,
            retired: false,
        },
        ModelSpec {
            provider: Provider::Claude,
            name: "claude-haiku-5-5".to_string(),
            periods: vec![PricePeriod {
                since: None,
                tiers: vec![
                    PriceTier {
                        input: dec!(0.10),
                        output: dec!(0.50),
                        cache: dec!(0.01),
                        up_to: Some(100_000),
                    },
                    PriceTier {
                        input: dec!(0.50),
                        output: dec!(2.50),
                        cache: dec!(0.05),
                        up_to: None,
                    },
                ],
            }],
            efforts: efforts(CLAUDE_ALL),
            best: false,
            retired: false,
        },
    ]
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
}
