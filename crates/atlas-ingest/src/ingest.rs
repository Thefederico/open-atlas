use atlas_core::models::{BreakerState, ClientLogEvent, PriceState, SourceHealth, TriplePrice};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RequestPriority {
    P0ManualClipboard = 0,
    P1CoworkMission = 1,
    P2BaseCurrency = 2,
    P3CatalogBackfill = 3,
}

#[derive(Debug, Clone)]
pub struct TokenBucket {
    pub source: String,
    pub reported_limit: u32,
    pub window_secs: u32,
    pub effective_cap: u32,
    pub tokens: f64,
    pub breaker: BreakerState,
    pub consecutive_failures: u32,
}

impl TokenBucket {
    pub fn new(source: impl Into<String>, reported_limit: u32) -> Self {
        let cap = Self::compute_80_pct_cap(reported_limit);
        Self {
            source: source.into(),
            reported_limit,
            window_secs: 60,
            effective_cap: cap,
            tokens: cap as f64,
            breaker: BreakerState::Closed,
            consecutive_failures: 0,
        }
    }

    pub fn compute_80_pct_cap(reported_limit: u32) -> u32 {
        ((reported_limit as f64) * 0.80).floor().max(1.0) as u32
    }

    /// Updates cap dynamically from GGG `X-Rate-Limit-Ip` rules (`hits:window:ban,...`),
    /// selecting the tightest 80% per-second/window ceiling across all comma-separated rules.
    pub fn apply_rate_limit_header(&mut self, header_value: &str) {
        let mut tightest: Option<(u32, u32, f64)> = None;
        for rule in header_value.split(',') {
            let parts: Vec<&str> = rule.trim().split(':').collect();
            if parts.len() >= 2 {
                if let (Ok(limit), Ok(window)) = (parts[0].parse::<u32>(), parts[1].parse::<u32>()) {
                    if limit > 0 && window > 0 {
                        let rate = limit as f64 / window as f64;
                        let replace = match tightest {
                            None => true,
                            Some((_, _, best_rate)) => rate < best_rate,
                        };
                        if replace {
                            tightest = Some((limit, window, rate));
                        }
                    }
                }
            }
        }
        if let Some((limit, window, _)) = tightest {
            self.reported_limit = limit;
            self.window_secs = window;
            self.effective_cap = Self::compute_80_pct_cap(limit);
            if self.tokens > self.effective_cap as f64 {
                self.tokens = self.effective_cap as f64;
            }
        }
    }

    /// Refills tokens proportionally to elapsed seconds within the active GGG window.
    pub fn refill_elapsed(&mut self, elapsed_secs: f64) {
        if elapsed_secs <= 0.0 || !elapsed_secs.is_finite() || self.window_secs == 0 {
            return;
        }
        let rate = self.effective_cap as f64 / self.window_secs as f64;
        self.tokens = (self.tokens + rate * elapsed_secs).min(self.effective_cap as f64);
    }

    pub fn try_acquire(&mut self, priority: RequestPriority) -> Result<(), &'static str> {
        if self.breaker == BreakerState::Open {
            return Err("Circuit breaker is OPEN");
        }
        // Under quota pressure (<= 25% of 80% cap), suspend P2/P3 background requests.
        let reserve = (self.effective_cap as f64) * 0.25;
        if priority >= RequestPriority::P2BaseCurrency && self.tokens <= reserve {
            return Err("Background priority P2/P3 suspended under quota reserve");
        }
        if self.tokens < 1.0 {
            return Err("Token bucket exhausted (80% ceiling reached)");
        }
        self.tokens -= 1.0;
        Ok(())
    }

    pub fn record_success(&mut self) {
        self.consecutive_failures = 0;
        self.breaker = BreakerState::Closed;
    }

    pub fn record_failure(&mut self, status_code: u16) {
        self.consecutive_failures += 1;
        if status_code == 429 || self.consecutive_failures >= 3 {
            self.breaker = BreakerState::Open;
            self.tokens = 0.0;
        }
    }

    pub fn probe_half_open(&mut self) {
        if self.breaker == BreakerState::Open {
            self.breaker = BreakerState::HalfOpen;
            self.tokens = 1.0_f64.min(self.effective_cap as f64);
        }
    }

    pub fn to_health(&self, latency_ms: Option<u32>, last_error: Option<String>) -> SourceHealth {
        let freshness = match self.breaker {
            BreakerState::Closed => PriceState::Fresh,
            BreakerState::HalfOpen => PriceState::Stale,
            BreakerState::Open => PriceState::Stale,
        };
        self.to_health_with_freshness(latency_ms, freshness, last_error)
    }

    pub fn to_health_with_freshness(
        &self,
        latency_ms: Option<u32>,
        freshness: PriceState,
        last_error: Option<String>,
    ) -> SourceHealth {
        SourceHealth {
            source: self.source.clone(),
            breaker: self.breaker,
            effective_cap_80pct: self.effective_cap,
            reported_limit: self.reported_limit,
            available_tokens: self.tokens,
            latency_ms,
            freshness,
            last_error,
        }
    }
}

