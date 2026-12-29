use super::*;
use crate::config::Client;
use time::macros::datetime;

#[test]
fn split_events_use_only_the_terminal_response_or_latest_chat_usage() {
    for (event, failed, input) in [
        (
            "event: response.done\r\ndata: {\"response\":\r\ndata: {\"usage\":{\"input_tokens\":4,\"output_tokens\":1}}}\r\n\r\n",
            false,
            4,
        ),
        (
            "data: {\"type\":\"response.failed\",\"response\":{\"usage\":{\"input_tokens\":9,\"output_tokens\":0}}}",
            true,
            9,
        ),
        (
            "data: {\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1}}\n\ndata: {\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":3}}\n\ndata: [DONE]\n\n",
            false,
            7,
        ),
    ] {
        let mut extractor = Extractor::new(true);
        let mut outcome = Outcome::default();
        extractor.feed(b"data: {\"type\":\"response.created\",\"response\":{\"usage\":{\"input_tokens\":0,\"output_tokens\":0}}}\n\n", &mut outcome);
        assert!(outcome.tokens.is_none());
        for byte in event.as_bytes().chunks(1) {
            extractor.feed(byte, &mut outcome);
        }
        if !outcome.terminal {
            extractor.finish(&mut outcome);
        }
        assert!(outcome.terminal);
        assert_eq!(outcome.failed, failed);
        assert_eq!(outcome.tokens.unwrap().input_tokens, input);
    }
}

#[tokio::test]
async fn persisted_calendar_totals_follow_the_label_after_key_rotation() {
    let directory = tempfile::tempdir().unwrap();
    let open = |key| {
        Store::open(
            directory.path(),
            &[Client {
                label: "pi".into(),
                key_hash: [key; 32],
            }],
        )
        .unwrap()
    };
    let store = open(1);
    let midnight = datetime!(2024-03-01 0:00 UTC).unix_timestamp();
    for (timestamp, model) in [(midnight - 1, "a"), (midnight - 9, "a"), (midnight, "b")] {
        store.record(Record {
            client: "pi".into(),
            upstream: "fixture".into(),
            model: model.into(),
            timestamp,
            failed: false,
            tokens: Some(Tokens::default()),
        });
    }
    let (_, all) = store
        .report(&"/v1/usage?period=all".parse().unwrap(), Some("pi"))
        .await;
    assert_eq!(all["requests"], 3);
    drop(store);
    let store = open(2);
    let (_, feb) = store
        .report(
            &"/v1/usage?from=2024-02-29&to=2024-03-01".parse().unwrap(),
            Some("pi"),
        )
        .await;
    assert_eq!(feb["requests"], 2);
    assert_eq!(feb["last_used"], midnight - 1);
    assert_eq!(feb["missing_usage"], 0);
    assert!(feb["upstreams"]["fixture"]["models"].get("b").is_none());
    let (_, empty) = store
        .report(
            &"/admin/api/usage?from=2024-01-01&to=2024-02-01"
                .parse()
                .unwrap(),
            None,
        )
        .await;
    assert_eq!(empty["clients"]["pi"]["requests"], 0);
    assert!(empty["clients"]["pi"]["last_used"].is_null());
}
