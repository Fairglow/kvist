# Unified Configuration Hierarchy and Multi-User Provider Sharing

**Status:** Proposal for human review, establishing a consolidated XDG-compliant
configuration architecture across Kvist, Skott, Sav, and Blad.

## Motivation and Principles

In traditional development toolchains, tools often either:
1. Require duplicating model endpoints, API keys, and local ports into every project.
2. Require a project to be initialized before standalone tools can even be run.
3. Accidentally expose machine-specific URLs and private credentials to version control.

Kvist establishes a consolidated, XDG-compliant configuration architecture guided
by four principles:
- **Configure providers once:** Provider definitions, endpoint addresses, and
  credential references live at user or machine scope in `providers.toml`.
  Providers own credentials; projects, transcripts, and sandboxes never do.
- **Projects declare intent, not infrastructure:** Versioned repository `kvist.toml`
  files bind abstract roles (`navigator`, `developer`, `architect`) to named
  profile aliases. They never contain machine-specific ports or secrets.
- **Multi-user machine efficiency:** Administrators can configure shared local GPU
  endpoints (e.g. system-level llama-server or vLLM) in `/etc/kvist/providers.toml`.
  Every user on the machine inherits these models without configuration.
- **Independent standalone utility:** Tools (`blad`, `skott`, `kvist`) execute
  standalone with zero prior initialization, falling back gracefully to compiled-in
  defaults when configuration files are absent.

## The Consolidated File Set

Kvist consolidates configuration across all tools into five specific files:

| File | Scope | VCS Status | Purpose |
| --- | --- | --- | --- |
| **`providers.toml`** | System (`/etc/kvist/`) or User (`$XDG_CONFIG_HOME/kvist/`) | Never committed | LLM providers, gateway URLs, credential references, context bounds, and profile definitions. |
| **`config.toml`** | System (`/etc/kvist/`) or User (`$XDG_CONFIG_HOME/kvist/`) | Never committed | UI preferences (theme, thinking mode, tool inspection), keybindings, fallback roles. |
| **`kvist.toml`** | Project root (`<project>/kvist.toml`) | Committed to Git | Team contract: component root, review/Forma governance policy, test policies, sandbox mounts, and role-to-profile bindings. |
| **`.kvist/config.toml`** | Project private (`<project>/.kvist/config.toml`) | Gitignored | Developer-private local project overrides (e.g. temporary model or role overrides). |
| **`themes/<name>.toml`** | System (`/etc/kvist/themes/`) or User (`$XDG_CONFIG_HOME/kvist/themes/`) | Never committed | Shared Blad theme definitions for Krona, Bark, and standalone tools. |

## XDG Base Directory Specification Mapping

