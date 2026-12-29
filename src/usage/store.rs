use std::{fs, os::unix::fs::DirBuilderExt, path::Path};

use axum::http::{StatusCode, Uri};
use rusqlite::{Connection, Result, params};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use super::{
    Record,
    report::{Report, ReportQuery},
};
use crate::config::Client;

#[derive(Clone)]
pub(crate) struct Store(mpsc::Sender<Command>);

enum Command {
    Record(Record),
    Read(ReportQuery, oneshot::Sender<Result<Report>>),
}

impl Store {
    pub fn open(directory: &Path, clients: &[Client]) -> anyhow::Result<Self> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
        let db = Connection::open(directory.join("usage.sqlite3"))?;
        let labels = clients.iter().map(|client| client.label.clone()).collect();
        Ok(Self::start_worker(db, labels)?)
    }

    #[cfg(test)]
    pub fn memory() -> Self {
        Self::start_worker(Connection::open_in_memory().unwrap(), Vec::new()).unwrap()
    }

    fn start_worker(mut db: Connection, labels: Vec<String>) -> Result<Self> {
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE IF NOT EXISTS usage_daily (
                day TEXT NOT NULL, client TEXT NOT NULL, upstream TEXT NOT NULL, model TEXT NOT NULL,
                requests INTEGER NOT NULL, failures INTEGER NOT NULL,
                input_tokens INTEGER NOT NULL, cached_tokens INTEGER NOT NULL,
                output_tokens INTEGER NOT NULL, reasoning_tokens INTEGER NOT NULL,
                missing_usage INTEGER NOT NULL, last_used INTEGER NOT NULL,
                PRIMARY KEY (day, client, upstream, model)
             ) WITHOUT ROWID;"
        )?;
        // One FIFO for updates and reads: reports include every preceding batch.
        // Runtime shutdown waits for the blocking worker to drain its queue.
        let (tx, mut rx) = mpsc::channel(4096);
        tokio::task::spawn_blocking(move || {
            let mut batch = Vec::new();
            while rx.blocking_recv_many(&mut batch, 128) > 0 {
                let mut records = Vec::new();
                for command in batch.drain(..) {
                    match command {
                        Command::Record(record) => records.push(record),
                        Command::Read(query, reply) => {
                            flush(&mut db, &mut records);
                            let _ = reply.send(Report::load(&db, &labels, &query));
                        }
                    }
                }
                flush(&mut db, &mut records);
            }
        });
        Ok(Self(tx))
    }

    pub(super) fn record(&self, record: Record) {
        if self.0.try_send(Command::Record(record)).is_err() {
            eprintln!("event=usage_record_dropped");
        }
    }

    async fn read(&self, query: ReportQuery) -> Option<Report> {
        let (reply, result) = oneshot::channel();
        self.0.try_send(Command::Read(query, reply)).ok()?;
        result.await.ok()?.ok()
    }

    pub async fn report(&self, uri: &Uri, caller: Option<&str>) -> (StatusCode, Value) {
        let Some(query) = ReportQuery::parse(uri, caller) else {
            return (
                StatusCode::BAD_REQUEST,
                json!({"error":"invalid_usage_query"}),
            );
        };
        let range = query.range.clone();
        match self.read(query).await {
            Some(report) => (StatusCode::OK, report.json(range, caller)),
            None => (
                StatusCode::SERVICE_UNAVAILABLE,
                json!({"error":"usage_unavailable"}),
            ),
        }
    }

    pub async fn metrics(&self) -> Option<String> {
        Some(self.read(ReportQuery::all()).await?.metrics())
    }
}

fn flush(db: &mut Connection, records: &mut Vec<Record>) {
    if !records.is_empty() {
        if let Err(error) = write_batch(db, records) {
            eprintln!(
                "event=usage_write_failed count={} error={error}",
                records.len()
            );
        }
        records.clear();
    }
}

fn write_batch(db: &mut Connection, records: &[Record]) -> Result<()> {
    let tx = db.transaction()?;
    let mut statement = tx.prepare(
        "INSERT INTO usage_daily (day, client, upstream, model, requests, failures,
             input_tokens, cached_tokens, output_tokens, reasoning_tokens, missing_usage, last_used)
         VALUES (date(?1,'unixepoch'), ?2, ?3, ?4, 1, ?5, ?6, ?7, ?8, ?9, ?10, ?1)
         ON CONFLICT(day, client, upstream, model) DO UPDATE SET
             requests = requests + 1, failures = failures + excluded.failures,
             input_tokens = input_tokens + excluded.input_tokens,
             cached_tokens = cached_tokens + excluded.cached_tokens,
             output_tokens = output_tokens + excluded.output_tokens,
             reasoning_tokens = reasoning_tokens + excluded.reasoning_tokens,
             missing_usage = missing_usage + excluded.missing_usage,
             last_used = MAX(last_used, excluded.last_used)",
    )?;
    for record in records {
        let empty = Default::default();
        let tokens = record.tokens.as_ref().unwrap_or(&empty);
        statement.execute(params![
            record.timestamp,
            record.client,
            record.upstream,
            record.model,
            record.failed,
            tokens.input_tokens,
            tokens.cached(),
            tokens.output_tokens,
            tokens.reasoning(),
            record.tokens.is_none()
        ])?;
    }
    drop(statement);
    tx.commit()
}