/// Trimmed median anti-price-fixing aggregator.
/// Returns None if sample size < min_samples or values are non-finite/non-positive.
pub fn trimmed_median(samples: &[f64], min_samples: usize) -> Option<f64> {
    let mut clean: Vec<f64> = samples
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v > 0.0)
        .collect();
    if clean.len() < min_samples {
        return None;
    }
    clean.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let trim = if clean.len() >= 10 {
        (clean.len() as f64 * 0.10).floor() as usize
    } else {
        0
    };
    let slice = &clean[trim..clean.len() - trim];
    let mid = slice.len() / 2;
    if slice.len() % 2 == 0 {
        Some((slice[mid - 1] + slice[mid]) / 2.0)
    } else {
        Some(slice[mid])
    }
}

/// Normalizes a price in Exalted Orbs into TriplePrice, strictly preserving NULL != 0.
pub fn normalize_triple_price(
    samples_exalted: &[f64],
    divine_in_exalted: Option<f64>,
    chaos_in_exalted: Option<f64>,
    age_minutes: Option<u32>,
    source: &str,
) -> TriplePrice {
    const MIN_LIQUID_SAMPLES: usize = 5;
    let valid_samples: Vec<f64> = samples_exalted
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v > 0.0)
        .collect();

    if valid_samples.is_empty() {
        return TriplePrice::unavailable(source);
    }

    if valid_samples.len() < MIN_LIQUID_SAMPLES {
        // Low liquidity: keep sample count transparent, never coerce missing cross-rates to 0.
        let med = trimmed_median(&valid_samples, 1);
        return TriplePrice {
            exalted: med,
            chaos: med.and_then(|ex| {
                chaos_in_exalted
                    .filter(|c| c.is_finite() && *c > 0.0)
                    .map(|c| ex / c)
            }),
            divine: med.and_then(|ex| {
                divine_in_exalted
                    .filter(|d| d.is_finite() && *d > 0.0)
                    .map(|d| ex / d)
            }),
            state: PriceState::LowLiquidity,
            sample_size: valid_samples.len() as u32,
            age_minutes,
            source: source.to_string(),
        };
    }

    let Some(med) = trimmed_median(&valid_samples, MIN_LIQUID_SAMPLES) else {
        return TriplePrice::unavailable(source);
    };
    let state = match age_minutes {
        Some(age) if age > 75 => PriceState::Stale,
        Some(_) => PriceState::Fresh,
        None => PriceState::Stale,
    };

    TriplePrice {
        exalted: Some(med),
        chaos: chaos_in_exalted
            .filter(|c| c.is_finite() && *c > 0.0)
            .map(|c| (med / c * 100.0).round() / 100.0),
        divine: divine_in_exalted
            .filter(|d| d.is_finite() && *d > 0.0)
            .map(|d| (med / d * 1000.0).round() / 1000.0),
        state,
        sample_size: valid_samples.len() as u32,
        age_minutes,
        source: source.to_string(),
    }
}

/// Passive read-only parser for PoE 2 `Client.txt` lines.
pub fn parse_client_log_lines(content: &str) -> Vec<ClientLogEvent> {
    let mut events = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let ts = trimmed.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
        if let Some(idx) = trimmed.find("You have entered ") {
            let zone = trimmed[idx + "You have entered ".len()..]
                .trim_end_matches('.')
                .to_string();
            events.push(ClientLogEvent {
                timestamp: ts,
                kind: "zone_enter".to_string(),
                zone: zone.clone(),
                detail: format!("Entered {zone}"),
            });
        } else if trimmed.contains("has been slain") {
            events.push(ClientLogEvent {
                timestamp: ts,
                kind: "death".to_string(),
                zone: "Active Map".to_string(),
                detail: "Character slain in encounter".to_string(),
            });
        } else if trimmed.contains("is now level ") {
            let detail = trimmed
                .split("] ")
                .last()
                .unwrap_or(trimmed)
                .trim_start_matches(|c: char| c == ':' || c.is_whitespace())
                .to_string();
            events.push(ClientLogEvent {
                timestamp: ts,
                kind: "level_up".to_string(),
                zone: "Campaign/Atlas".to_string(),
                detail,
            });
        }
    }
    events
}

