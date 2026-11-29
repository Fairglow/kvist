use agent_client_protocol_schema::v1::{
    InitializeRequest, InitializeResponse, NewSessionRequest, NewSessionResponse, PromptRequest,
    PromptResponse, SessionNotification, SessionUpdate, StopReason,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

const TRANSCRIPT: &str = include_str!("fixtures/acp-v1-turn.jsonl");

#[test]
fn acp_fixture_payloads_decode_with_pinned_v1_schema() {
    let frames: Vec<Value> = TRANSCRIPT
        .lines()
        .map(|line| serde_json::from_str(line).expect("fixture frame"))
        .collect();
    let init: InitializeRequest = decode(&frames[0]["send"], "params");
    let initialized: InitializeResponse = decode(&frames[1]["receive"], "result");
    assert_eq!(init.protocol_version, initialized.protocol_version);
    let open: NewSessionRequest = decode(&frames[2]["send"], "params");
    assert!(open.mcp_servers.is_empty());
    let opened: NewSessionResponse = decode(&frames[3]["receive"], "result");
    let prompt: PromptRequest = decode(&frames[4]["send"], "params");
    assert_eq!(prompt.session_id, opened.session_id);

    let updates: Vec<_> = frames[5..9]
        .iter()
        .map(|frame| {
            let update: SessionNotification = decode(&frame["receive"], "params");
            assert_eq!(update.session_id, opened.session_id);
            update.update
        })
        .collect();
    assert!(matches!(
        updates.as_slice(),
        [
            SessionUpdate::AgentMessageChunk(_),
            SessionUpdate::Plan(_),
            SessionUpdate::ToolCall(_),
            SessionUpdate::ToolCallUpdate(_)
        ]
    ));
    let stopped: PromptResponse = decode(&frames[9]["receive"], "result");
    assert_eq!(stopped.stop_reason, StopReason::EndTurn);
}

fn decode<T: DeserializeOwned>(frame: &Value, member: &str) -> T {
    serde_json::from_value(frame[member].clone()).expect("fixture payload matches ACP v1")
}
