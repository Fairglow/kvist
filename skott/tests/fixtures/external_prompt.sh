#!/bin/sh
case "$1" in
    --model=gemini-test)
        [ "$2" = "--output-format=json" ] && [ "$3" = "--approval-mode=auto_edit" ] &&
            [ "$4" = "--prompt=fixture Gemini" ] && [ "$#" -eq 4 ] || exit 31
        printf 'gemini\n' >> launches
        printf '%s\n' '{"response":"Gemini fixture answer","stats":{"models":{"one":{"tokens":{"input":9,"prompt":12,"candidates":6,"total":20,"cached":3}},"two":{"tokens":{"prompt":4,"candidates":1,"total":5}}},"tools":{"totalCalls":3}}}'
        exit 0 ;;
    --model=gpt-6.2-sol) ;;
    *) exit 32 ;;
esac
[ -z "${COPILOT_OFFLINE+x}${COPILOT_MODEL+x}${COPILOT_PROVIDER_BASE_URL+x}${COPILOT_ALLOW_ALL+x}${COPILOT_ASSISTED_APPROVAL+x}" ] || exit 33
yolo=0
prompt=
for arg do
    case "$arg" in
        --yolo) yolo=$((yolo + 1)) ;;
        --prompt=*) [ -z "$prompt" ] || exit 34; prompt=${arg#--prompt=} ;;
        --model=gpt-6.2-sol|--reasoning-effort=high|--output-format=json|--stream=off|--disable-builtin-mcps|--disable-client-telemetry|--no-auto-update|--no-ask-user) ;;
        *) exit 35 ;;
    esac
done
[ "$yolo" -eq 1 ] || exit 36
newline='
'
prompt=${prompt%"$newline"}
printf 'copilot\n' >> launches
if [ "$prompt" = "fixture model mismatch" ]; then
    printf '%s\n' '{"type":"session.start","data":{"selectedModel":"wrong-model"}}'
    exit 0
fi
if [ "$prompt" = "fixture wait" ]; then
    printf '%s\n' \
        '{"type":"session.start","data":{"selectedModel":"gpt-6.2-sol"}}' \
        '{"type":"tool.execution_start","data":{"toolCallId":"wait-1","toolName":"wait-fixture"}}'
    exec sleep 5
fi
printf '%s\n' \
    '{"type":"session.start","data":{"selectedModel":"gpt-6.2-sol"}}' \
    '{"type":"session.info","data":{"message":"private startup warning"}}' \
    '{"type":"assistant.turn_start","data":{}}' \
    '{"type":"assistant.reasoning","data":{"content":"Fixture reasoning summary"}}' \
    '{"type":"tool.execution_start","data":{"toolCallId":"call-1","toolName":"bash","arguments":{"command":"cargo test private-shell-argument"}}}'
printf '{"type":"unknown_extension","data":{"private":"%05000d"}}\r\n' 0
case "$prompt" in
    'fixture permission denied')
        printf '%s\n' \
            '{"type":"tool.execution_complete","data":{"toolCallId":"call-1","success":false,"error":{"code":"denied","message":"private denial details"}}}' \
            '{"type":"assistant.message","data":{"phase":"final_answer","content":"Fixture could not finish"}}' \
            '{"type":"assistant.turn_end","data":{}}' \
            '{"type":"result","exitCode":0}'
        exit 0 ;;
    '--fixture literal $(touch should-not-exist)'|'fixture missing result'|'fixture process exit')
        printf '%s\n' \
            '{"type":"tool.execution_complete","data":{"toolCallId":"call-1","success":true}}' \
            '{"type":"tool.execution_start","data":{"toolCallId":"call-2","toolName":"edit","arguments":{"path":"src/lib.rs","new_str":"private file content"}}}' \
            '{"type":"tool.execution_complete","data":{"toolCallId":"call-2","success":true,"result":{"content":"private tool output"}}}' \
            '{"type":"assistant.usage","data":{"inputTokens":20,"outputTokens":3,"cacheReadTokens":8}}' \
            '{"type":"assistant.usage","data":{"inputTokens":10,"outputTokens":7,"cacheReadTokens":2}}' ;;
    *) exit 37 ;;
esac
printf '%s\n' \
    '{"type":"assistant.message","data":{"phase":"final_answer","content":"Copilot fixture answer"}}' \
    '{"type":"assistant.turn_end","data":{}}'
if [ "$prompt" = "fixture missing result" ]; then exit 0; fi
if [ "$prompt" = "fixture process exit" ]; then exit 7; fi
printf '%s' '{"type":"result","exitCode":0}'