/// Reads tail lines of a real `Client.txt` file on disk in read-only shared mode.
/// Seeks to at most the last 64 KiB and decodes lossy UTF-8 so multi-hundred-MB logs never stall startup/polls.
pub fn read_client_log_tail(path: &std::path::Path, max_lines: usize) -> Result<Vec<ClientLogEvent>, String> {
    use std::io::{Read, Seek, SeekFrom};
    const MAX_TAIL_BYTES: u64 = 65_536;

    let mut file = std::fs::File::open(path).map_err(|e| format!("Client.txt read error: {e}"))?;
    let len = file.metadata().map_err(|e| format!("Client.txt metadata error: {e}"))?.len();
    let offset = len.saturating_sub(MAX_TAIL_BYTES);
    file.seek(SeekFrom::Start(offset))
        .map_err(|e| format!("Client.txt seek error: {e}"))?;
    let mut buf = Vec::with_capacity(len.min(MAX_TAIL_BYTES) as usize);
    file.read_to_end(&mut buf)
        .map_err(|e| format!("Client.txt read error: {e}"))?;
    let text = String::from_utf8_lossy(&buf);
    let trimmed = if offset > 0 {
        // Drop potentially truncated first line after seeking into the middle of the file.
        match text.find('\n') {
            Some(idx) => &text[idx + 1..],
            None => "",
        }
    } else {
        text.as_ref()
    };
    let tail: Vec<&str> = trimmed
        .lines()
        .rev()
        .take(max_lines)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    Ok(parse_client_log_lines(&tail.join("\n")))
}

