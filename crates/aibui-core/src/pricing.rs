//! Preisbuch, historische Preisstände und Kostenschätzung (analog `pricing.py` & `costs.py`).

use std::collections::{BTreeMap, BTreeSet};

use jiff::ZonedDateTime;
use jiff::civil::Date;
use jiff::fmt::temporal::Pieces;
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use serde::{Deserialize, Serialize};

use crate::models::{
    ModelSpec, PricePeriod, PriceTier, built_in_models, find_model_in, is_gemini_4_family,
};
use crate::pricefile::PriceFileResult;
use crate::provider::{ExecutionMode, Provider, provider_spec};
use crate::records::{JobEntry, JobRow, TokenUsage};

/// Batch-Rabattfaktor (50 % des Standardpreises).
pub const BATCH_FACTOR: Decimal = dec!(0.5);

/// Stichtag, ab dem Google Gemini-4-Cache-Schreibvorgänge (nicht Batch) mit 1,25× berechnet.
pub const GEMINI_PAID_CACHE_WRITES_SINCE: Date = Date::constant(2027, 1, 12);

/// Mindestgröße des Eingabe-Prompts für implizites Gemini-4-Caching.
pub const GEMINI_IMPLICIT_CACHE_MIN_TOKENS: u64 = 4_096;

const MILLION: Decimal = dec!(1_000_000);
const CLAUDE_CACHE_WRITE_5M: Decimal = dec!(1.25);
const CLAUDE_CACHE_WRITE_1H: Decimal = dec!(2);
const GEMINI_CACHE_WRITE_FACTOR: Decimal = dec!(1.25);

fn mode_factor(mode: ExecutionMode) -> Decimal {
    match mode {
        ExecutionMode::Batch => BATCH_FACTOR,
        ExecutionMode::Background | ExecutionMode::LiveChat => Decimal::ONE,
    }
}

fn paid_cache_write_period(mode: ExecutionMode, day: Date) -> bool {
    mode != ExecutionMode::Batch && day >= GEMINI_PAID_CACHE_WRITES_SINCE
}

fn gemini_cache_writes_billed(
    provider: Provider,
    model_key: &str,
    mode: ExecutionMode,
    day: Date,
    cache_enabled: bool,
) -> bool {
    provider == Provider::Gemini
        && cache_enabled
        && is_gemini_4_family(model_key)
        && paid_cache_write_period(mode, day)
}

/// Geltende Preistabelle: eingebaute Modelle überlagert von `conf/prices.toml`.
#[derive(Debug, Clone)]
pub struct PriceBook {
    models: BTreeMap<Provider, BTreeMap<String, ModelSpec>>,
    custom_models: BTreeMap<Provider, BTreeSet<String>>,
    pub problems: Vec<String>,
}

impl PriceBook {
    /// Nur die eingebauten Modelle ohne Überschreibungen.
    pub fn built_in() -> Self {
        Self::from_price_file(PriceFileResult::default())
    }

    /// Baut das Preisbuch aus den eingebauten Modellen plus einer gelesenen `prices.toml`.
    pub fn from_price_file(result: PriceFileResult) -> Self {
        let mut models: BTreeMap<Provider, BTreeMap<String, ModelSpec>> = BTreeMap::new();
        for spec in built_in_models() {
            models
                .entry(spec.provider)
                .or_default()
                .insert(spec.name.clone(), spec);
        }

        let mut custom_models: BTreeMap<Provider, BTreeSet<String>> = BTreeMap::new();
        for (provider, overrides) in result.overrides {
            let entry = models.entry(provider).or_default();
            for (name, periods) in overrides {
                custom_models
                    .entry(provider)
                    .or_default()
                    .insert(name.clone());
                if let Some(existing) = entry.get_mut(&name) {
                    existing.periods = periods;
                } else {
                    entry.insert(
                        name.clone(),
                        ModelSpec {
                            provider,
                            name,
                            periods,
                            efforts: Vec::new(),
                            default_effort: None,
                            best: false,
                            retired: false,
                        },
                    );
                }
            }
        }

        Self {
            models,
            custom_models,
            problems: result.problems,
        }
    }

