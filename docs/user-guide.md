# Standalone Agent Runtime: User Guide

`sav` is a bounded, host-supervised Linux execution harness and inference client for AI agents and language models. It operates completely independently of the Kvist workflow engine, providing:

1. **Deterministic Host-Process Supervision:** Non-interactive, process-group-isolated execution with wall-clock timers, idle detectors, output bounds, and repetition breakers.
2. **Direct Local Model Transport:** Zero-dependency HTTP streaming against local inference backends (`llama-server`, `Ollama`) with slot-allocation, time-to-first-token (TTFT), and inter-token cadence watchdogs.
3. **Structured Grammar-Constrained Sampling:** Dynamic compilation of JSON Schemas and tool definitions into native GBNF (GGML BNF) grammars passed directly to `llama-server`.
4. **Multi-Tier Loop Detection Engine:** Turn-level Action Hash Ring (Tier 1), environment observation invariant tracker (Tier 2), and N-gram reasoning similarity detector (Tier 3) with progressive soft corrections and temperature jitter.
5. **Deterministic Session Trajectory Journaling & Replay:** Structured `.jsonl` event stream recording and turn-by-turn trajectory inspection (`sav replay`).

---

## 1. Quick Start

### 1.1 Building and Installing

`sav` is built as both a library crate and a standalone CLI binary named `sav`.

To build the executable in release mode:

```bash
cargo build --release -p kvist-sav
```

The resulting binary will be located at `target/release/sav`. You can install it into your `$PATH` via:

```bash
cargo install --path sav
```

Verify the installation:

```bash
sav --version
sav --help
```

---

### 1.2 Interactively Configuring a Provider Profile

The quickest way to configure your local or CLI providers is via the interactive setup wizard:

```bash
sav setup
```

The wizard will:
1. Discover models from the explicitly selected local endpoint or provider executable (`llama-server`, `Ollama`, `copilot`, `gemini`).
2. Test connection and model readiness with a qualification prompt.
3. Persist a typed shared profile in `~/.config/sav/registry.toml`.

`skott --setup [--registry PATH]` runs the same wizard without requiring a
Skott configuration. `kvist agent setup` stores role/profile references, not
copies. Qualification discloses host authority and possible billing; it never
authorizes subsequent execution.

The registry distinguishes native transports from external coding agents.
Copilot/Gemini discovery does not expose them as native inference providers.
Skott uses shared native runtime mechanisms for interactive/headless work;
maerg retains its protected broker, approved context and canonical evidence.
`sav` remains a setup, inference and supervision client, not a second
native agent engine.

### Live inspection and steering

Native Skott prompts and protected Kvist attempts report a private shared
diagnostic journal path. `skott --attach PATH` follows it in a terminal without
loading providers/tools; nonterminal attachment prints a bounded snapshot and
`--follow` waits for more records. Closing the viewer never cancels execution.
EOF without a terminal record means incomplete, not successful completion.

For explicit controls, start native Skott with `--allow-control` or use
`kvist task run . TASK_ID --allow-control`. Supply the separately reported
socket with `skott --attach PATH --control SOCKET`. Viewer `c` requests
cancellation and `g` composes supplemental guidance. Nonterminal controls use
`--cancel-run` or `--guide TEXT`. A queued reply is not model-context delivery.
Guidance interrupts generation/backoff but never an executing effect, preserves
task budgets and grants, and cannot silently become a replacement task.
Cancellation cannot undo effects or authorize replay. Protected acquisition and
verification retain their existing bounded timeout/signal behavior. Automatic
model-requested provisioning is refused before effects until exact identity
binding and mediated vendor repacking exist; it never falls back to host
package managers. Explicit human `kvist vendor` remains separate. Protected
model text deltas require `--stream`; other progress is journaled without it.

Protected agents can submit `report_result` with a summary and references to
files they changed. Reads and no-op writes do not count. Kvist still owns
verification and completion; for independent audits and reviews it writes a
timestamped report without granting the reviewer write tools.
Use `propose_decision` for a concrete choice that needs human authority.
Oversized tool proposals are rejected before dispatch, with guidance to
shrink the proposal or reissue it in fresh context. If recovery is exhausted,
continuous execution leaves that task pending for a later run, reports the
deferral, and continues independent work when the attempt is reconciled.
Exhausted transient model failures also defer the affected task; isolated
proposal errors receive focused correction before a task is blocked.

