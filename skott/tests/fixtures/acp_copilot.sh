#!/bin/sh
case "$1" in
    --version) printf 'fixture Copilot 1.0\n'; exit 0 ;;
    --prompt) printf 'OK\n'; exit 0 ;;
    --acp) ;;
    *) exit 20 ;;
esac

IFS= read -r line && case "$line" in *'"initialize"'*) ;; *) exit 21 ;; esac
if [ "$#" -eq 1 ]; then
    printf '%s\n' '{"jsonrpc":"2.0","id":0,"result":{"protocolVersion":1}}'
    IFS= read -r line && case "$line" in *'"session/new"'*) ;; *) exit 22 ;; esac
    printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"sessionId":"fixture","models":{"availableModels":[{"modelId":"gpt-6.2-sol","name":"Fixture Model"}],"currentModelId":"gpt-6.2-sol"}}}'
    exit 0
fi

[ "$2" = "--model=gpt-6.2-sol" ] || exit 23
[ "$6" = "--reasoning-effort" ] && [ "$7" = "high" ] || exit 24
[ -z "${COPILOT_OFFLINE+x}${COPILOT_MODEL+x}${COPILOT_PROVIDER_BASE_URL+x}${COPILOT_PROVIDERS_CONFIG+x}" ] || exit 27
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
IFS= read -r line && case "$line" in *'"session/new"'*) ;; *) exit 25 ;; esac
printf '%s\n' \
    '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Fixture startup warning"}}}}' \
    '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"fixture"}}'
IFS= read -r line || exit 26
case "$line" in
    *'"session/prompt"'*'fixture prompt blocked'*)
        blocked=true
        set -- execute
        printf '%s\n' \
            '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Starting fixture work"}}}}' \
            '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"tool_call","toolCallId":"permission-1","title":"Run fixture check","status":"pending"}}}'
        ;;
    *'"session/prompt"'*'fixture prompt'*) blocked=false; set -- edit edit execute ;;
    *) exit 26 ;;
esac
printf 'dispatched\n' >> launches
printf '%s\n' '{"jsonrpc":"2.0","method":"_fixture.example/optional","params":{"private":"not an observation"}}'
index=0
for kind do
    index=$((index + 1))
    id="permission-$index"
    printf '{"jsonrpc":"2.0","id":"%s","method":"session/request_permission","params":{"sessionId":"fixture","toolCall":{"toolCallId":"%s","kind":"%s","title":"private permission title","locations":[{"path":"/private/permission-path"}],"rawInput":"private permission args"},"options":[{"optionId":"allow","kind":"allow_once","name":"Allow once"},{"optionId":"deny","kind":"reject_once","name":"Reject once"}]}}\n' "$id" "$id" "$kind"
    IFS= read -r line || exit 28
    case "$line" in *"\"id\":\"$id\""*) ;; *) exit 28 ;; esac
    case "$line" in *'"optionId":"deny"'*) ;; *) exit 28 ;; esac
    case "$line" in *'"outcome":"selected"'*) ;; *) exit 28 ;; esac
done
if [ "$blocked" = true ]; then
    printf '%s\n' \
        '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"tool_call_update","toolCallId":"permission-1","status":"failed"}}}' \
        '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Info: Operation cancelled by user"}}}}' \
        '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
    exit 0
fi
printf '%s\n' \
    '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"Thinking fixture\n\n"}}}}' \
    '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"tool_call","toolCallId":"tool-1","title":"Read fixture","rawInput":"private tool arguments"}}}' \
    '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"tool_call_update","toolCallId":"tool-1","status":"completed"}}}' \
    '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"usage_update","used":1024,"size":8192}}}' \
    '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Fixture answer"}}}}' \
    '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":{"sessionUpdate":"token_usage","usage":{"totalTokens":1051,"inputTokens":1000,"outputTokens":51}}}}' \
    '{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}'