    pub fn is_custom(&self, provider: Provider, canonical_name: &str) -> bool {
        self.custom_models
            .get(&provider)
            .is_some_and(|set| set.contains(canonical_name))
    }

    pub fn find_model(&self, provider: Provider, raw_name: &str) -> Option<String> {
        let map = self.models.get(&provider)?;
        find_model_in(map, raw_name)
    }

    pub fn get_model(&self, provider: Provider, canonical_name: &str) -> Option<&ModelSpec> {
        self.models.get(&provider)?.get(canonical_name)
    }

    /// Auswählbare Modelle eines Anbieters, teuerstes (Ausgabepreis Stufe 1) zuerst.
    pub fn selectable_models(&self, provider: Provider, on_day: Date) -> Vec<ModelSpec> {
        let Some(map) = self.models.get(&provider) else {
            return Vec::new();
        };
        let mut list: Vec<ModelSpec> = map.values().filter(|m| !m.retired).cloned().collect();
        list.sort_by(|a, b| {
            let price_a = active_period(&a.periods, on_day)
                .map(|p| p.tiers[0].output)
                .unwrap_or(Decimal::ZERO);
            let price_b = active_period(&b.periods, on_day)
                .map(|p| p.tiers[0].output)
                .unwrap_or(Decimal::ZERO);
            price_b.cmp(&price_a).then_with(|| a.name.cmp(&b.name))
        });
        list
    }
}

/// Wählt den Preisstand, der am Tag `on_day` gültig ist.
pub fn active_period(periods: &[PricePeriod], on_day: Date) -> Option<&PricePeriod> {
    periods
        .iter()
        .rfind(|p| p.since.is_none_or(|start| start <= on_day))
}

/// Wählt die Preisstufe für eine gegebene Prompt-Länge in Eingabe-Token.
pub fn tier_for_prompt(period: &PricePeriod, prompt_tokens: u64) -> Option<&PriceTier> {
    period
        .tiers
        .iter()
        .find(|tier| tier.up_to.is_none_or(|limit| prompt_tokens <= limit))
        .or_else(|| period.tiers.last())
}

/// Extrahiert das Startdatum eines Laufs (Fallback: heutiges Datum).
pub fn run_day(created: &str) -> Date {
    Pieces::parse(created)
        .map(|pieces| pieces.date())
        .or_else(|_| Date::strptime("%Y-%m-%d", created.get(..10).unwrap_or(created)))
        .unwrap_or_else(|_| ZonedDateTime::now().date())
}

