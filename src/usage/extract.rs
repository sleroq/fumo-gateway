use serde::Deserialize;
use sse_parse::SseParser;

// Observation is optional: never buffer an entire stream or reject a large result.
const MAX_SAMPLE: usize = 16 * 1024 * 1024;

#[derive(Deserialize)]
struct Details {
    cached_tokens: Option<u32>,
    reasoning_tokens: Option<u32>,
}

#[derive(Default, Deserialize)]
pub(super) struct Tokens {
    #[serde(alias = "prompt_tokens")]
    pub input_tokens: u32,
    #[serde(alias = "completion_tokens")]
    pub output_tokens: u32,
    #[serde(alias = "prompt_tokens_details")]
    input_tokens_details: Option<Details>,
    #[serde(alias = "completion_tokens_details")]
    output_tokens_details: Option<Details>,
}

impl Tokens {
    pub fn cached(&self) -> u32 {
        self.input_tokens_details
            .as_ref()
            .and_then(|d| d.cached_tokens)
            .unwrap_or_default()
    }

    pub fn reasoning(&self) -> u32 {
        self.output_tokens_details
            .as_ref()
            .and_then(|d| d.reasoning_tokens)
            .unwrap_or_default()
    }
}

#[derive(Deserialize)]
struct Payload {
    usage: Option<Tokens>,
    status: Option<String>,
    error: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct Event {
    #[serde(rename = "type")]
    kind: Option<String>,
    response: Option<Payload>,
    usage: Option<Tokens>,
    error: Option<serde::de::IgnoredAny>,
}

pub(super) enum Extractor {
    Json(Vec<u8>),
    Events(Box<SseParser>),
    Skipped,
}

#[derive(Default)]
pub(super) struct Outcome {
    pub tokens: Option<Tokens>,
    pub failed: bool,
    pub terminal: bool,
}

impl Outcome {
    fn payload(&mut self, payload: Payload) {
        self.failed |= payload.status.as_deref() == Some("failed") || payload.error.is_some();
        self.tokens = payload.usage;
    }

    fn event(&mut self, name: &str, data: &str) {
        if data.trim() == "[DONE]" {
            self.terminal = true;
            return;
        }
        let Ok(event) = serde_json::from_str::<Event>(data) else {
            return;
        };
        let kind = event.kind.as_deref().unwrap_or(name);
        self.failed |= matches!(kind, "response.failed" | "error") || event.error.is_some();
        self.terminal = self.failed
            || matches!(
                kind,
                "response.completed" | "response.done" | "response.incomplete"
            );
        if self.terminal
            && let Some(response) = event.response
        {
            self.payload(response);
        } else if event.usage.is_some() {
            // Chat Completions may send cumulative snapshots before the final chunk.
            self.tokens = event.usage;
        }
    }
}

impl Extractor {
    pub fn new(sse: bool) -> Self {
        if sse {
            Self::Events(Box::new(SseParser::new().max_buffer(MAX_SAMPLE)))
        } else {
            Self::Json(Vec::new())
        }
    }

    pub fn feed(&mut self, bytes: &[u8], outcome: &mut Outcome) {
        match self {
            Self::Json(buf) if buf.len() + bytes.len() <= MAX_SAMPLE => {
                buf.extend_from_slice(bytes)
            }
            Self::Json(_) => *self = Self::Skipped,
            Self::Events(parser) => {
                parser.feed(bytes);
                while let Some(event) = parser.next_event() {
                    outcome.event(&event.event, &event.data);
                    if outcome.terminal {
                        break;
                    }
                }
            }
            Self::Skipped => {}
        }
    }

    pub fn finish(&mut self, outcome: &mut Outcome) {
        match self {
            Self::Json(buf) => {
                if let Ok(payload) = serde_json::from_slice(buf) {
                    outcome.payload(payload);
                }
            }
            // Some providers close immediately after the final data line.
            Self::Events(_) => self.feed(b"\n\n", outcome),
            Self::Skipped => {}
        }
    }
}
