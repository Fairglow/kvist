use std::{
    cell::Cell,
    io::{BufReader, Cursor},
    path::Path,
    time::{Duration, Instant},
};

use sav::{
    CancellationToken, Error,
    acp::{AcpEvent, AcpStopReason, SessionRequest, run_session},
};
use serde_json::{Value, json};

const TRANSCRIPT: &str = include_str!("fixtures/acp-v1-turn.jsonl");
const PROMPT: &str = "Inspect the example.";

#[test]
fn observes_only_correlated_setup_updates_while_opening() {
    let update = |data: Value| {
        json!({"receive":{
            "jsonrpc":"2.0","method":"session/update","params":{
                "sessionId":"fixture-session","update":data
            }
        }})
    };
    let mut frames = fixture();
    frames.insert(
        3,
        update(json!({"sessionUpdate":"available_commands_update","availableCommands":[]})),
    );
    frames.insert(
        4,
        update(json!({
            "sessionUpdate":"agent_message_chunk",
            "content":{"type":"text","text":"Warning: optional connectors are unavailable."}
        })),
    );
    let (result, requests, observations) = drive(&peer_frames(&frames), &[PROMPT]);
    assert_eq!(result.unwrap(), AcpStopReason::EndTurn);
    let (_, turn_requests, turn_observations) = drive(&peer_frames(&fixture()), &[PROMPT]);
    assert_eq!(requests, turn_requests);
    assert_eq!(observations, turn_observations);

    frames[3]["receive"]["params"]["sessionId"] = json!("wrong-session");
    let (result, requests, observations) = drive(&peer_frames(&frames), &[PROMPT]);
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("multiple sessions")
    );
    assert_eq!(requests.len(), 2);
    assert!(observations.is_empty());

    frames[4]["receive"]["params"]["sessionId"] = json!("wrong-session");
    let (result, requests, observations) = drive(&peer_frames(&frames), &[PROMPT]);
    assert!(result.unwrap_err().to_string().contains("opened session"));
    assert_eq!(requests.len(), 2);
    assert!(observations.is_empty());

    frames.remove(3);
    for (payload, diagnostic) in [
        (
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text"}}),
            "malformed or unsupported",
        ),
        (
            json!({"sessionUpdate":"agent_message_chunk","content":{
                "type":"image","data":"AAAA","mimeType":"image/png"
            }}),
            "non-setup update",
        ),
        (
            json!({"sessionUpdate":"plan","entries":[]}),
            "non-setup update",
        ),
    ] {
        frames[3] = update(payload);
        let (result, requests, observations) = drive(&peer_frames(&frames), &[PROMPT]);
        assert!(result.unwrap_err().to_string().contains(diagnostic));
        assert_eq!(requests.len(), 2);
        assert!(observations.is_empty());
    }
}

#[test]
fn acp_session_records_scripted_turn() {
    let (result, written, events) = drive(&peer_frames(&fixture()), &[PROMPT]);
    assert_eq!(result.unwrap(), AcpStopReason::EndTurn);
    let expected: Vec<_> = fixture()
        .into_iter()
        .filter_map(|row| row.get("send").cloned())
        .collect();
    assert_eq!(written, expected);
    assert_eq!(
        serde_json::to_value(events).unwrap(),
        json!([
            {"type":"acp_output","data":{"text":"Inspecting the example."}},
            {"type":"acp_plan","data":{"entries":[{"content":"Inspect the example","priority":"medium","status":"in_progress"}]}},
            {"type":"acp_tool_call","data":{"id":"fixture-tool","title":"Read example","status":"in_progress"}},
            {"type":"acp_tool_call_update","data":{"id":"fixture-tool","title":null,"status":"completed"}},
            {"type":"acp_stop","data":{"reason":"end_turn"}}
        ])
    );
}