fn claude_cache_writes(usage: &TokenUsage) -> (u64, Decimal) {
    let Some(obj) = usage.raw.as_object() else {
        return (0, Decimal::ZERO);
    };
    let detail = obj.get("cache_creation").and_then(|v| v.as_object());
    let five = detail
        .and_then(|d| d.get("ephemeral_5m_input_tokens"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let hour = detail
        .and_then(|d| d.get("ephemeral_1h_input_tokens"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let total = obj
        .get("cache_creation_input_tokens")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let rest = total.saturating_sub(five + hour);
    let weight = Decimal::from(five) * CLAUDE_CACHE_WRITE_5M
        + Decimal::from(hour) * CLAUDE_CACHE_WRITE_1H
        + Decimal::from(rest) * CLAUDE_CACHE_WRITE_1H;
    (five + hour + rest, weight)
}

fn gemini_cache_writes(usage: &TokenUsage) -> (u64, Decimal) {
    if usage.input < GEMINI_IMPLICIT_CACHE_MIN_TOKENS {
        return (0, Decimal::ZERO);
    }
    let written = usage.input.saturating_sub(usage.cached);
    (written, Decimal::from(written) * GEMINI_CACHE_WRITE_FACTOR)
}

fn cache_writes(provider: Provider, usage: &TokenUsage, gemini_billed: bool) -> (u64, Decimal) {
    match provider {
        Provider::Claude => claude_cache_writes(usage),
        Provider::Gemini if gemini_billed => gemini_cache_writes(usage),
        _ => (0, Decimal::ZERO),
    }
}

/// Berechnet die geschätzten Standardpreis-Kosten einer einzelnen Zeile in USD.
pub fn standard_row_cost(
    provider: Provider,
    usage: &TokenUsage,
    tier: &PriceTier,
    gemini_cache_writes_billed: bool,
) -> Decimal {
    let (written, cache_write_weight) = cache_writes(provider, usage, gemini_cache_writes_billed);
    let fresh = usage
        .input
        .saturating_sub(usage.cached)
        .saturating_sub(written)
        .saturating_add(usage.tool);
    let output = usage.thinking.saturating_add(usage.output);

    (Decimal::from(fresh) * tier.input
        + cache_write_weight * tier.input
        + Decimal::from(usage.cached) * tier.cache
        + Decimal::from(output) * tier.output)
        / MILLION
}

/// Schätzt die Kosten einer einzelnen Zeile inkl. Betriebsarten-Faktor (`0,5` bei Batch).
pub fn estimate_row_cost(
    book: &PriceBook,
    provider: Provider,
    model: &str,
    mode: ExecutionMode,
    on_day: Date,
    usage: &TokenUsage,
    cache_enabled: bool,
) -> Option<Decimal> {
    if !usage.has_billable_tokens() {
        return None;
    }
    let key = book.find_model(provider, model)?;
    let spec = book.get_model(provider, &key)?;
    let period = active_period(&spec.periods, on_day)?;
    let tier = tier_for_prompt(period, usage.input)?;
    let gemini_billed = gemini_cache_writes_billed(provider, &key, mode, on_day, cache_enabled);
    Some(standard_row_cost(provider, usage, tier, gemini_billed) * mode_factor(mode))
}

/// Vollständige Kostenschätzung eines Laufs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunCostEstimate {
    pub model: String,
    pub mode: ExecutionMode,
    pub day: Date,
    pub custom: bool,
    #[serde(with = "rust_decimal::serde::str")]
    pub total_usd: Decimal,
    pub rows_usd: BTreeMap<String, String>,
    pub comparison_label: Option<String>,
    pub comparison_usd: Option<String>,
}

fn find_run_model_key(book: &PriceBook, entry: &JobEntry) -> Option<String> {
    let mut candidates: Vec<&str> = Vec::new();
    candidates.push(entry.model.as_str());
    if let Some(api) = entry.api_model.as_deref() {
        candidates.push(api);
    }
    for row in &entry.rows {
        candidates.push(row.model.as_str());
    }
    candidates
        .into_iter()
        .find_map(|name| book.find_model(entry.provider, name))
}

fn sum_run_rows(
    entry: &JobEntry,
    period: &PricePeriod,
    gemini_billed: bool,
    factor: Decimal,
) -> (Decimal, Decimal, BTreeMap<String, String>) {
    let mut standard_total = Decimal::ZERO;
    let mut batch_standard_total = Decimal::ZERO;
    let mut rows_usd = BTreeMap::new();
    for row in &entry.rows {
        if !row.usage.has_billable_tokens() {
            continue;
        }
        let Some(tier) = tier_for_prompt(period, row.usage.input) else {
            continue;
        };
        let row_std = standard_row_cost(entry.provider, &row.usage, tier, gemini_billed);
        standard_total += row_std;
        batch_standard_total += standard_row_cost(entry.provider, &row.usage, tier, false);
        rows_usd.insert(row.key.clone(), (row_std * factor).round_dp(6).to_string());
    }
    (standard_total, batch_standard_total, rows_usd)
}

fn run_comparison(
    provider: Provider,
    mode: ExecutionMode,
    standard_total: Decimal,
    batch_standard_total: Decimal,
) -> (Option<String>, Option<String>) {
    if !provider_spec(provider).has_background {
        return (None, None);
    }
    match mode {
        ExecutionMode::Batch => (
            Some("Im Hintergrund-Modus".to_string()),
            Some(standard_total.round_dp(6).to_string()),
        ),
        ExecutionMode::Background => (
            Some("Als Batch".to_string()),
            Some(
                (batch_standard_total * BATCH_FACTOR)
                    .round_dp(6)
                    .to_string(),
            ),
        ),
        ExecutionMode::LiveChat => (None, None),
    }
}

/// Schätzt die Gesamtkosten eines gespeicherten Laufs.
pub fn estimate_run_cost(book: &PriceBook, entry: &JobEntry) -> Option<RunCostEstimate> {
    let key = find_run_model_key(book, entry)?;
    let spec = book.get_model(entry.provider, &key)?;
    let day = run_day(&entry.created);
    let period = active_period(&spec.periods, day)?;
    let factor = mode_factor(entry.mode);
    let gemini_billed = gemini_cache_writes_billed(
        entry.provider,
        &key,
        entry.mode,
        day,
        entry.cache.unwrap_or(false),
    );
    let (standard_total, batch_standard_total, rows_usd) =
        sum_run_rows(entry, period, gemini_billed, factor);
    let (comparison_label, comparison_usd) = run_comparison(
        entry.provider,
        entry.mode,
        standard_total,
        batch_standard_total,
    );

    Some(RunCostEstimate {
        custom: book.is_custom(entry.provider, &key),
        model: key,
        mode: entry.mode,
        day,
        total_usd: standard_total * factor,
        rows_usd,
        comparison_label,
        comparison_usd,
    })
}

/// Eine Zeile der Kosten-Infobox in der Seitenleiste.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PricingRow {
    pub label: String,
    pub input: String,
    pub output: String,
    pub cache: String,
}

/// Ein zukünftiger Preisstand für die Seitenleiste.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PeriodPricingOverview {
    pub since: Date,
    pub rows: Vec<PricingRow>,
}

/// Preisübersicht für die Seitenleiste.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelPricingOverview {
    pub model: String,
    pub custom: bool,
    pub rows: Vec<PricingRow>,
    pub later: Vec<PeriodPricingOverview>,
}

