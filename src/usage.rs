mod extract;
mod report;
mod store;

#[cfg(test)]
mod tests;

use axum::{
    body::Body,
    http::{StatusCode, header},
};
use futures_util::{StreamExt, stream};
use time::OffsetDateTime;

use extract::{Extractor, Outcome, Tokens};
pub(crate) use store::Store;

struct Record {
    client: String,
    upstream: String,
    model: String,
    timestamp: i64,
    failed: bool,
    tokens: Option<Tokens>,
}

// Own the attempt from routing through body delivery. Early returns and dropped
// HTTP futures/streams are failures unless we already saw a terminal event.
pub(crate) struct Attempt {
    store: Store,
    record: Option<Record>,
    outcome: Outcome,
}

impl Store {
    pub fn start(&self, client: &str, upstream: &str, model: String) -> Attempt {
        Attempt {
            store: self.clone(),
            record: Some(Record {
                client: client.to_owned(),
                upstream: upstream.to_owned(),
                model,
                timestamp: OffsetDateTime::now_utc().unix_timestamp(),
                failed: false,
                tokens: None,
            }),
            outcome: Outcome::default(),
        }
    }
}

impl Attempt {
    fn finish(&mut self, failed: bool) {
        if let Some(mut record) = self.record.take() {
            record.failed = failed || self.outcome.failed;
            record.tokens = self.outcome.tokens.take();
            self.store.record(record);
        }
    }

    pub fn body(mut self, upstream: reqwest::Response, requested_stream: bool) -> Body {
        let status = upstream.status();
        let mut remaining = upstream.content_length();
        if matches!(status, StatusCode::NO_CONTENT | StatusCode::NOT_MODIFIED)
            || remaining == Some(0)
        {
            self.finish(!status.is_success());
            return Body::empty();
        }
        if !status.is_success() {
            self.finish(true);
            return Body::from_stream(upstream.bytes_stream());
        }
        let sse = upstream
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map_or(requested_stream, |v| {
                v.split(';')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .eq_ignore_ascii_case("text/event-stream")
            });
        let mut extractor = Extractor::new(sse);
        let mut source = upstream.bytes_stream();
        Body::from_stream(stream::poll_fn(move |cx| {
            source.poll_next_unpin(cx).map(|item| {
                if self.record.is_some() {
                    match &item {
                        Some(Ok(chunk)) => {
                            extractor.feed(chunk, &mut self.outcome);
                            remaining = remaining.map(|n| n.saturating_sub(chunk.len() as u64));
                        }
                        Some(Err(_)) => self.finish(true),
                        None => remaining = Some(0),
                    }
                    // Hyper need not poll for EOF after Content-Length bytes. SSE
                    // consumers likewise often disconnect at the terminal event.
                    if self.outcome.terminal {
                        self.finish(false);
                    } else if remaining == Some(0) {
                        extractor.finish(&mut self.outcome);
                        self.finish(false);
                    }
                }
                item
            })
        }))
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        self.finish(true);
    }
}
