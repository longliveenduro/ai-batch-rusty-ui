//! Parser für `conf/prices.toml` (kompatibel zu `ai-batch-ui/src/aibui/pricefile.py`).
//!
//! Ein Fehler macht nur das betroffene Modell ungültig (die eingebauten Preise
//! gelten weiter). Ein Syntaxfehler im TOML macht die gesamte Datei ungültig,
//! die App läuft jedoch ohne Absturz weiter.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::str::FromStr;

use jiff::civil::Date;
use rust_decimal::Decimal;
use toml::Value;

use crate::models::{PricePeriod, PriceTier};
use crate::provider::Provider;

type PriceTriple = (Decimal, Decimal, Decimal);
type TierMap = BTreeMap<Option<u64>, PriceTriple>;
type DayTierMap = BTreeMap<Option<Date>, TierMap>;

const REQUIRED_KEYS: &[&str] = &["provider", "model", "input", "output", "cache"];
const OPTIONAL_KEYS: &[&str] = &["from", "up_to"];

/// Ergebnis des Einlesens von `prices.toml`.
#[derive(Debug, Clone, Default)]
pub struct PriceFileResult {
    pub overrides: BTreeMap<Provider, BTreeMap<String, Vec<PricePeriod>>>,
    pub problems: Vec<String>,
}

/// Liest eine optionale Preisdatei vom Dateisystem.
///
/// Fehlt die Datei, wird ein leeres Ergebnis ohne Probleme zurückgegeben.
pub fn read_price_file(path: &Path) -> PriceFileResult {
    let label = match (path.parent().and_then(|p| p.file_name()), path.file_name()) {
        (Some(parent), Some(file)) => {
            format!("{}/{}", parent.to_string_lossy(), file.to_string_lossy())
        }
        (_, Some(file)) => file.to_string_lossy().to_string(),
        _ => "prices.toml".to_string(),
    };

    match std::fs::read_to_string(path) {
        Ok(content) => parse_price_toml(&content, &label),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => PriceFileResult::default(),
        Err(err) => PriceFileResult {
            overrides: BTreeMap::new(),
            problems: vec![format!(
                "{label} lässt sich nicht lesen ({err}). Es gelten die eingebauten Preise."
            )],
        },
    }
}

type ModelDayTiers = BTreeMap<(Provider, String), DayTierMap>;
type ModelErrors = BTreeMap<(Provider, String), String>;
type OverrideMap = BTreeMap<Provider, BTreeMap<String, Vec<PricePeriod>>>;

/// Parst den Inhalt einer `prices.toml`-Datei.
pub fn parse_price_toml(content: &str, label: &str) -> PriceFileResult {
    let root: Value = match toml::from_str(content) {
        Ok(value) => value,
        Err(err) => {
            return PriceFileResult {
                overrides: BTreeMap::new(),
                problems: vec![format!(
                    "{label} lässt sich nicht lesen ({err}). Es gelten die eingebauten Preise."
                )],
            };
        }
    };

    let Some(table) = root.as_table() else {
        return PriceFileResult {
            overrides: BTreeMap::new(),
            problems: vec![format!(
                "{label}: Unerwartetes TOML-Format. Es gelten die eingebauten Preise."
            )],
        };
    };

    let mut problems = Vec::new();
    validate_top_level_keys(table, label, &mut problems);

    let Some(entries) = extract_price_array(table, label, &mut problems) else {
        return PriceFileResult {
            overrides: BTreeMap::new(),
            problems,
        };
    };

    let (found, bad, skipped) = index_price_entries(entries, label);
    let (overrides, failed) = build_model_overrides(found, &bad);

    problems.extend(skipped);
    for ((provider, model), reason) in bad.into_iter().chain(failed) {
        problems.push(format!(
            "{label}, {} „{model}“: {reason}. Die Preise dieses Modells aus der Datei gelten nicht.",
            provider.display_name()
        ));
    }

    PriceFileResult {
        overrides,
        problems,
    }
}

fn validate_top_level_keys(
    table: &toml::map::Map<String, Value>,
    label: &str,
    problems: &mut Vec<String>,
) {
    for key in table.keys() {
        if key != "price" {
            problems.push(format!(
                "{label}: Unbekannter Abschnitt „{key}“, erlaubt sind nur Einträge [[price]]."
            ));
        }
    }
}