After setup, pick the saved Copilot or Gemini profile in Skott's model menu
or start Skott with `--model NAME`. You can open the editor without supplying
a prompt. Skott shows reasoning, tool activity and usage as the agent reports
them. GitHub-hosted `gpt-6.2-sol` always refers to the Copilot account model.
It requires provider sign-in, not a local inference server or credentials in
Skott. For Galla, the [built-in Rust relay](../skott/CONTRACT.md#hosted-provider-relay)
starts on demand. Only model messages cross it; all agent tools run in Galla
with no outside networking. Hosted runs also need a pinned effect runtime
and a provider-owned inference service. **A Copilot subscription connector
is not yet included**; signing in, running setup, or pinning the CLI alone
does not enable hosted inference in Galla. No editor or relay install is needed.
`skott --model gpt-6.2-sol --allow-host-execution` instead runs the same
selection in Copilot's non-interactive prompt mode with **HOST UNCONFINED**
privileges and enables Copilot's `--yolo`: tools, paths, and URLs are
automatically approved. Copilot trust and organization policies still apply.
Use this only when you intend to grant the agent full host access. Gemini's
approval behavior is unchanged. Add `--acp` to opt into host ACP, where Skott
denies additional permissions. For interactive host work that needs approval
prompts, run Copilot directly in the workspace. Copilot then owns the session
and permissions; Skott does not journal it. Neither scope falls back.

Prompt runs report wall time and available turn, tool, and token counts.
Copilot can also show provider-emitted reasoning summaries, file paths, and
command names. Raw tool arguments and output are not shown or journaled.

To run the Copilot CLI inside Galla with a local model, configure a
[separate launcher ID](../skott/CONTRACT.md#named-acp-launcher-profiles)
such as `[external_acp.copilot-local]` in the active `skott.toml`. Use a
running local Chat Completions server and an owner-private disposable
workspace (`--cwd DIR`), not the live Git checkout.

---

### 1.3 Running a Direct Local Model Inference

Send a prompt directly to a running `llama-server` or `Ollama` instance:

```bash
# Query Ollama with streaming output
sav model 
  --provider ollama 
  --endpoint http://127.0.0.1:11434 
  --model qwen2.5-coder:7b 
  --stream 
  "Write a Rust function that calculates SHA-256 digests."
```

```bash
# Query llama-server with reasoning display
sav model 
  --provider llama-server 
  --endpoint http://127.0.0.1:8080 
  --model deepseek-r1 
  --show-reasoning 
  --stream 
  "Explain how bubblewrap namespaces isolate process trees."
```

---

### 1.4 Executing a Command under Bounded Host Supervision

Execute any agent script or command line under supervision, ensuring it cannot hang, loop, or consume unbounded output:

```bash
# Supervise an agent run with automatic loop detection and restart policy
sav run 
  --command "python3 run_agent.py --prompt {prompt}" 
  --detect-loops 
  --idle-timeout 60 
  --max-retries 2 
  --allow-host-execution 
  "Analyze dependencies in src/ and generate a security audit report."
```

---

### 1.5 Replaying a Historical Execution Trajectory

Step through and inspect an agent trajectory journal (`.jsonl`) generated during execution:

```bash
# Inspect the entire trajectory
sav replay session_run.jsonl

# Inspect up to turn 3 in machine-readable JSON format
sav replay --max-turns 3 --json session_run.jsonl
```

---

## 2. Configuration & Profiles

### 2.1 Configuration File Location

`sav` reads profile configurations from the following location in order of precedence:
1. Explicit path supplied via `--registry <PATH>`.
2. Project `.kvist/providers.toml`.
3. `$XDG_CONFIG_HOME/sav/registry.toml` or `$HOME/.config/sav/registry.toml`.

Complete definitions override by case-sensitive name; fields are never merged.
Reads perform no endpoint or process probes. There is no retired-schema fallback.

---

### 2.2 Profile Schema

Profiles distinguish native model transport from whole external agents:

```toml
schema_version = 1

[profiles.local-llama.backend]
kind = "native"
provider = "llama-server"
base_url = "http://127.0.0.1:9931"
model = "default"

[profiles.qwen-coder.backend]
kind = "native"
provider = "ollama"
model = "qwen2.5-coder:7b"
context_limit = 32768

[profiles.copilot-cli.backend]
kind = "external-agent"
provider = "copilot"
executable = "copilot"
arguments = ["--prompt", "{prompt}", "--silent", "--model", "auto"]
model = "auto"

[profiles.gemini-cli.backend]
kind = "external-agent"
provider = "gemini"
executable = "gemini"
arguments = ["--prompt", "{prompt}", "--output-format", "text"]
```

---

### 2.3 Template Placeholders

Explicit `--command` templates retain shell-free command rendering.
External registry profiles instead use literal `arguments`: `{prompt}`,
`{model}`, `{cwd}`, and `{reasoning_effort}` substitute once, while an entire
`"{context_files}"` argument expands into separate path arguments. Inserted
values are never interpreted as more placeholders or shell syntax.

`sav run --context PATH` names an artifact in the prompt without attaching
it. Omit `{context_files}` from command templates and external profile
arguments when using `--context`; let a tool-capable agent read the path.

| Placeholder | Description |
| :--- | :--- |
| `{prompt}` | The raw, unescaped operator-authored prompt text. |
| `{prompt_json}` | The prompt safely encoded as a JSON string literal (including quotes and escapes), suitable for embedding into JSON payloads. |
| `{target_directory}` | The target working directory where the agent should operate (defaults to `.`). |
| `{reasoning_effort}` | Reasoning effort level (`none`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max`). |

---

### 2.4 Supervision Policy Settings

When running supervised processes (`sav run`), the harness applies strict bounds:

* **Idle Timeout (`--idle-timeout <SECONDS>`):** Maximum duration (default: 900s) allowed to elapse without bytes emitted on standard output or standard error. Prevents hanging processes waiting on unmonitored stdin.
* **Attempt Timeout:** Optional maximum wall-clock duration permitted for a single attempt.
* **Output Bound (`--max-output-bytes <BYTES>`):** Cumulative stdout and stderr bytes allowed before terminating the attempt (default: 1 MiB).
* **Retry Limit (`--max-retries <COUNT>`):** Raw `--command` execution defaults to three supervised restarts. Typed external-agent profiles default to zero and reject positive values before spawning: uncertain effects must not be replayed.
* **Loop Detection (`--detect-loops`):** Enables sliding stream cycle analysis and repetition detection.
* **Host Execution Acknowledgement (`--allow-host-execution`):** Required security flag acknowledging that commands are executed directly on the host rather than inside a container or sandbox namespace.

Native `sav model --profile NAME` honors the stricter configured and CLI
timeout/output bounds. Explicit profile-mode slot/first-token watchdog
overrides are rejected instead of silently ignored.

---

## 3. Core Capabilities & Usage Examples

### 3.1 Use Case: Direct Local Inference with Hardware Watchdogs

Local inference engines running on consumer GPUs or CPUs frequently suffer from driver freezes, context allocation stalls, or prefill deadlocks. `sav` integrates three hardware watchdogs directly into its transport layer:

```
[Prompt Sent] ---> [Slot Allocation Timeout (15s)]
                         | (Slot allocated & HTTP 200)
                         v
                   [Time-to-First-Token TTFT (45s)]
                         | (First token chunk arrives)
                         v
                   [Inter-Token Cadence Watchdog (Configurable)]
                         | (Stream continues to completion)
                         v
                   [Terminal Turn Emitted]
```

#### Example: CLI Invocation
```bash
sav model 
  --provider llama-server 
  --endpoint http://127.0.0.1:8080 
  --model default 
  --timeout 120 
  --stream 
  "Refactor the error handling module in src/error.rs."
```

If the server stalls while allocating context slots, `sav` detects the freeze, drops the socket connection immediately (releasing server resources), and reports:
```
error: slot allocation timed out after 15s
```

---

### 3.2 Use Case: Grammar-Constrained Sampling via GBNF

To guarantee that a local model never generates invalid syntax, unclosed quotes, or missing JSON fields, `sav` compiles JSON Schema constraints into native GBNF (GGML BNF) grammar rules:

#### Step 1: Create a JSON Schema (`schema.json`)
```json
{
  "type": "object",
  "properties": {
    "action": {
      "type": "string",
      "enum": ["read", "write", "patch", "delete"]
    },
    "path": {
      "type": "string"
    },
    "line_number": {
      "type": "integer"
    }
  },
  "required": ["action", "path"]
}
```

#### Step 2: Query with Sampler-Level Enforcement
```bash
sav model 
  --provider llama-server 
  --endpoint http://127.0.0.1:8080 
  --model default 
  --output-schema "$(< schema.json)" 
  "Identify the entrypoint file in this repository."
```

`sav` compiles the schema into GBNF and injects it into the `/v1/chat/completions` payload:
```bnf
root_action_1 ::= (""read"" ws | ""write"" ws | ""patch"" ws | ""delete"" ws)
root_line_number_2 ::= integer
root_path_3 ::= string
root_4 ::= "{" ws ""action"" ws ":" ws root_action_1 "," ws ""line_number"" ws ":" ws root_line_number_2 "," ws ""path"" ws ":" ws root_path_3 "}" ws
root ::= root_4
```
The model's logits are constrained during sampling; generating responses that violate the schema is mathematically impossible.

---

### 3.3 Use Case: Bounded Process Supervision & Repetition Breakers

When running external coding agents (such as Aider, Cline, Goose, or custom Python agents), unsupervised processes can enter infinite retry loops, emit endless error cascades, or hang waiting for terminal input.

`sav run` supervises the process:
* Spawns the process in its own detached process group (`setsid`).
* Monopolizes child process reaping: on timeout or termination, sends `SIGTERM`, waits a drain period, and enforces cleanup with `SIGKILL` across the entire process group (`kill -9 -<pgid>`).
* Emits supervisor retry context warning the next attempt about prior side effects.

```bash
sav run 
  --command "aider --message {prompt}" 
  --idle-timeout 30 
  --max-retries 2 
  --detect-loops 
  --allow-host-execution 
  "Fix failing unit tests in tests/unit.rs"
```

If the agent emits identical repetitive error lines (e.g. repeating `error: cannot find value in scope`), the supervisor terminates the run, increments the attempt counter, and restarts with an advisory prompt:
```
[supervisor] retrying after a repetition loop (attempt 2/3)
[Supervisor retry context]
This is attempt 2 after the prior attempt ended because of a repetition loop.
The prior attempt may have changed files or external systems.
Inspect and reconcile current state before repeating any non-idempotent action.
```

---

### 3.4 Use Case: Trajectory Journaling and Step-Through Replay

The runtime records every turn, action, observation, and metric to a structured `.jsonl` journal:

```jsonl
{"event":"session_start","session_id":"run_482","task_id":"refactor-auth","timestamp":1772899200}
{"event":"turn_start","turn":1,"timestamp":1772899201}
{"event":"prompt_eval","turn":1,"cached_tokens":2048,"new_tokens":120,"eval_duration_ms":110}
{"event":"model_reasoning","turn":1,"reasoning":"Checking database connection settings."}
{"event":"tool_dispatch","turn":1,"call_id":"c1","tool":"fs_read","args":{"path":"config.json"},"action_hash":"sha256:7f83b165..."}
{"event":"tool_result","turn":1,"call_id":"c1","tool":"fs_read","stdout":"{"port": 5432}","stderr":"","exit_code":0,"bytes":16,"state_mutated":false}
{"event":"turn_finish","turn":1,"output_tokens":32,"finish_reason":"tool_calls"}
{"event":"session_finish","session_id":"run_482","task_id":"refactor-auth","total_turns":1,"total_tokens":2200,"success":true}
```

#### Replaying the Session
You can replay and inspect historical trajectories for regression testing or offline debugging:

```bash
# Human-readable step-through
sav replay run_482.trajectory.jsonl

# Output:
# Replaying session `run_482` for task `refactor-auth`:
# Total events: 8, Replayed turns: 1, Tool calls: 1
# ------------------------------------------------------------
# [SessionStart] id=run_482 task=refactor-auth time=1772899200
#
# --- Turn 1 (time=1772899201) ---
# [Turn 1 PromptEval] new_tokens=Some(120) cached_tokens=Some(2048)
# [Turn 1 Reasoning]: Checking database connection settings.
# [Turn 1 ToolDispatch] fs_read (hash: sha256:7f83b165...)
#   args: {"path":"config.json"}
# [Turn 1 ToolResult] fs_read exit_code=0 bytes=16 mutated=false
# [Turn 1 Finish] reason=tool_calls output_tokens=Some(32)
#
# [SessionFinish] turns=1 tokens=2200 success=true
```

---

## 4. Rust Library API Guide

If you are embedding `sav` directly into your own Rust applications, add the dependency to your `Cargo.toml`:

```toml
[dependencies]
sav = { path = "sav" }
serde_json = "1.0"
```

### 4.1 Multi-Tier Loop Detection with `ActionHashRing`

Use `ActionHashRing` to prevent models from getting trapped in repetitive action cycles:

```rust
use sav::{
    ActionHashRing, LoopDecision, compute_action_hash, compute_observation_hash,
};
use serde_json::json;

fn main() {
    let mut ring = ActionHashRing::new();

    // 1. Proposed action from the model
    let tool_name = "read_file";
    let arguments = json!({ "path": "src/main.rs" });
    let action_hash = compute_action_hash(tool_name, &arguments);

    // 2. Check if action triggers an identical cycle
    match ring.check_proposed_action(&action_hash) {
        LoopDecision::Proceed => {
            // Action is safe to execute
            ring.record_action(action_hash, tool_name.to_string());

            // 3. Execute tool and record observation hash
            let stdout = b"fn main() {}";
            let stderr = b"";
            let obs_hash = compute_observation_hash(stdout, stderr);
            
            if let LoopDecision::SoftCorrection { rejection_message, .. } = ring.record_observation(obs_hash) {
                // Tier 2: Output invariant detected! Inject soft correction into next prompt.
                println!("{rejection_message}");
            }
        }
        LoopDecision::SoftCorrection { rejection_message, .. } => {
            // Tier 1: Soft-reject repetitive action without executing it
            println!("{rejection_message}");
        }
        LoopDecision::TemperatureJitter { jittered_temperature, rejection_message, .. } => {
            // Tier 2: Repeated stall; elevate temperature dynamically
            println!("Elevating temperature to {jittered_temperature}");
            println!("{rejection_message}");
        }
        LoopDecision::CircuitBreaker { reason, .. } => {
            // Tier 3: Hard abort after 4 consecutive stalled turns
            eprintln!("Aborting run: {reason}");
        }
    }
}
```

---

### 4.2 Compiling Tool Definitions to GBNF

```rust
use sav::{ToolDefinition, compile_tools_schema};
use serde_json::json;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let tools = vec![
        ToolDefinition {
            name: "fs_read".to_owned(),
            description: "Read file contents".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "offset": { "type": "integer" },
                    "limit": { "type": "integer" }
                },
                "required": ["path"]
            }),
        },
        ToolDefinition {
            name: "shell_exec".to_owned(),
            description: "Execute bash command".to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string" }
                },
                "required": ["command"]
            }),
        },
    ];

    let gbnf_grammar = compile_tools_schema(&tools)?;
    println!("Compiled GBNF Grammar:
{gbnf_grammar}");
    Ok(())
}
```

---

### 4.3 Direct HTTP Transport with TTFT and Cadence Watchdogs

```rust
use std::time::Duration;
use sav::{
    CancellationToken, DirectModelTransport, LocalModelProvider, ModelMessage, ModelRequest, ToolChoice,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let transport = DirectModelTransport::new(
        LocalModelProvider::LlamaServer,
        "http://127.0.0.1:8080",
        Duration::from_secs(60),
        1024 * 1024,
    )?
    .with_slot_timeout(Duration::from_secs(10))
    .with_ttft_timeout(Duration::from_secs(30))
    .with_cadence_timeout(Duration::from_secs(5));

    let request = ModelRequest {
        model: "default".to_owned(),
        messages: vec![
            ModelMessage::System("You are a helpful coding assistant.".to_owned()),
            ModelMessage::User("Print numbers 1 to 10 in Rust.".to_owned()),
        ],
        tools: Vec::new(),
        tool_choice: ToolChoice::None,
        reasoning_effort: None,
        output_schema: None,
    };

    let cancellation = CancellationToken::new();

    // Stream tokens with real-time watchdogs
    transport.stream(&request, &cancellation, &mut |event| {
        match event {
            sav::ModelStreamEvent::TextDelta(text) => print!("{text}"),
            sav::ModelStreamEvent::ReasoningDelta(r) => eprint!("{r}"),
            _ => {}
        }
        Ok(())
    })?;

    println!();
    Ok(())
}
```

---

## 5. Security & Isolation Considerations

* **Host Process Authority:** `sav` operates on the host machine. While it enforces strict process group reaping (`setsid` + `SIGKILL`), CPU quotas, and output size caps, it does not create container or filesystem namespaces on its own. For root filesystem isolation or network containment, use Kvist's `galla` boundary or bubblewrap (`bwrap`).
* **Environment Redaction:** Secret environment variables and sensitive API tokens should not be embedded directly into command lines; use credential files or stdin streaming where feasible.
* **Bounded Staging:** Always configure `--max-output-bytes` and `--idle-timeout` on long-running commands to avoid filling disk partitions with runaway log generation.