Following the [XDG Base Directory Specification](https://specifications.freedesktop.org/basedir-spec/basedir-spec-latest.html)
and aligned with [Consolidated Runtime State](runtime-state-and-session-consolidation.md):

- **Configuration (`$XDG_CONFIG_HOME`, defaults to `~/.config`):**
  - `$XDG_CONFIG_HOME/kvist/providers.toml`
  - `$XDG_CONFIG_HOME/kvist/config.toml`
  - `$XDG_CONFIG_HOME/kvist/themes/<name>.toml`
- **System Configuration (`/etc/kvist/` and `$XDG_CONFIG_DIRS`, defaults to `/etc/xdg`):**
  - `/etc/kvist/providers.toml`
  - `/etc/kvist/config.toml`
  - `/etc/kvist/themes/<name>.toml`
- **State (`$XDG_STATE_HOME`, defaults to `~/.local/state`):**
  - `$XDG_STATE_HOME/kvist/logs/` (Standalone rotating diagnostic logs)
  - `$XDG_STATE_HOME/kvist/sessions/` (Standalone ephemeral session state & locks)
  - `$XDG_STATE_HOME/kvist/krona/` (Private per-checkout view bookmarks)
- **Data (`$XDG_DATA_HOME`, defaults to `~/.local/share`):**
  - `$XDG_DATA_HOME/kvist/history.json` (Standalone command input history)
  - `$XDG_DATA_HOME/kvist/transcripts/` (Standalone session transcripts)
- **Cache (`$XDG_CACHE_HOME`, defaults to `~/.cache`):**
  - `$XDG_CACHE_HOME/kvist/syntax_cache/` (Pre-compiled `syntect` syntax caches)
  - `$XDG_CACHE_HOME/kvist/toolchains/` (Downloaded toolchain distributions)

## Cascading Resolution Order

For each supported setting, apply the following layers in descending order.
These are proposed defaults, not a promise that every executable accepts
every flag or setting. Sav resolves model bindings; Maerg owns project
policy; presentation hosts consume Blad themes without taking ownership
of either. Skip project layers for standalone use, and do not let a
preference or override bypass an approved execution policy:

1. **CLI Arguments:** Explicit flags (e.g., `--theme light`, `--model qwen`, `--provider llama-server`).
2. **Environment Variables:** `KVIST_THEME`, `KVIST_PROVIDER`, `KVIST_CONFIG`, `XDG_*`.
3. **Project Local Override:** `<project_root>/.kvist/config.toml` (gitignored).
4. **Project Contract:** `<project_root>/kvist.toml` (committed team contract).
5. **User Global Config:** `$XDG_CONFIG_HOME/kvist/` (`config.toml` and `providers.toml`).
6. **System Wide Config:** `/etc/kvist/` or `$XDG_CONFIG_DIRS/kvist/` (`config.toml` and `providers.toml`).
7. **Built-in Defaults:** Compiled-in fallbacks (e.g. `dark` theme, loopback discovery, default timeouts).

## TOML Schemas

### 1. `providers.toml` (User & System Scope)

```toml
# $XDG_CONFIG_HOME/kvist/providers.toml (or /etc/kvist/providers.toml)
schema_version = 1

[providers.llama-server]
type = "llama-server"
base_url = "http://127.0.0.1:9931"
max_concurrent_requests = 4

[providers.ollama]
type = "ollama"
base_url = "http://127.0.0.1:11434"
max_concurrent_requests = 2

[providers.copilot]
type = "copilot"
max_concurrent_requests = 1

[profiles.qwen38-27b]
provider = "llama-server"
model = "Qwen3.8-27B-UD-Q4_K_XL"
context_limit = 131072
response_reserve = 8192
deadline_secs = 300

[profiles.tiel-coder-35b]
provider = "llama-server"
model = "Tiel-Coder-35B-A3B-MTP-UD-Q4_K_XL"
context_limit = 65536
response_reserve = 8192
deadline_secs = 300

[profiles.fast-navigator]
provider = "llama-server"
model = "Qwen2.5-14B-Instruct"
context_limit = 32768
response_reserve = 4096
deadline_secs = 60
```

### 2. `config.toml` (User & System Scope)

```toml
# $XDG_CONFIG_HOME/kvist/config.toml (or /etc/kvist/config.toml)
schema_version = 1

[ui]
theme = "dark"
# Right-edge vertical scrollbars are omitted by contract across Blad and Krona
# for clean terminal copy-paste; position is shown in the bottom status line.
thinking = "auto-compact"          # "auto-compact" | "collapsed" | "expanded" | "hidden"
tool_view = "detailed"            # "compact" | "detailed" | "in-tab" | "hidden"

[agent.default_roles]
navigator = "fast-navigator"
developer = "tiel-coder-35b"
architect = "qwen38-27b"
security-reviewer = "qwen38-27b"
```

### 3. `kvist.toml` (Project Contract Scope)

```toml
# <project_root>/kvist.toml (Committed to Git)
schema_version = 1
component_root = "."

[vcs]
kind = "auto"

[review]
required = true                    # ADR-0002 advisory document review gate

[forma]
require_proposal_for_contract_changes = false  # true enforces Forma RFC on direct human contract accepts

[sandbox]
schema_version = 1
# Operator-selected runner; never a system-wide /usr/local/bin path.
runner = "/home/operator/.kvist/bin/galla"
backend = "/usr/bin/bwrap"
network = "deny"

[test_policy]
schema_version = 1
timeout_seconds = 1800
max_output_bytes = 1048576

[agent.roles]
navigator = { profile = "fast-navigator" }
developer = { profile = "tiel-coder-35b" }
architect = { profile = "qwen38-27b" }
security-reviewer = { profile = "qwen38-27b" }
```

## Multi-User Machine Sharing Example

On a shared machine (e.g. workstation with local GPUs):
1. **Administrator:** Installs a persistent `llama-server` listening on `127.0.0.1:9931`.
2. **Administrator:** Writes `/etc/kvist/providers.toml` defining provider `llama-server` and profiles `qwen38-27b` and `tiel-coder-35b`.
3. **Users (Alice, Bob, etc.):** Run `kvist`, `skott`, or `blad`.
   - Without running any setup, Alice's project `kvist.toml` references `profile = "qwen38-27b"`.
   - The runtime finds the profile in `/etc/kvist/providers.toml` locally.
     Opening Krona does not connect or probe. `:setup [PROFILE]` discloses
     the binding, `:check` optionally tests it, and `:enable` separately
     grants inference for the current window.
   - A private provider continues to manage its authentication; Alice can
     add a user-level profile definition without putting the secret in Kvist.

## Standalone Zero-Setup Tool Invariants

- **`blad`:** Requires no project files, no initialized state, and no network. Run `blad /etc/hosts` or `blad diff.patch`. Reads theme from `$XDG_CONFIG_HOME/kvist/config.toml` if present; otherwise renders using built-in terminal defaults.
- **`skott`:** Run `skott --cwd /some/directory`. Loads models from user or system `providers.toml`. If none are configured, offers the wizard and writes the selected provider to `$XDG_CONFIG_HOME/kvist/providers.toml`.
- **`kvist`:** Bare terminal launch opens Krona offline, even outside a
  project. In the current workspace, `:bark` exposes settings and the
  normal Maerg commands; provider provisioning can use standalone
  `sav setup`. Future settings panels must reuse those owners, keep the
  navigator binding independent of protected roles, and preserve
  `kvist shell` and direct CLI workflows. See [Onboarding](greenfield-onboarding-and-project-acceptance.md)
  for the proposed pre-init and adoption flows.