fn extract_price_array<'a>(
    table: &'a toml::map::Map<String, Value>,
    label: &str,
    problems: &mut Vec<String>,
) -> Option<&'a [Value]> {
    match table.get("price") {
        None => None,
        Some(Value::Array(items)) => Some(items.as_slice()),
        Some(_) => {
            problems.push(format!(
                "{label}: „price“ muss mit doppelten eckigen Klammern stehen: [[price]]."
            ));
            None
        }
    }
}

fn index_price_entries(
    entries: &[Value],
    label: &str,
) -> (ModelDayTiers, ModelErrors, Vec<String>) {
    let mut found: ModelDayTiers = BTreeMap::new();
    let mut bad: ModelErrors = BTreeMap::new();
    let mut skipped: Vec<String> = Vec::new();

    for (idx, raw) in entries.iter().enumerate() {
        record_price_entry(raw, idx + 1, label, &mut found, &mut bad, &mut skipped);
    }
    (found, bad, skipped)
}

fn record_price_entry(
    raw: &Value,
    entry_num: usize,
    label: &str,
    found: &mut ModelDayTiers,
    bad: &mut ModelErrors,
    skipped: &mut Vec<String>,
) {
    match parse_entry(raw) {
        Ok((provider, model, since, limit, prices)) => {
            let tiers = found
                .entry((provider, model.clone()))
                .or_default()
                .entry(since)
                .or_default();
            if let std::collections::btree_map::Entry::Vacant(slot) = tiers.entry(limit) {
                slot.insert(prices);
            } else {
                bad.entry((provider, model)).or_insert_with(|| {
                    format!("Eintrag {entry_num}: zwei Einträge mit demselben from und up_to")
                });
            }
        }
        Err(reason) => {
            if let Some(who) = extract_who(raw) {
                bad.entry(who)
                    .or_insert_with(|| format!("Eintrag {entry_num}: {reason}"));
            } else {
                skipped.push(format!(
                    "{label}, Eintrag {entry_num}: {reason}. Der Eintrag gilt nicht."
                ));
            }
        }
    }
}

fn build_model_overrides(found: ModelDayTiers, bad: &ModelErrors) -> (OverrideMap, ModelErrors) {
    let mut overrides: OverrideMap = BTreeMap::new();
    let mut failed: ModelErrors = BTreeMap::new();

    for ((provider, model), by_day) in found {
        if bad.contains_key(&(provider, model.clone())) {
            continue;
        }
        match assemble_periods(by_day) {
            Ok(periods) => {
                overrides
                    .entry(provider)
                    .or_default()
                    .insert(model, periods);
            }
            Err(reason) => {
                failed.insert((provider, model), reason);
            }
        }
    }
    (overrides, failed)
}

fn parse_provider(value: &Value) -> Result<Provider, String> {
    let raw = value
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    match raw.as_str() {
        "gemini" => Ok(Provider::Gemini),
        "openai" => Ok(Provider::OpenAi),
        "claude" => Ok(Provider::Claude),
        _ => Err("provider muss Gemini, OpenAI oder Claude sein".to_string()),
    }
}

fn parse_model_name(value: &Value) -> Result<String, String> {
    let raw = value
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let name = raw.strip_prefix("models/").unwrap_or(&raw);
    if name.is_empty() || name.chars().any(char::is_whitespace) {
        return Err("model muss ein Modellname ohne Leerzeichen sein".to_string());
    }
    Ok(name.to_string())
}

fn parse_price(value: &Value, key: &str) -> Result<Decimal, String> {
    match value {
        Value::Integer(i) if *i >= 0 => Ok(Decimal::from(*i)),
        Value::Float(f) if f.is_finite() && *f >= 0.0 => {
            Decimal::from_str(&f.to_string()).map_err(|_| format!("{key} muss eine Zahl ab 0 sein"))
        }
        _ => Err(format!("{key} muss eine Zahl ab 0 sein")),
    }
}

fn parse_limit(value: &Value) -> Result<u64, String> {
    match value {
        Value::Integer(i) if *i > 0 => Ok(*i as u64),
        _ => Err("up_to muss eine ganze Zahl über 0 sein (Token)".to_string()),
    }
}