#[test]
fn observes_reasoning_context_and_optional_prompt_usage_without_extension_data() {
    let update = |data: Value| {
        json!({"receive":{
            "jsonrpc":"2.0","method":"session/update",
            "params":{"sessionId":"fixture-session","update":data}
        }})
    };
    let mut frames = fixture();
    frames.insert(
        5,
        update(json!({
            "sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"Thinking"},
            "_meta":{"private":"not projected"}
        })),
    );
    frames.insert(6, update(json!({
        "sessionUpdate":"usage_update","used":400,"size":8192,"cost":{"amount":1,"currency":"credits"}
    })));
    frames.insert(
        11,
        update(json!({
            "sessionUpdate":"token_usage","usage":{
                "totalTokens":550,"inputTokens":500,"outputTokens":40,"cachedReadTokens":250,
                "_meta":{"private":"not projected"}
            }
        })),
    );
    let (result, _, observations) = drive(&peer_frames(&frames), &[PROMPT]);
    assert_eq!(result.unwrap(), AcpStopReason::EndTurn);
    let events = serde_json::to_value(observations).unwrap();
    assert_eq!(
        events[0],
        json!({"type":"acp_reasoning","data":{"text":"Thinking"}})
    );
    assert_eq!(
        events[1],
        json!({"type":"acp_context","data":{"used":400,"size":8192}})
    );
    assert_eq!(
        events[6],
        json!({"type":"acp_usage","data":{
            "input_tokens":500, "output_tokens":40, "total_tokens":550, "cached_input_tokens":250
        }})
    );
    assert_eq!(events[7]["type"], "acp_stop");
}

#[test]
fn acp_session_answers_reverse_requests_without_granting_or_replaying() {
    let mut frames = fixture();
    frames.insert(
        5,
        permission_request(
            json!(3),
            "fixture-session",
            json!([
                {"optionId":"allow","kind":"allow_once","name":"Allow once"},
                {"optionId":"persistent","kind":"reject_always","name":"Reject always"},
                {"optionId":"deny","kind":"reject_once","name":"Reject once"}
            ]),
        ),
    );
    frames.insert(
        6,
        json!({"receive":{
            "jsonrpc":"2.0","id":"callback","method":"fs/read_text_file",
            "params":{"sessionId":"fixture-session","path":"/private/fixture"}
        }}),
    );
    frames.insert(
        7,
        permission_request(
            json!(20),
            "fixture-session",
            json!([
                {"optionId":"allow","kind":"allow_once","name":"Allow once"},
                {"optionId":"persistent","kind":"reject_always","name":"Reject always"}
            ]),
        ),
    );
    frames.insert(
        8,
        json!({"receive":{
            "jsonrpc":"2.0","id":21,"method":"_untrusted/private-fixture","params":{}
        }}),
    );
    frames[5]["receive"]["params"]["toolCall"]["kind"] = json!("edit");
    frames[7]["receive"]["params"]["toolCall"]["kind"] = json!("private vendor category");
    let (result, written, observations) = drive(&peer_frames(&frames), &[PROMPT]);
    assert_eq!(result.unwrap(), AcpStopReason::EndTurn);
    assert_eq!(written.len(), 7);
    assert_eq!(written[2]["method"], "session/prompt");
    assert_eq!(
        written[3],
        json!({
            "jsonrpc":"2.0","id":3,"result":{"outcome":{"outcome":"selected","optionId":"deny"}}
        })
    );
    assert_eq!(
        written[4],
        json!({
            "jsonrpc":"2.0","id":"callback","error":{"code":-32601,"message":"Method not found"}
        })
    );
    assert_eq!(written[5]["id"], 20);
    assert_eq!(written[5]["error"]["code"], -32602);
    assert_eq!(written[6]["id"], 21);
    assert_eq!(written[6]["error"]["code"], -32601);
    assert_eq!(
        serde_json::to_value(&observations[..4]).unwrap(),
        json!([
            {"type":"acp_request_denied","data":{
                "method":"session/request_permission","tool_kind":"edit","reason":"permission_policy"
            }},
            {"type":"acp_request_denied","data":{
                "method":"fs/read_text_file","tool_kind":null,"reason":"unsupported_method"
            }},
            {"type":"acp_request_denied","data":{
                "method":"session/request_permission","tool_kind":null,"reason":"no_one_time_rejection"
            }},
            {"type":"acp_request_denied","data":{
                "method":"unknown","tool_kind":null,"reason":"unsupported_method"
            }}
        ])
    );
    let (_, _, turn_observations) = drive(&peer_frames(&fixture()), &[PROMPT]);
    assert_eq!(&observations[4..], turn_observations);
}