fn fmt_usd(value: Decimal) -> String {
    let normalized = value.normalize();
    let s = format!("{normalized:.4}");
    let trimmed = s.trim_end_matches('0');
    let after_dot = trimmed.split('.').nth(1).unwrap_or("");
    let formatted = if after_dot.len() < 2 {
        format!("{normalized:.2}")
    } else {
        trimmed.trim_end_matches('.').to_string()
    };
    formatted.replace('.', ",")
}

fn tier_suffix(tiers: &[PriceTier], idx: usize) -> String {
    if tiers.len() == 1 {
        return String::new();
    }
    let lower = if idx > 0 { tiers[idx - 1].up_to } else { None };
    let upper = tiers[idx].up_to;
    match (lower, upper) {
        (Some(l), Some(u)) => format!(", Prompt über {l} bis {u} Token"),
        (None, Some(u)) => format!(", Prompt bis {u} Token"),
        (Some(l), None) => format!(", Prompt über {l} Token"),
        (None, None) => String::new(),
    }
}

fn build_pricing_rows(provider: Provider, tiers: &[PriceTier]) -> Vec<PricingRow> {
    let mut modes = vec![("Batch", BATCH_FACTOR)];
    if provider_spec(provider).has_background {
        modes.push(("Hintergrund (Long Decode)", Decimal::ONE));
    }

    let mut rows = Vec::new();
    for (mode_label, factor) in modes {
        for (idx, tier) in tiers.iter().enumerate() {
            rows.push(PricingRow {
                label: format!("{mode_label}{}", tier_suffix(tiers, idx)),
                input: fmt_usd(tier.input * factor),
                output: fmt_usd(tier.output * factor),
                cache: fmt_usd(tier.cache * factor),
            });
        }
    }
    rows
}

