//! `model-pricing-rates.mjs`: every source's price columns normalized to USD
//! per million tokens before merging.

use serde_json::Map;
use serde_json::Value;

use crate::service::admin_route::jnum;

pub type Obj = Map<String, Value>;

pub const RATE_KEYS: [&str; 4] = ["inputCostPerM", "outputCostPerM", "cacheReadCostPerM", "cacheWriteCostPerM"];
const LITELLM_KEYS: [&str; 4] = ["input_cost_per_token", "output_cost_per_token", "cache_read_input_token_cost", "cache_creation_input_token_cost"];
const MODELSDEV_KEYS: [&str; 4] = ["input", "output", "cache_read", "cache_write"];

/// `validRate`: a finite, non-negative number.
fn valid_rate(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64).filter(|n| n.is_finite() && *n >= 0.0)
}

fn rates(source: Option<&Value>, keys: [String; 4], multiplier: f64) -> Obj {
    RATE_KEYS
        .iter()
        .zip(keys)
        .map(|(key, source_key)| {
            let rate = valid_rate(source.and_then(|s| s.get(&source_key))).map_or(Value::Null, |n| jnum(n * multiplier));
            ((*key).to_owned(), rate)
        })
        .collect()
}

fn suffixed(keys: &[&str; 4], tail: &str) -> [String; 4] {
    keys.map(|key| format!("{key}{tail}"))
}

/// The threshold of a `<prefix>_above_<N>k_tokens<suffix>` or `<prefix><suffix>_above_<N>k_tokens` column, in tokens.
fn tier_threshold(key: &str, suffix: &str) -> Option<u64> {
    LITELLM_KEYS
        .iter()
        .find_map(|prefix| {
            let after_prefix = key.strip_prefix(prefix)?;
            if let Some(rest) = after_prefix.strip_prefix("_above_") {
                let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
                let (number, tail) = rest.split_at(digits);
                return (digits > 0 && tail.strip_prefix("k_tokens") == Some(suffix)).then(|| number.parse::<u64>().ok()).flatten();
            }
            if !suffix.is_empty()
                && let Some(rest) = after_prefix.strip_prefix(suffix).and_then(|s| s.strip_prefix("_above_"))
            {
                let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
                let (number, tail) = rest.split_at(digits);
                return (digits > 0 && tail == "k_tokens").then(|| number.parse::<u64>().ok()).flatten();
            }
            None
        })
        .map(|k| k * 1000)
}

/// `litellmPricing(entry, suffix)`: `suffix` selects a service-tier column set (`_priority`).
pub fn litellm_pricing(entry: Option<&Value>, suffix: &str) -> Obj {
    let mut thresholds: Vec<u64> = entry.and_then(Value::as_object).into_iter().flat_map(|o| o.keys()).filter_map(|key| tier_threshold(key, suffix)).collect();
    thresholds.sort_unstable();
    thresholds.dedup();
    let mut out = rates(entry, suffixed(&LITELLM_KEYS, suffix), 1_000_000.0);
    let tiers = thresholds
        .into_iter()
        .map(|above| {
            let mut tier = Obj::new();
            tier.insert("aboveInputTokens".into(), Value::from(above));
            let k = above / 1000;
            let tail = format!("_above_{k}k_tokens{suffix}");
            let alt_tail = format!("{suffix}_above_{k}k_tokens");
            for (rate_key, litellm_key) in RATE_KEYS.iter().zip(LITELLM_KEYS) {
                let value = valid_rate(entry.and_then(|e| e.get(format!("{litellm_key}{tail}"))))
                    .or_else(|| (!suffix.is_empty()).then(|| valid_rate(entry.and_then(|e| e.get(format!("{litellm_key}{alt_tail}"))))).flatten());
                tier.insert((*rate_key).to_owned(), value.map_or(Value::Null, |n| jnum(n * 1_000_000.0)));
            }
            Value::Object(tier)
        })
        .collect();
    out.insert("pricingTiers".into(), Value::Array(tiers));
    out
}