#[test]
fn acp_session_ignores_only_well_formed_optional_notifications() {
    let update = |method, params: Value| json!({"receive":{"jsonrpc":"2.0","method":method,"params":params}});
    let original = fixture();
    let mut frames = original.clone();
    frames.insert(1, update("_example/setup", json!({})));
    frames.insert(4, update("$/progress", json!([])));
    frames.insert(7, update("_example/notice", json!({"untrusted":"opaque"})));
    let (result, written, observations) = drive(&peer_frames(&frames), &[PROMPT]);
    let (_, turn_requests, turn_observations) = drive(&peer_frames(&original), &[PROMPT]);
    assert_eq!(result.unwrap(), AcpStopReason::EndTurn);
    assert_eq!(written, turn_requests);
    assert_eq!(observations, turn_observations);

    frames[7]["receive"]["params"] = json!(false);
    assert_error(
        &peer_frames(&frames),
        "invalid ACP optional notification params",
    );
    frames[7] = update("session/unknown", json!({}));
    assert_error(&peer_frames(&frames), "unsupported ACP notification method");
    frames[7] = update(
        "session/update",
        json!({"sessionId":"unrelated","update":{"sessionUpdate":"usage_update","used":0,"size":1}}),
    );
    assert_error(&peer_frames(&frames), "did not match the open session");
}

#[test]
fn acp_session_rejects_malformed_or_out_of_phase_reverse_requests() {
    let options = json!([{"optionId":"deny","kind":"reject_once","name":"Reject once"}]);
    for (index, call, diagnostic) in [
        (
            3,
            permission_request(json!(20), "fixture-session", options.clone()),
            "outside a prompt",
        ),
        (
            5,
            permission_request(json!(20), "other-session", options),
            "did not match the open session",
        ),
        (
            5,
            permission_request(
                json!(20),
                "fixture-session",
                json!([
                    {"optionId":"same","kind":"allow_once","name":"Allow once"},
                    {"optionId":"same","kind":"reject_once","name":"Reject once"}
                ]),
            ),
            "duplicate ACP permission option identity",
        ),
    ] {
        let mut frames = fixture();
        frames.insert(index, call);
        let (result, written, observations) = drive(&peer_frames(&frames), &[PROMPT]);
        assert!(result.unwrap_err().to_string().contains(diagnostic));
        assert_eq!(written.len(), if index == 3 { 2 } else { 3 });
        assert!(observations.is_empty());
    }
}

fn permission_request(id: Value, session: &str, options: Value) -> Value {
    json!({"receive":{
        "jsonrpc":"2.0","id":id,"method":"session/request_permission","params":{
            "sessionId":session,"toolCall":{"toolCallId":"not-yet-observed","rawInput":"private"},
            "options":options
        }
    }})
}