/// Erzeugt die strukturierte Preisübersicht eines Modells für die UI.
pub fn model_pricing_overview(
    book: &PriceBook,
    provider: Provider,
    raw_model: &str,
    on_day: Date,
) -> Option<ModelPricingOverview> {
    let key = book.find_model(provider, raw_model)?;
    let spec = book.get_model(provider, &key)?;
    let current = active_period(&spec.periods, on_day)?;
    let later = spec
        .periods
        .iter()
        .filter_map(|p| {
            let since = p.since?;
            if since > on_day {
                Some(PeriodPricingOverview {
                    since,
                    rows: build_pricing_rows(provider, &p.tiers),
                })
            } else {
                None
            }
        })
        .collect();

    Some(ModelPricingOverview {
        custom: book.is_custom(provider, &key),
        model: key,
        rows: build_pricing_rows(provider, &current.tiers),
        later,
    })
}

/// Hilfsfunktion zum Erstellen von Dummy-Rows in Tests und UI-Vorschauen.
pub fn total_row_tokens(rows: &[JobRow]) -> (u64, u64, u64, u64, u64) {
    rows.iter().fold((0, 0, 0, 0, 0), |acc, r| {
        (
            acc.0 + r.usage.input,
            acc.1 + r.usage.cached,
            acc.2 + r.usage.thinking,
            acc.3 + r.usage.output,
            acc.4 + r.usage.tool,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gemini_carbon_uses_historical_price_period() {
        let book = PriceBook::built_in();
        let usage = TokenUsage {
            input: 1_000_000,
            cached: 0,
            thinking: 0,
            output: 1_000_000,
            tool: 0,
            raw: serde_json::Value::Null,
        };

        let nov = Date::constant(2026, 11, 15);
        let dec = Date::constant(2026, 12, 1);

        // Nov 2026: (2 + 10) * 0.5 = 6 USD Batch
        assert_eq!(
            estimate_row_cost(
                &book,
                Provider::Gemini,
                "gemini-4-carbon",
                ExecutionMode::Batch,
                nov,
                &usage,
                false,
            ),
            Some(dec!(6))
        );
        // Dez 2026: (4 + 20) * 0.5 = 12 USD Batch, 24 USD Hintergrund
        assert_eq!(
            estimate_row_cost(
                &book,
                Provider::Gemini,
                "gemini-4-carbon",
                ExecutionMode::Batch,
                dec,
                &usage,
                false,
            ),
            Some(dec!(12))
        );
        assert_eq!(
            estimate_row_cost(
                &book,
                Provider::Gemini,
                "gemini-4-carbon",
                ExecutionMode::Background,
                dec,
                &usage,
                false,
            ),
            Some(dec!(24))
        );
    }

    #[test]
    fn gemini_tool_use_tokens_count_at_full_input_rate() {
        let book = PriceBook::built_in();
        let usage = TokenUsage {
            input: 1_000_000,
            cached: 500_000,
            thinking: 100_000,
            output: 400_000,
            tool: 500_000,
            raw: serde_json::Value::Null,
        };
        let dec = Date::constant(2026, 12, 10);
        // fresh = (1M - 0.5M) + 0.5M tool = 1M * 4 = 4
        // cached = 0.5M * 0.20 = 0.10
        // output = 0.5M * 20 = 10
        // standard = 14.10 -> batch = 7.05
        assert_eq!(
            estimate_row_cost(
                &book,
                Provider::Gemini,
                "gemini-4-carbon",
                ExecutionMode::Batch,
                dec,
                &usage,
                false,
            ),
            Some(dec!(7.05))
        );
    }

    #[test]
    fn openai_applies_long_prompt_tier() {
        let book = PriceBook::built_in();
        let day = Date::constant(2026, 12, 10);
        let usage = TokenUsage {
            input: 300_000, // > 272.000 -> zweite Stufe (16 / 60 / 0.80)
            cached: 0,
            thinking: 0,
            output: 100_000,
            tool: 0,
            raw: serde_json::Value::Null,
        };
        // Standard: 0.3 * 16 + 0.1 * 60 = 4.8 + 6 = 10.8 -> Batch: 5.4
        assert_eq!(
            estimate_row_cost(
                &book,
                Provider::OpenAi,
                "gpt-6.3-astra",
                ExecutionMode::Batch,
                day,
                &usage,
                false,
            ),
            Some(dec!(5.4))
        );
    }

    #[test]
    fn claude_includes_cache_write_weights() {
        let book = PriceBook::built_in();
        let day = Date::constant(2026, 12, 10);
        let usage = TokenUsage {
            input: 1_000_000,
            cached: 0,
            thinking: 0,
            output: 0,
            tool: 0,
            raw: serde_json::json!({
                "cache_creation_input_tokens": 500_000,
                "cache_creation": {
                    "ephemeral_5m_input_tokens": 200_000,
                    "ephemeral_1h_input_tokens": 300_000
                }
            }),
        };
        // fresh = 500k * 2 = 1.0
        // write = (200k * 1.25 + 300k * 2.0) * 2 = (0.25 + 0.60) * 2 = 1.70
        // standard = 2.70 -> batch = 1.35
        assert_eq!(
            estimate_row_cost(
                &book,
                Provider::Claude,
                "claude-sonnet-5-5",
                ExecutionMode::Batch,
                day,
                &usage,
                false,
            ),
            Some(dec!(1.35))
        );
    }

    #[test]
    fn price_file_override_replaces_prices_but_keeps_efforts() {
        let parsed = crate::pricefile::parse_price_toml(
            r#"
[[price]]
provider = "Gemini"
model = "gemini-4-carbon"
input = 1
output = 4
cache = 0.05
"#,
            "prices.toml",
        );
        let book = PriceBook::from_price_file(parsed);
        let spec = book.get_model(Provider::Gemini, "gemini-4-carbon").unwrap();
        assert_eq!(spec.efforts, vec!["low", "medium", "high"]);
        assert_eq!(spec.default_effort.as_deref(), Some("high"));
        assert!(book.is_custom(Provider::Gemini, "gemini-4-carbon"));
        assert_eq!(spec.periods[0].tiers[0].input, dec!(1));
    }

    #[test]
    fn run_day_preserves_local_date_formats_and_falls_back_to_today() {
        let today = ZonedDateTime::now().date();
        assert_eq!(run_day("2026-12-01T00:30:00Z"), Date::constant(2026, 12, 1));
        assert_eq!(
            run_day("2026-12-01T00:30:00+02:00"),
            Date::constant(2026, 12, 1)
        );
        assert_eq!(
            run_day("2026-12-01T23:45:12.345Z"),
            Date::constant(2026, 12, 1)
        );
        assert_eq!(run_day("2026-11-15T18:30:00"), Date::constant(2026, 11, 15));
        assert_eq!(run_day("2026-11-15"), Date::constant(2026, 11, 15));
        assert_eq!(run_day("2026-11-15 extra"), Date::constant(2026, 11, 15));
        assert_eq!(run_day(""), today);
        assert_eq!(run_day("ungültig-äää"), today);
    }

    #[test]
    fn pricing_dtos_serialize_iso_dates() {
        let period = PeriodPricingOverview {
            since: Date::constant(2026, 12, 1),
            rows: Vec::new(),
        };
        assert_eq!(
            serde_json::to_value(&period).unwrap()["since"],
            "2026-12-01"
        );

        let est = RunCostEstimate {
            model: "gemini-4-carbon".to_string(),
            mode: ExecutionMode::Batch,
            day: Date::constant(2026, 12, 18),
            custom: false,
            total_usd: dec!(1.5),
            rows_usd: BTreeMap::new(),
            comparison_label: None,
            comparison_usd: None,
        };
        assert_eq!(serde_json::to_value(&est).unwrap()["day"], "2026-12-18");
    }

    #[test]
    fn gemini_4_estimates_paid_cache_writes_conservatively_from_jan_12_2027() {
        let book = PriceBook::from_price_file(crate::pricefile::parse_price_toml(
            "[[price]]\nprovider = \"Gemini\"\nmodel = \"gemini-3.8-flash\"\ninput = 1\noutput = 4\ncache = 0.10\n",
            "prices.toml",
        ));
        let usage = TokenUsage {
            input: 10_000,
            cached: 2_000,
            thinking: 0,
            output: 1_000,
            tool: 0,
            raw: serde_json::Value::Null,
        };
        let on_date = GEMINI_PAID_CACHE_WRITES_SINCE;
        let before = Date::constant(2027, 1, 11);
        let no_write = dec!(0.0524);
        let check = |model, mode, day, cache| {
            estimate_row_cost(&book, Provider::Gemini, model, mode, day, &usage, cache)
        };
        // (8.000 * 1,25 * 4 + 2.000 * 0,20 + 1.000 * 20) / 1M = 0.0604
        assert_eq!(
            check("gemini-4-carbon", ExecutionMode::Background, on_date, true),
            Some(dec!(0.0604))
        );
        assert_eq!(
            check("gemini-4-carbon", ExecutionMode::Background, before, true),
            Some(no_write)
        );
        assert_eq!(
            check("gemini-4-carbon", ExecutionMode::Background, on_date, false),
            Some(no_write)
        );
        assert_eq!(
            check("gemini-4-carbon", ExecutionMode::Batch, on_date, true),
            Some(no_write * BATCH_FACTOR)
        );
        assert_eq!(
            check("gemini-3.8-flash", ExecutionMode::Background, on_date, true),
            Some(dec!(0.0122))
        );
        let below_min = TokenUsage {
            input: 4_000,
            ..TokenUsage::default()
        };
        assert_eq!(
            estimate_row_cost(
                &book,
                Provider::Gemini,
                "gemini-4-carbon",
                ExecutionMode::Background,
                on_date,
                &below_min,
                true,
            ),
            Some(dec!(0.016))
        );
    }

    #[test]
    fn gemini_4_run_cost_keeps_batch_comparison_without_write_surcharge() {
        let book = PriceBook::built_in();
        let entry = JobEntry {
            name: "bg-cache".to_string(),
            provider: Provider::Gemini,
            mode: ExecutionMode::Background,
            label: "Cache-Test".to_string(),
            model: "gemini-4-carbon".to_string(),
            files: Vec::new(),
            file_paths: Vec::new(),
            prompts: BTreeMap::new(),
            system: String::new(),
            think: "high".to_string(),
            max_out: 8192,
            cache: Some(true),
            code: Some(false),
            interactions: None,
            description: None,
            created: "2027-01-12T08:00:00".to_string(),
            status: crate::records::JobStatus::Succeeded,
            provider_state: None,
            api_model: None,
            error: None,
            rows: vec![JobRow {
                key: "prompt-1".to_string(),
                prompt: "Hallo".to_string(),
                text: "Antwort".to_string(),
                thinking: None,
                model: "gemini-4-carbon".to_string(),
                finish: "STOP".to_string(),
                usage: TokenUsage {
                    input: 10_000,
                    cached: 2_000,
                    thinking: 0,
                    output: 1_000,
                    tool: 0,
                    raw: serde_json::Value::Null,
                },
                error: None,
                secs: None,
                files: Vec::new(),
                replay_steps: Vec::new(),
            }],
            container_id: None,
        };
        let est = estimate_run_cost(&book, &entry).unwrap();
        assert_eq!(est.total_usd, dec!(0.0604));
        assert_eq!(est.comparison_label.as_deref(), Some("Als Batch"));
        // Batch-Vergleich ohne 1,25×-Schreibaufschlag: 0.0524 * 0.5 = 0.0262
        assert_eq!(est.comparison_usd.as_deref(), Some("0.02620"));
    }
}