/// `litellmMediaPricing(entry)`: non-token media, audio, and hosted web-search rates.
pub fn litellm_media_pricing(entry: Option<&Value>) -> Obj {
    let per_m = |key: &str| valid_rate(entry.and_then(|e| e.get(key))).map_or(Value::Null, |n| jnum(n * 1_000_000.0));
    let plain = |key: &str| valid_rate(entry.and_then(|e| e.get(key))).map_or(Value::Null, jnum);
    let mut by_resolution = Obj::new();
    for (key, value) in entry.and_then(Value::as_object).into_iter().flatten() {
        if let Some(resolution) = key.strip_prefix("output_cost_per_second_").filter(|r| !r.is_empty())
            && let Some(rate) = valid_rate(Some(value))
        {
            by_resolution.insert(resolution.to_lowercase(), jnum(rate));
        }
    }
    let web_search_rate = entry.and_then(|e| {
        valid_rate(e.get("cost_per_web_search")).or_else(|| match e.get("search_context_cost_per_query") {
            Some(Value::Number(_)) => valid_rate(e.get("search_context_cost_per_query")),
            Some(Value::Object(map)) => valid_rate(map.get("search_context_size_low"))
                .or_else(|| valid_rate(map.get("search_context_size_medium")))
                .or_else(|| valid_rate(map.get("search_context_size_high"))),
            _ => None,
        })
    });
    let mut out = Obj::new();
    out.insert("inputAudioCostPerM".into(), per_m("input_cost_per_audio_token"));
    out.insert("outputAudioCostPerM".into(), per_m("output_cost_per_audio_token"));
    out.insert("outputImageCostPerM".into(), per_m("output_cost_per_image_token"));
    out.insert("outputVideoCostPerM".into(), per_m("output_cost_per_video_token"));
    out.insert("outputCostPerImage".into(), plain("output_cost_per_image"));
    out.insert("outputCostPerSecond".into(), plain("output_cost_per_second"));
    out.insert("outputCostPerSecondByResolution".into(), Value::Object(by_resolution));
    out.insert("webSearchCostPerCall".into(), web_search_rate.map_or(Value::Null, jnum));
    out
}

/// `modelsDevPricing(cost)`: structured tiers supersede the older
/// `context_over_200k` field.
pub fn models_dev_pricing(cost: Option<&Value>) -> Obj {
    let plain = |row: &Value| rates(Some(row), MODELSDEV_KEYS.map(str::to_owned), 1.0);
    let mut tiers: Vec<(f64, Obj)> = Vec::new();
    if let Some(rows) = cost.and_then(|c| c.get("tiers")).and_then(Value::as_array) {
        for row in rows {
            let tier = row.get("tier");
            let size = tier.and_then(|t| t.get("size")).and_then(Value::as_f64);
            if tier.and_then(|t| t.get("type")).and_then(Value::as_str) == Some("context")
                && let Some(size) = size.filter(|s| s.is_finite() && *s > 0.0)
            {
                let mut entry = Obj::new();
                entry.insert("aboveInputTokens".into(), jnum(size));
                entry.extend(plain(row));
                tiers.push((size, entry));
            }
        }
    } else if let Some(over) = cost.and_then(|c| c.get("context_over_200k")).filter(|v| crate::service::admin_route::truthy(Some(v))) {
        let mut entry = Obj::new();
        entry.insert("aboveInputTokens".into(), Value::from(200_000));
        entry.extend(plain(over));
        tiers.push((200_000.0, entry));
    }
    tiers.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = match cost {
        Some(c) => plain(c),
        None => rates(None, MODELSDEV_KEYS.map(str::to_owned), 1.0),
    };
    if let Some(audio) = cost.and_then(|c| valid_rate(c.get("input_audio"))) {
        out.insert("inputAudioCostPerM".into(), jnum(audio));
    }
    out.insert("pricingTiers".into(), Value::Array(tiers.into_iter().map(|(_, t)| Value::Object(t)).collect()));
    out
}
