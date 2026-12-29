use std::{collections::BTreeMap, fmt::Write};

use axum::{extract::Query, http::Uri};
use rusqlite::{Connection, Result, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::{Date, Duration, OffsetDateTime, macros::format_description};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Filters {
    client: Option<String>,
    period: Option<String>,
    from: Option<String>,
    to: Option<String>,
}

#[derive(Clone)]
pub(super) struct Range {
    period: &'static str,
    from: Option<String>,
    to: String,
}

impl Range {
    fn current(period: &str, today: Date) -> Option<Self> {
        let (period, start) = match period {
            "day" => ("day", Some(today)),
            "week" => (
                "week",
                Some(today - Duration::days(today.weekday().number_days_from_monday().into())),
            ),
            "month" => ("month", Some(today.replace_day(1).ok()?)),
            "all" => ("all", None),
            _ => return None,
        };
        Some(Self {
            period,
            from: start.map(|d| d.to_string()),
            to: today.next_day()?.to_string(),
        })
    }
}

pub(super) struct ReportQuery {
    pub client: Option<String>,
    pub range: Range,
}

impl ReportQuery {
    pub fn parse(uri: &Uri, caller: Option<&str>) -> Option<Self> {
        let Query(filters) = Query::<Filters>::try_from_uri(uri).ok()?;
        if caller.is_some() && filters.client.is_some() || filters.client.as_deref() == Some("") {
            return None;
        }
        let range = match (filters.period.as_deref(), filters.from, filters.to) {
            (period, None, None) => {
                Range::current(period.unwrap_or("month"), OffsetDateTime::now_utc().date())?
            }
            (None, Some(from), Some(to)) => {
                let format = format_description!("[year]-[month]-[day]");
                let start = Date::parse(&from, format).ok()?;
                let end = Date::parse(&to, format).ok()?;
                if start >= end || start.to_string() != from || end.to_string() != to {
                    return None;
                }
                Range {
                    period: "custom",
                    from: Some(from),
                    to,
                }
            }
            _ => return None,
        };
        Some(Self {
            client: caller.map(str::to_owned).or(filters.client),
            range,
        })
    }

    pub fn all() -> Self {
        Self {
            client: None,
            range: Range::current("all", OffsetDateTime::now_utc().date()).unwrap(),
        }
    }
}

#[cfg(test)]
#[test]
fn periods_use_calendar_boundaries_even_across_years() {
    let today = time::macros::date!(2026 - 01 - 01);
    for (period, start) in [
        ("day", "2026-01-01"),
        ("week", "2025-12-29"),
        ("month", "2026-01-01"),
    ] {
        let range = Range::current(period, today).unwrap();
        assert_eq!(range.from.as_deref(), Some(start));
        assert_eq!(range.to, "2026-01-02");
    }
}

#[derive(Default, Serialize)]
struct Counts {
    requests: i64,
    failures: i64,
    input_tokens: i64,
    cached_tokens: i64,
    output_tokens: i64,
    reasoning_tokens: i64,
    missing_usage: i64,
    last_used: Option<i64>,
}

impl Counts {
    fn add(&mut self, other: &Self) {
        self.requests += other.requests;
        self.failures += other.failures;
        self.input_tokens += other.input_tokens;
        self.cached_tokens += other.cached_tokens;
        self.output_tokens += other.output_tokens;
        self.reasoning_tokens += other.reasoning_tokens;
        self.missing_usage += other.missing_usage;
        self.last_used = self.last_used.max(other.last_used);
    }
}

#[derive(Default, Serialize)]
struct ByUpstream {
    #[serde(flatten)]
    counts: Counts,
    models: BTreeMap<String, Counts>,
}

#[derive(Default, Serialize)]
struct ByClient {
    #[serde(flatten)]
    counts: Counts,
    upstreams: BTreeMap<String, ByUpstream>,
}

#[derive(Default, Serialize)]
pub(super) struct Report {
    clients: BTreeMap<String, ByClient>,
}

impl Report {
    pub fn load(db: &Connection, labels: &[String], query: &ReportQuery) -> Result<Self> {
        let mut report = Self::default();
        for label in labels {
            if query.client.as_ref().is_none_or(|filter| filter == label) {
                report.clients.insert(label.clone(), ByClient::default());
            }
        }
        let mut stmt = db.prepare(
            "SELECT client, upstream, model, SUM(requests), SUM(failures),
                    SUM(input_tokens), SUM(cached_tokens), SUM(output_tokens),
                    SUM(reasoning_tokens), SUM(missing_usage), MAX(last_used)
             FROM usage_daily WHERE day >= COALESCE(?1, '') AND day < ?2
               AND (?3 IS NULL OR client = ?3)
             GROUP BY client, upstream, model",
        )?;
        let mut rows = stmt.query(params![query.range.from, query.range.to, query.client])?;
        while let Some(row) = rows.next()? {
            let counts = Counts {
                requests: row.get(3)?,
                failures: row.get(4)?,
                input_tokens: row.get(5)?,
                cached_tokens: row.get(6)?,
                output_tokens: row.get(7)?,
                reasoning_tokens: row.get(8)?,
                missing_usage: row.get(9)?,
                last_used: row.get(10)?,
            };
            let client = report.clients.entry(row.get(0)?).or_default();
            client.counts.add(&counts);
            let upstream = client.upstreams.entry(row.get(1)?).or_default();
            upstream.counts.add(&counts);
            upstream.models.insert(row.get(2)?, counts);
        }
        Ok(report)
    }

    pub fn json(mut self, range: Range, caller: Option<&str>) -> Value {
        let mut output = if let Some(client) = caller {
            let mut totals = json!(self.clients.remove(client).unwrap_or_default());
            totals["client"] = json!(client);
            totals
        } else {
            json!(self)
        };
        output["period"] = json!(range.period);
        output["from"] = json!(range.from);
        output["to"] = json!(range.to);
        output
    }

    pub fn metrics(&self) -> String {
        fn escape(label: &str) -> String {
            label
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n")
        }
        let mut text = String::new();
        type Counter = (&'static str, fn(&Counts) -> i64);
        let counters: [Counter; 7] = [
            ("requests", |c| c.requests),
            ("failures", |c| c.failures),
            ("input_tokens", |c| c.input_tokens),
            ("cached_tokens", |c| c.cached_tokens),
            ("output_tokens", |c| c.output_tokens),
            ("reasoning_tokens", |c| c.reasoning_tokens),
            ("missing_usage", |c| c.missing_usage),
        ];
        for (name, value) in counters {
            writeln!(text, "# TYPE fumo_{name}_total counter").unwrap();
            for (client, usage) in &self.clients {
                for (upstream, usage) in &usage.upstreams {
                    for (model, counts) in &usage.models {
                        writeln!(
                            text,
                            "fumo_{name}_total{{client=\"{}\",upstream=\"{}\",model=\"{}\"}} {}",
                            escape(client),
                            escape(upstream),
                            escape(model),
                            value(counts)
                        )
                        .unwrap();
                    }
                }
            }
        }
        text
    }
}