fn parse_toml_date(dt: &toml::value::Datetime) -> Result<Date, String> {
    let date_part = dt
        .date
        .ok_or_else(|| "from muss ein Datum sein (zum Beispiel 2026-12-01)".to_string())?;
    let year = i16::try_from(date_part.year)
        .map_err(|_| "from muss ein gültiges Datum sein".to_string())?;
    let month = i8::try_from(date_part.month)
        .map_err(|_| "from muss ein gültiges Datum sein".to_string())?;
    let day =
        i8::try_from(date_part.day).map_err(|_| "from muss ein gültiges Datum sein".to_string())?;
    Date::new(year, month, day).map_err(|_| "from muss ein gültiges Datum sein".to_string())
}

fn parse_day(value: &Value) -> Result<Date, String> {
    match value {
        Value::Datetime(dt) => parse_toml_date(dt),
        Value::String(s) => Date::strptime("%Y-%m-%d", s.trim())
            .map_err(|_| "from muss ein Datum sein (zum Beispiel 2026-12-01)".to_string()),
        _ => Err("from muss ein Datum sein (zum Beispiel 2026-12-01)".to_string()),
    }
}

fn validate_keys(raw: &toml::map::Map<String, Value>) -> Result<(), String> {
    let allowed: BTreeSet<&str> = REQUIRED_KEYS
        .iter()
        .chain(OPTIONAL_KEYS.iter())
        .copied()
        .collect();
    let unknown: Vec<&str> = raw
        .keys()
        .filter(|k| !allowed.contains(k.as_str()))
        .map(String::as_str)
        .collect();
    if !unknown.is_empty() {
        return Err(format!("unbekannter Schlüssel: {}", unknown.join(", ")));
    }
    let missing: Vec<&str> = REQUIRED_KEYS
        .iter()
        .copied()
        .filter(|k| !raw.contains_key(*k))
        .collect();
    if !missing.is_empty() {
        let verb = if missing.len() == 1 {
            "fehlt"
        } else {
            "fehlen"
        };
        return Err(format!("{} {verb}", missing.join(", ")));
    }
    Ok(())
}

type ParsedEntry = (
    Provider,
    String,
    Option<Date>,
    Option<u64>,
    (Decimal, Decimal, Decimal),
);

fn parse_entry(raw: &Value) -> Result<ParsedEntry, String> {
    let table = raw
        .as_table()
        .ok_or_else(|| "kein Eintrag [[price]]".to_string())?;
    validate_keys(table)?;
    let input = parse_price(&table["input"], "input")?;
    let output = parse_price(&table["output"], "output")?;
    let cache = parse_price(&table["cache"], "cache")?;
    let since = match table.get("from") {
        Some(v) => Some(parse_day(v)?),
        None => None,
    };
    let limit = match table.get("up_to") {
        Some(v) => Some(parse_limit(v)?),
        None => None,
    };
    let provider = parse_provider(&table["provider"])?;
    let model = parse_model_name(&table["model"])?;
    Ok((provider, model, since, limit, (input, output, cache)))
}

fn extract_who(raw: &Value) -> Option<(Provider, String)> {
    let table = raw.as_table()?;
    let provider = parse_provider(table.get("provider")?).ok()?;
    let model = parse_model_name(table.get("model")?).ok()?;
    Some((provider, model))
}

fn assemble_periods(by_day: DayTierMap) -> Result<Vec<PricePeriod>, String> {
    if !by_day.contains_key(&None) {
        return Err("der erste Preisstand muss ohne from stehen (er gilt von jeher)".to_string());
    }

    let mut days: Vec<Option<Date>> = by_day.keys().copied().collect();
    days.sort_by_key(|d| (d.is_some(), *d));

    let mut periods = Vec::with_capacity(days.len());
    for since in days {
        let tier_map = &by_day[&since];
        if !tier_map.contains_key(&None) {
            let detail = since
                .map(|d| format!(" (Preisstand ab {})", d.strftime("%d.%m.%Y")))
                .unwrap_or_default();
            return Err(format!(
                "die letzte Stufe braucht einen Eintrag ohne up_to{detail}"
            ));
        }

        let mut limits: Vec<Option<u64>> = tier_map.keys().copied().collect();
        limits.sort_by_key(|l| (l.is_none(), l.unwrap_or(0)));

        let tiers = limits
            .into_iter()
            .map(|limit| {
                let (input, output, cache) = tier_map[&limit];
                PriceTier {
                    input,
                    output,
                    cache,
                    up_to: limit,
                }
            })
            .collect();

        periods.push(PricePeriod { since, tiers });
    }

    Ok(periods)
}