#[test]
fn acp_session_fails_closed() {
    let mut frames = fixture();
    // Reject even null IDs on agent-to-client requests. Never send a callback reply.
    frames[5]["receive"]["id"] = Value::Null;
    let (result, calls, events) = drive(&peer_frames(&frames), &[PROMPT, "not replayed"]);
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("provider-to-client")
    );
    assert_eq!(calls.len(), 3);
    assert!(events.is_empty());

    frames = fixture();
    frames[9]["receive"]["id"] = json!("3");
    let (result, calls, _) = drive(&peer_frames(&frames), &[PROMPT, "not replayed"]);
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("numeric request ID 3")
    );
    assert_eq!(calls.len(), 3);

    let mut frames = peer_frames(&fixture());
    frames.pop();
    assert_error(&frames, "truncated frame");
    assert_error(&"x".repeat(128 * 1024 + 3), "incoming ACP frame");

    frames = peer_frames(&fixture());
    let cancel = CancellationToken::new();
    let mut recorded = 0;
    let mut cleaned = 0;
    let mut sent = Vec::new();
    let outcome = run_session(
        Cursor::new(frames.as_bytes()),
        &mut sent,
        request(&cancel, &[PROMPT, "not sent after cancel"]),
        |_| {
            recorded += 1;
            cancel.cancel();
            Ok(())
        },
        || {
            cleaned += 1;
            Ok(())
        },
    );
    assert!(matches!(outcome, Err(Error::Cancelled)));
    assert_eq!((recorded, cleaned), (1, 1));
    let requests: Vec<Value> = std::str::from_utf8(&sent)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(requests.len(), 4);
    assert_eq!(
        requests[3],
        json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"fixture-session"}})
    );

    let mut recorded = 0;
    let mut cleaned = 0;
    let outcome = run_session(
        Cursor::new(frames.as_bytes()),
        Vec::new(),
        request(&CancellationToken::new(), &[PROMPT]),
        |_| {
            recorded += 1;
            Err(Error::Observation {
                reason: "fixture sink failed".into(),
            })
        },
        || {
            cleaned += 1;
            Err(Error::OutputStreamsRetained)
        },
    );
    match outcome.unwrap_err() {
        Error::AcpCleanup { session, cleanup } => {
            assert!(matches!(
                session.as_deref(),
                Some(Error::Observation { .. })
            ));
            assert!(matches!(cleanup.as_ref(), Error::OutputStreamsRetained));
        }
        error => panic!("missing cleanup and session evidence: {error}"),
    }
    assert_eq!((recorded, cleaned), (1, 1));
}

#[test]
fn acp_session_honors_the_host_deadline_before_dispatch() {
    let cancel = CancellationToken::new();
    let expired = SessionRequest {
        deadline: Instant::now(),
        ..request(&cancel, &[PROMPT])
    };
    let mut written = Vec::new();
    let mut cleaned = 0;
    let outcome = run_session(
        Cursor::new([]),
        &mut written,
        expired,
        |_| panic!("no observations before dispatch"),
        || {
            cleaned += 1;
            Ok(())
        },
    );
    assert!(matches!(outcome, Err(Error::AcpSessionTimedOut)));
    assert_eq!(cleaned, 1);
    assert!(written.is_empty());
}

#[test]
fn acp_session_preserves_observation_boundaries_and_stops_before_more_work() {
    let mut frames = fixture();
    frames[7]["receive"]["params"]["update"]["rawInput"] = json!("not observation data");
    frames[9]["receive"]["result"]["stopReason"] = json!("refusal");
    let (result, requests, events) = drive(&peer_frames(&frames), &[PROMPT, "never sent"]);
    assert_eq!(result.unwrap(), AcpStopReason::Refusal);
    assert_eq!(requests.len(), 3);
    assert_eq!(
        events.last(),
        Some(&AcpEvent::Stop {
            reason: AcpStopReason::Refusal
        })
    );
    assert!(
        !serde_json::to_string(&events)
            .unwrap()
            .contains("not observation data")
    );

    frames[9]["receive"]["result"]["stopReason"] = json!("end_turn");
    frames.push(json!({"receive":{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}}));
    let (result, requests, _) = drive(&peer_frames(&frames), &[PROMPT, "next turn"]);
    assert_eq!(result.unwrap(), AcpStopReason::EndTurn);
    assert_eq!(requests[3]["id"], 4);
    assert_eq!(requests[3]["params"]["sessionId"], "fixture-session");

    frames[5]["receive"]["params"]["sessionId"] = json!("another-session");
    assert_error(&peer_frames(&frames), "did not match the open session");
    frames[5]["receive"]["params"]["sessionId"] = json!("fixture-session");
    frames[8]["receive"]["params"]["update"]["status"] = json!("invented_status");
    assert_error(&peer_frames(&frames), "malformed ACP tool status");
    frames[8]["receive"]["params"]["update"]["status"] = json!("completed");
    frames[6]["receive"]["params"]["update"]["entries"][0]["priority"] = json!("invented");
    assert_error(&peer_frames(&frames), "malformed or oversized ACP plan");
}