/// TokenBucket-gated market refresh probe against GGG/poe2scout public endpoint.
/// Trips CircuitBreaker on failure and never fabricates prices when offline.
pub fn probe_live_currency_feed(bucket: &mut TokenBucket, url: &str) -> Result<String, String> {
    bucket.try_acquire(RequestPriority::P2BaseCurrency).map_err(|e| e.to_string())?;
    let resp = ureq::get(url)
        .set("User-Agent", "OpenAtlas-PoE2/0.1 (local-companion)")
        .timeout(std::time::Duration::from_millis(2000))
        .call();
    match resp {
        Ok(r) => {
            if let Some(hdr) = r.header("X-Rate-Limit-Ip") {
                bucket.apply_rate_limit_header(hdr);
            }
            bucket.record_success();
            r.into_string().map_err(|e| e.to_string())
        }
        Err(ureq::Error::Status(code, _)) => {
            bucket.record_failure(code);
            Err(format!("HTTP {code} from {}", bucket.source))
        }
        Err(e) => {
            bucket.record_failure(503);
            Err(format!("Network error on {}: {e}", bucket.source))
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveCurrencyQuote {
    pub id: String,
    pub name: String,
    pub category: String,
    pub price_exalted: f64,
    pub volume_primary: Option<f64>,
    pub change_24h_pct: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LiveEconomyRates {
    pub divine_in_exalted: Option<f64>,
    pub chaos_in_exalted: Option<f64>,
    pub divine_in_chaos: Option<f64>,
    pub volume_primary: Option<f64>,
    pub currencies: Vec<LiveCurrencyQuote>,
    pub source_label: String,
}

fn positive_finite(val: &serde_json::Value) -> Option<f64> {
    val.as_f64().filter(|v| v.is_finite() && *v > 0.0)
}

/// Parses read-only PoE 2 economy responses from poe.ninja exchange overview (`core.rates` + `lines`)
/// or poe2scout (`items`). Strictly preserves NULL != 0 and never conflates chaosEquivalent with Exalted.
pub fn parse_live_poe2_economy_json(body: &str, source_label: &str) -> Option<LiveEconomyRates> {
    use std::collections::HashMap;

    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let mut divine_in_exalted: Option<f64> = None;
    let mut chaos_in_exalted: Option<f64> = None;
    let mut divine_in_chaos: Option<f64> = None;
    let mut volume_primary: Option<f64> = None;
    let mut item_meta: HashMap<String, (String, String)> = HashMap::new();

    if let Some(items) = v.get("items").and_then(|x| x.as_array()) {
        for item in items {
            if let Some(id) = item.get("id").and_then(|x| x.as_str()) {
                let name = item.get("name").and_then(|x| x.as_str()).unwrap_or(id).to_string();
                let category = item.get("category").and_then(|x| x.as_str()).unwrap_or("Currency").to_string();
                item_meta.insert(id.to_lowercase(), (name, category));
            }
        }
    }
    if let Some(core_items) = v.get("core").and_then(|c| c.get("items")).and_then(|x| x.as_array()) {
        for item in core_items {
            if let Some(id) = item.get("id").and_then(|x| x.as_str()) {
                let name = item.get("name").and_then(|x| x.as_str()).unwrap_or(id).to_string();
                let category = item.get("category").and_then(|x| x.as_str()).unwrap_or("Currency").to_string();
                item_meta.entry(id.to_lowercase()).or_insert((name, category));
            }
        }
    }

    // 1. poe.ninja PoE 2 exchange overview schema: core.primary in {"divine", "exalted", "chaos"}
    let mut primary_name = String::new();
    if let Some(core) = v.get("core") {
        let primary = core
            .get("primary")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_lowercase();
        primary_name = primary.clone();
        if let Some(rates) = core.get("rates") {
            match primary.as_str() {
                "divine" => {
                    if let Some(div_ex) = rates.get("exalted").and_then(positive_finite) {
                        divine_in_exalted = Some(div_ex);
                    }
                    if let Some(div_ch) = rates.get("chaos").and_then(positive_finite) {
                        divine_in_chaos = Some(div_ch);
                    }
                    if let (Some(d_ex), Some(d_ch)) = (divine_in_exalted, divine_in_chaos) {
                        let ch_ex = d_ex / d_ch;
                        if ch_ex.is_finite() && ch_ex > 0.0 {
                            chaos_in_exalted = Some((ch_ex * 100.0).round() / 100.0);
                        }
                    }
                }
                "exalted" => {
                    let ex_to_div = rates.get("divine").and_then(positive_finite);
                    let ex_to_ch = rates.get("chaos").and_then(positive_finite);
                    if let Some(r_div) = ex_to_div {
                        let d_ex = 1.0 / r_div;
                        if d_ex.is_finite() && d_ex > 0.0 {
                            divine_in_exalted = Some((d_ex * 100.0).round() / 100.0);
                        }
                    }
                    if let Some(r_ch) = ex_to_ch {
                        let c_ex = 1.0 / r_ch;
                        if c_ex.is_finite() && c_ex > 0.0 {
                            chaos_in_exalted = Some((c_ex * 100.0).round() / 100.0);
                        }
                    }
                    if let (Some(r_div), Some(r_ch)) = (ex_to_div, ex_to_ch) {
                        let d_ch = r_ch / r_div;
                        if d_ch.is_finite() && d_ch > 0.0 {
                            divine_in_chaos = Some((d_ch * 100.0).round() / 100.0);
                        }
                    }
                }
                "chaos" => {
                    let ch_to_ex = rates.get("exalted").and_then(positive_finite);
                    let ch_to_div = rates.get("divine").and_then(positive_finite);
                    if let Some(r_ex) = ch_to_ex {
                        chaos_in_exalted = Some((r_ex * 100.0).round() / 100.0);
                    }
                    if let Some(r_div) = ch_to_div {
                        let d_ch = 1.0 / r_div;
                        if d_ch.is_finite() && d_ch > 0.0 {
                            divine_in_chaos = Some((d_ch * 100.0).round() / 100.0);
                        }
                    }
                    if let (Some(r_ex), Some(r_div)) = (ch_to_ex, ch_to_div) {
                        let d_ex = r_ex / r_div;
                        if d_ex.is_finite() && d_ex > 0.0 {
                            divine_in_exalted = Some((d_ex * 100.0).round() / 100.0);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // Extract honest exchange volume and top additional currency lines if reported by poe.ninja
    let mut currencies: Vec<LiveCurrencyQuote> = Vec::new();
    if let Some(lines) = v.get("lines").and_then(|x| x.as_array()) {
        for line in lines {
            let id = line
                .get("id")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_lowercase();
            let name_raw = line
                .get("currencyTypeName")
                .and_then(|x| x.as_str())
                .unwrap_or("");
            let name_lc = name_raw.to_lowercase();
            if id == "exalted" || (primary_name == "exalted" && id == "divine") {
                volume_primary = volume_primary.or_else(|| line.get("volumePrimaryValue").and_then(positive_finite));
            }
            // Explicit exaltedValue only (never conflate chaosEquivalent into Exalted).
            let ex_val = line.get("exaltedValue").and_then(positive_finite);
            if id == "divine" || name_lc == "divine orb" {
                divine_in_exalted = divine_in_exalted.or(ex_val);
            } else if id == "chaos" || name_lc == "chaos orb" {
                chaos_in_exalted = chaos_in_exalted.or(ex_val);
            }
        }

        // Second pass for additional currencies once core divine_in_exalted / chaos_in_exalted are known
        for line in lines {
            let id = line
                .get("id")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_lowercase();
            if id.is_empty() || id == "exalted" || id == "divine" || id == "chaos" {
                continue;
            }
            let primary_val = line.get("primaryValue").and_then(positive_finite);
            let price_ex = match (primary_name.as_str(), primary_val) {
                ("exalted", Some(pv)) => Some(pv),
                ("divine", Some(pv)) => divine_in_exalted.map(|d| pv * d),
                ("chaos", Some(pv)) => chaos_in_exalted.map(|c| pv * c),
                _ => line.get("exaltedValue").and_then(positive_finite),
            };
            let Some(px) = price_ex.filter(|p| p.is_finite() && *p > 0.0) else {
                continue;
            };
            let (name, category) = item_meta
                .get(&id)
                .cloned()
                .unwrap_or_else(|| {
                    let fallback_name = line
                        .get("currencyTypeName")
                        .and_then(|x| x.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(&id)
                        .to_string();
                    (fallback_name, "Currency".to_string())
                });
            let vol = line.get("volumePrimaryValue").and_then(positive_finite);
            let change_24h_pct = line
                .get("sparkline")
                .and_then(|s| s.get("totalChange"))
                .and_then(|x| x.as_f64())
                .filter(|c| c.is_finite());
            currencies.push(LiveCurrencyQuote {
                id,
                name,
                category,
                price_exalted: px,
                volume_primary: vol,
                change_24h_pct,
            });
        }
        currencies.sort_by(|a, b| {
            let va = a.volume_primary.unwrap_or(0.0);
            let vb = b.volume_primary.unwrap_or(0.0);
            vb.partial_cmp(&va).unwrap_or(std::cmp::Ordering::Equal)
        });
        currencies.truncate(10);
    }

    // 2. poe2scout items schema
    if let Some(items) = v.get("items").and_then(|x| x.as_array()) {
        for item in items {
            let api_id = item
                .get("apiId")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_lowercase();
            let text = item
                .get("text")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_lowercase();
            let price = item
                .get("currentPrice")
                .and_then(positive_finite)
                .or_else(|| {
                    item.get("priceLogs")
                        .and_then(|x| x.as_array())
                        .and_then(|arr| arr.iter().rev().find_map(|p| p.get("price").and_then(positive_finite)))
                });
            if api_id == "divine" || text == "divine orb" {
                divine_in_exalted = divine_in_exalted.or(price);
            } else if api_id == "chaos" || text == "chaos orb" {
                chaos_in_exalted = chaos_in_exalted.or(price);
            }
        }
    }

    if divine_in_chaos.is_none() {
        if let (Some(d_ex), Some(c_ex)) = (divine_in_exalted, chaos_in_exalted) {
            let ratio = d_ex / c_ex;
            if ratio.is_finite() && ratio > 0.0 {
                divine_in_chaos = Some((ratio * 100.0).round() / 100.0);
            }
        }
    }

    if divine_in_exalted.is_none() && chaos_in_exalted.is_none() {
        return None;
    }
    Some(LiveEconomyRates {
        divine_in_exalted,
        chaos_in_exalted,
        divine_in_chaos,
        volume_primary,
        currencies,
        source_label: source_label.to_string(),
    })
}

/// Fetches live read-only PoE 2 currency rates gated by TokenBucket 80% + CircuitBreaker.
pub fn fetch_live_poe2_economy(
    bucket: &mut TokenBucket,
    url: &str,
    source_label: &str,
) -> Result<LiveEconomyRates, String> {
    let body = probe_live_currency_feed(bucket, url)?;
    parse_live_poe2_economy_json(&body, source_label)
        .ok_or_else(|| format!("Feed {source_label} returned no valid positive PoE 2 currency rates"))
}