#[cfg(test)]
mod tests {
    use rust_decimal_macros::dec;

    use super::*;

    #[test]
    fn parses_valid_tiered_and_dated_price_file() {
        let toml = r#"
[[price]]
provider = "Gemini"
model = "models/gemini-4-neon"
input = 3.5
output = 16
cache = 0.20

[[price]]
provider = "OpenAI"
model = "custom-model"
input = 2
output = 10
cache = 0.1
up_to = 100000

[[price]]
provider = "OpenAI"
model = "custom-model"
input = 4
output = 15
cache = 0.2

[[price]]
provider = "OpenAI"
model = "custom-model"
from = 2027-01-01
input = 1.5
output = 8
cache = 0.08
"#;
        let res = parse_price_toml(toml, "conf/prices.toml");
        assert!(res.problems.is_empty(), "Probleme: {:?}", res.problems);
        assert_eq!(
            res.overrides[&Provider::Gemini]["gemini-4-neon"][0].tiers[0].input,
            dec!(3.5)
        );
        let custom = &res.overrides[&Provider::OpenAi]["custom-model"];
        assert_eq!(custom.len(), 2);
        assert_eq!(custom[0].tiers.len(), 2);
        assert_eq!(custom[0].tiers[0].up_to, Some(100_000));
        assert_eq!(custom[0].tiers[1].up_to, None);
        assert_eq!(custom[1].since, Some(Date::constant(2027, 1, 1)));
    }

    #[test]
    fn parses_string_dates_rejects_invalid_dates_and_formats_german_error() {
        let toml = r#"
[[price]]
provider = "Gemini"
model = "string-date-model"
input = 1
output = 2
cache = 0.1

[[price]]
provider = "Gemini"
model = "string-date-model"
from = "2027-02-01"
input = 2
output = 4
cache = 0.2

[[price]]
provider = "Gemini"
model = "invalid-calendar-date"
from = "2027-02-30"
input = 1
output = 2
cache = 0.1

[[price]]
provider = "Gemini"
model = "timestamp-not-date"
from = "2027-02-01T10:00:00"
input = 1
output = 2
cache = 0.1

[[price]]
provider = "OpenAI"
model = "missing-open-tier"
input = 1
output = 2
cache = 0.1

[[price]]
provider = "OpenAI"
model = "missing-open-tier"
from = 2026-12-01
input = 1
output = 2
cache = 0.1
up_to = 100000
"#;
        let res = parse_price_toml(toml, "conf/prices.toml");
        assert_eq!(
            res.overrides[&Provider::Gemini]["string-date-model"][1].since,
            Some(Date::constant(2027, 2, 1))
        );
        assert!(!res.overrides[&Provider::Gemini].contains_key("invalid-calendar-date"));
        assert!(!res.overrides[&Provider::Gemini].contains_key("timestamp-not-date"));
        assert!(
            res.problems
                .iter()
                .any(|p| p.contains("(Preisstand ab 01.12.2026)")),
            "Probleme: {:?}",
            res.problems
        );
        assert_eq!(res.problems.len(), 3);
    }

    #[test]
    fn isolates_invalid_model_without_breaking_other_entries() {
        let toml = r#"
unknown_section = true

[[price]]
provider = "Gemini"
model = "valid-model"
input = 1
output = 5
cache = 0.1

[[price]]
provider = "Claude"
model = "broken-model"
from = "2026-12-01"
input = 2
output = 10
cache = 0.1

[[price]]
provider = "Gemini"
model = "bad-key"
input = 1
output = 5
cache = 0.1
typo = 123
"#;
        let res = parse_price_toml(toml, "conf/prices.toml");
        assert!(res.overrides[&Provider::Gemini].contains_key("valid-model"));
        assert!(!res.overrides.contains_key(&Provider::Claude));
        assert!(!res.overrides[&Provider::Gemini].contains_key("bad-key"));
        assert_eq!(res.problems.len(), 3);
    }

    #[test]
    fn rejects_syntax_error_gracefully() {
        let res = parse_price_toml("[[price]\nkaputt", "conf/prices.toml");
        assert!(res.overrides.is_empty());
        assert_eq!(res.problems.len(), 1);
    }
}