#[test]
fn acp_session_bounds_repeated_notifications() {
    let frames = fixture();
    let prefix = peer_frames(&frames[..5]);
    let notification = "{\"jsonrpc\":\"2.0\",\"method\":\"_example/optional\"}\n";
    assert_error(
        &(prefix.clone() + &notification.repeat(8191)),
        "8192 received",
    );
    let mut update = frames[5]["receive"].clone();
    update["params"]["update"]["content"]["text"] = json!("a".repeat(60 * 1024));
    let notification = update.to_string() + "\n";
    let input = prefix + &notification.repeat(140);
    let result = run_session(
        Cursor::new(input.as_bytes()),
        Vec::new(),
        request(&CancellationToken::new(), &[PROMPT]),
        |_| Ok(()),
        || Ok(()),
    );
    assert!(result.unwrap_err().to_string().contains("8 MiB"));
}

#[test]
fn acp_session_frame_limit_excludes_lf_and_crlf_terminators() {
    let rows = fixture();
    let prefix = peer_frames(&rows[..5]);
    let reply = rows[9]["receive"].to_string();
    let padding = " ".repeat(128 * 1024 - reply.len());
    for terminator in ["\n", "\r\n"] {
        let input = format!("{prefix}{reply}{padding}{terminator}");
        let (result, _, _) = drive(&input, &[PROMPT]);
        assert_eq!(result.unwrap(), AcpStopReason::EndTurn);
        assert_error(
            &format!("{prefix}{reply}{padding} {terminator}"),
            "incoming ACP frame exceeds 128 KiB",
        );
    }
}

fn request<'a>(token: &'a CancellationToken, prompts: &'a [&'a str]) -> SessionRequest<'a> {
    SessionRequest {
        cwd: Path::new("/workspace/component"),
        prompts,
        expected_model: None,
        deadline: Instant::now() + Duration::from_secs(30),
        cancellation: token,
    }
}

#[test]
fn reported_model_mismatch_stops_before_prompt_dispatch() {
    for state in [
        json!({"models":{"currentModelId":"unselected"}}),
        json!({"configOptions":[{"category":"model","currentValue":"unselected"}]}),
    ] {
        let mut frames = fixture();
        frames[3]["receive"]["result"]
            .as_object_mut()
            .unwrap()
            .extend(state.as_object().unwrap().clone());
        let mut written = Vec::new();
        let cancel = CancellationToken::new();
        let outcome = run_session(
            Cursor::new(peer_frames(&frames)),
            &mut written,
            SessionRequest {
                expected_model: Some("selected"),
                ..request(&cancel, &[PROMPT])
            },
            |_| Ok(()),
            || Ok(()),
        );
        assert!(outcome.unwrap_err().to_string().contains("different model"));
        assert!(
            !String::from_utf8(written)
                .unwrap()
                .contains("session/prompt")
        );
    }
}

fn fixture() -> Vec<Value> {
    TRANSCRIPT
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn peer_frames(rows: &[Value]) -> String {
    rows.iter()
        .filter_map(|row| row.get("receive"))
        .map(|frame| frame.to_string() + "\n")
        .collect()
}

fn drive(input: &str, prompts: &[&str]) -> (sav::Result<AcpStopReason>, Vec<Value>, Vec<AcpEvent>) {
    let mut written = Vec::new();
    let mut events = Vec::new();
    let cleaned = Cell::new(0);
    let outcome = run_session(
        BufReader::with_capacity(19, Cursor::new(input.as_bytes())),
        &mut written,
        request(&CancellationToken::new(), prompts),
        |event| {
            assert_eq!(cleaned.get(), 0, "observed event after cleanup");
            events.push(event);
            Ok(())
        },
        || {
            cleaned.set(cleaned.get() + 1);
            Ok(())
        },
    );
    assert_eq!(cleaned.get(), 1);
    let written = std::str::from_utf8(&written)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    (outcome, written, events)
}

fn assert_error(input: &str, expected: &str) {
    let (result, _, _) = drive(input, &[PROMPT]);
    let error = result.unwrap_err().to_string();
    assert!(error.contains(expected), "{error}");
}
