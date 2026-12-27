# rust-code

[![Crates.io](https://img.shields.io/crates/v/rust-code)](https://crates.io/crates/rust-code)
[![GitHub Release](https://img.shields.io/github/v/release/fortunto2/rust-code)](https://github.com/fortunto2/rust-code/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

`rust-code` is a terminal coding agent written in Rust.

It combines a Ratatui-based TUI, typed tool execution, fuzzy navigation, session history, and an SGR-driven agent loop so you can work on a codebase without leaving the terminal.

![Fuzzy File Search with preview](docs/assets/screenshot-file-search.png)

<p align="center">
  <img src="docs/assets/screenshot-bg-tasks.png" width="32%" alt="BG Tasks — realtime tmux preview">
  <img src="docs/assets/screenshot-symbols.png" width="32%" alt="Project Symbols">
  <img src="docs/assets/screenshot-skills.png" width="32%" alt="Skills Browser">
</p>

## Install

Homebrew (macOS, auto-installs tmux):

```bash
brew install fortunto2/tap/rust-code
```

One-liner (downloads binary + installs dependencies via `doctor`):

```bash
curl -fsSL https://raw.githubusercontent.com/fortunto2/rust-code/master/install.sh | bash
```

From crates.io:

```bash
cargo install rust-code
rust-code doctor --fix   # installs tmux, ripgrep, etc.
```

Run it:

```bash
rust-code                                          # interactive TUI
rust-code -p "Find the bug in src/main.rs"         # headless mode
rust-code --resume                                 # continue last session
rust-code --resume "refactor"                      # fuzzy-search sessions by topic
rust-code -p "build feature X" --loop 5            # autonomous loop (BigHead mode)
rust-code -p "improve yourself" --evolve           # self-evolution mode
```

## Features

- **Interactive TUI** — chat UI built with `ratatui` and `crossterm`
- **SGR agent loop** — typed tool execution with fallback chain (Gemini Pro → Flash → Flash Lite)
- **28 built-in tools** — file read/write/edit/patch, bash (fg + bg), search, git, memory, tasks, agent swarm, MCP, OpenAPI
- **Agent swarm** — spawn child agents with roles, wait/cancel, parallel task execution
- **Task management** — persistent kanban board via `.tasks/*.md`
- **Fuzzy file search** (`Ctrl+P`) — fast file navigation with `nucleo` and live file preview
- **Project symbol search** (`F6`) — browse functions, structs, enums with code preview
- **Background tasks** (`F7`) — run long commands in `tmux` windows with realtime output preview
- **Skills system** (`F9`) — browse, search, and install agent skills from [skills.sh](https://skills.sh) registry
- **MCP support** — connect external tool servers via `.mcp.json` (e.g. Playwright, codegraph, Supabase)
- **OpenAPI → Tool** — any API as one tool: load spec → fuzzy search endpoints → call. 10 popular APIs pre-configured (GitHub, Cloudflare, Stripe, OpenAI, etc.) + APIs.guru directory (2800+ APIs). TOML registry at `~/.sgr-agent/apis.toml`
- **Git integration** — diff sidebar, history viewer, stage and commit from the agent
- **Session persistence** — chat history in `.rust-code/session_*.jsonl`, resume with `--resume`
- **Open-in-editor** — jump to file:line in `$EDITOR` from any panel
- **BigHead mode** (`--loop N`) — autonomous task loop with circuit breaker, control file, and `<solo:done/>` signal
- **Self-evolution** (`--evolve`) — agent evaluates its own runs, patches code, rebuilds, and restarts

### Background Tasks (tmux)

The agent can run long-lived commands (dev servers, watchers, builds) in named `tmux` windows via `BashBgTool`. Press `F7` to see all running tasks with realtime log output. `Ctrl+O` to attach, `Ctrl+K` to kill.

Requires `tmux` installed (`brew install tmux`).

### Skills

Skills are reusable agent instructions (markdown files) that teach the agent domain-specific workflows. Browse the [skills.sh](https://skills.sh) registry with `F9`, or from CLI:

```bash
rust-code skills search "deploy"
rust-code skills add tavily-ai/skills/web-search
```

Installed skills are injected into the agent context automatically.

### Checkpoints

Before each action that can change files, the agent saves the working tree in the local git repository. Your files, staging area, branch and stash are not touched.

```bash
rust-code checkpoint list
rust-code checkpoint restore 12   # the current state is saved first, so this can be undone
```

Untracked files are saved too, so a secret in a file that `.gitignore` does not name stays in the object store. `rust-code checkpoint --help` says what is not saved.

### MCP (Model Context Protocol)

Connect external tool servers by adding `.mcp.json` in your project or home directory:

```json
{
  "mcpServers": {
    "playwright": {
      "command": "npx",
      "args": ["@playwright/mcp@latest"]
    }
  }
}
```

The agent discovers MCP tools at startup and can call them via `McpToolCall`.

## Setup & Providers

On first launch, `rust-code` runs an interactive `setup` wizard to configure your preferred LLM backends and verifies authentication using `rust-code doctor`.

You can also run these manually:

```bash
rust-code setup
rust-code doctor
```

Supported providers include:

- **Google AI** via `GEMINI_API_KEY`
- **Vertex AI** via `VERTEX_PROJECT` (uses Google Cloud ADC or service account)
- **Anthropic** via `ANTHROPIC_API_KEY`
- **OpenAI** via `OPENAI_API_KEY`
- **OpenRouter** via `OPENROUTER_API_KEY`
- **Ollama** (local via `OLLAMA_HOST`)
- **Any OpenAI-compatible server** via `base_url` in config (llama.cpp, mistral.rs, vLLM, LM Studio, text-generation-webui, KoboldCpp, …)

At least one provider must be configured before launching `rust-code`.

### Self-hosted / OpenAI-compatible backends

Anything that speaks `POST /v1/chat/completions` works. The easiest path: set `provider` to one of the known names below and `rust-code` fills in `base_url`, picks up the right env var, and switches to Chat Completions for you.

```toml
# ~/.rust-code/config.toml — Ollama, one-line setup
provider = "ollama"
model = "llama3"        # any model your local Ollama has pulled
```

```toml
# ~/.rust-code/config.toml — Groq Cloud (uses $GROQ_API_KEY)
provider = "groq"
model    = "llama-3.3-70b-versatile"   # set the current Groq model id
```

```toml
# ~/.rust-code/config.toml — GreenPT EU (uses $GREENPT_API_KEY)
provider = "greenpt"
model    = "deepseek-v4.1-flash-1214"   # or "glm-5.4" with API credits
```

```toml
# ~/.rust-code/config.toml — generic OpenAI-compatible endpoint that isn't in the table
model = "llama-3.1-8b-instruct"
api_key = "sk-no-key-required"    # most local servers ignore it, but a value must be set
base_url = "http://my-llama-host:8080/v1"
use_chat_api = true               # routes through Chat Completions, not OpenAI Responses
```

Known providers with auto-filled defaults:

**Local / self-hosted** — `base_url` and api key are auto-filled; override `base_url` to point elsewhere on your LAN.

| `provider` | default `base_url` | default model |
|---|---|---|
| `ollama` | `http://localhost:11434/v1` | `llama3` |
| `mistralrs` / `mistral-rs` | `http://localhost:1234/v1` | `default` |
| `lmstudio` / `lm-studio` | `http://localhost:1234/v1` | `default` |
| `vllm` | `http://localhost:8000/v1` | `default` |
| `llamacpp` / `llama-cpp` / `llama.cpp` | `http://localhost:8080/v1` | `default` |

**Hosted OpenAI-compatible inference** — token read from the env var below (or `api_key` in config). **You must set `model`** — provider model lineups rotate too often to hardcode a sane default.

| `provider` | `base_url` | env var(s) |
|---|---|---|
| `greenpt` | `https://api.greenpt.ai/v1` | `GREENPT_API_KEY` |
| `groq` | `https://api.groq.com/openai/v1` | `GROQ_API_KEY` |
| `cerebras` | `https://api.cerebras.ai/v1` | `CEREBRAS_API_KEY` |
| `deepinfra` | `https://api.deepinfra.com/v1/openai` | `DEEPINFRA_TOKEN` / `DEEPINFRA_API_KEY` |
| `together` | `https://api.together.xyz/v1` | `TOGETHER_API_KEY` |
| `fireworks` | `https://api.fireworks.ai/inference/v1` | `FIREWORKS_API_KEY` |
| `openrouter` | `https://openrouter.ai/api/v1` | `OPENROUTER_API_KEY` |

**Cloudflare** — needs the account id (in `project_id` or `$CLOUDFLARE_ACCOUNT_ID`).

| `provider` | `base_url` template | env var(s) |
|---|---|---|
| `cloudflare` (Workers AI) | `https://api.cloudflare.com/client/v4/accounts/{account}/ai/v1` | `CLOUDFLARE_API_TOKEN` or `CF_AI_API_KEY` |
| `cloudflare-gateway` (AI Gateway) | `https://gateway.ai.cloudflare.com/v1/{account}/{gateway}/compat` | `CF_AI_API_KEY` or `CLOUDFLARE_API_TOKEN`; gateway name in `location` or `$CLOUDFLARE_GATEWAY` |

```toml
# ~/.rust-code/config.toml — Cloudflare AI Gateway
provider    = "cloudflare-gateway"
project_id  = "33dec9645c443eef5859b1e10ce71e01"   # your CF account id
location    = "my-gateway"                          # AI Gateway name
# The `compat` endpoint requires a provider prefix in the model id:
#   workers-ai/...   openrouter/...   anthropic/...   google-vertex-ai/...
model       = "workers-ai/@cf/meta/llama-3.3-70b-instruct-fp8-fast"
# token read from $CF_AI_API_KEY (preferred) or $CLOUDFLARE_API_TOKEN
```

Other servers (text-generation-webui, KoboldCpp, internal proxies, …) still work — point `base_url` at them, set `api_key`, and `use_chat_api = true`.

Examples:

```bash
export GEMINI_API_KEY="..."
rust-code
```

```bash
export GOOGLE_CLOUD_PROJECT="my-project"
rust-code
```

```bash
export OPENROUTER_API_KEY="..."
rust-code
```

Notes:

- Default: Gemini 3.1 Pro Preview with fallback to Flash and Flash Lite.
- Provider configuration: `~/.rust-code/config.toml` or `rust-code setup` or `rust-code config set`.
- Vertex AI uses `global` region by default (not `us-central1`).

## Quick Start

1. `cd` into the repository you want to work on.
2. Create an `AGENTS.md` file in that repo.
3. Export one provider credential.
4. Launch `rust-code`.
5. Start with a direct task like `review this repo`, `fix the failing test`, or `add a new command`.

## AGENTS.md

`rust-code` works best when the target repository contains an `AGENTS.md` file with project-specific instructions.

Recommended contents:

- stack and framework versions
- architecture constraints
- code style rules
- test/build commands
- migration or release rules
- prompt or tool-schema rules
- file locations that must be edited first

Example:

```md
# Agent Instructions

## Stack
- Rust 2024
- Tokio
- Ratatui

## Rules
- Prefer minimal patches
- Run `cargo check` after code changes
- Do not edit generated files directly
- Run `make check` before committing

## Commands
- Build: `cargo build`
- Check: `cargo check`
- Test: `cargo test`
```

The more concrete this file is, the better the agent performs.

## Sessions and Local State

`rust-code` stores local state in `.rust-code/`:

- `.rust-code/context/` for persistent agent guidance files
- `.rust-code/session_*.jsonl` for chat/session history

Use `--resume` to reopen the latest saved session:

```bash
rust-code --resume
```

## TUI Shortcuts

Main shortcuts currently exposed by the UI:

- `Enter`: send message
- `Ctrl+P`: file search
- `Ctrl+H`: session history
- `Ctrl+G`: refresh git sidebar
- `Tab`: focus sidebar
- `Ctrl+C`: quit
- `F1`: diff channel
- `F2`: git history
- `F3`: files
- `F4`: sessions
- `F5`: refresh
- `F6`: symbols
- `F7`: background tasks
- `F10`: channels
- `F12`: quit

Inside side panels:

- `Esc`: close panel
- `Ctrl+I`: insert selected item into the prompt
- `Ctrl+O`: open or attach, where supported

Background tasks are backed by `tmux`, so having `tmux` installed is useful if you want long-running task inspection from the UI.

## CLI

```text
Usage: rust-code [COMMAND] [OPTIONS]

Commands:
  setup       Interactive provider setup wizard
  doctor      Check system deps and API auth (--fix to auto-install)
  skills      Manage agent skills (add, remove, search, list, catalog)
  sessions    List or search past chat sessions
  mcp         Show MCP server status and tools
  config      Set default provider (show, set, reset)
  task        Manage project tasks (list, show, create, done, update)

Options:
  -p, --prompt <PROMPT>    Run in headless mode with a prompt
  -r, --resume [TOPIC]     Resume last session or fuzzy-search by topic
  -s, --session <PATH>     Resume specific session file
      --cwd <PATH>         Working directory for headless mode
      --model <NAME>       Override model name
      --intent <MODE>      Intent mode: auto, ask, build, plan
      --local              Use local Ollama model
      --codex              Use ChatGPT Plus/Pro via Codex proxy
      --gemini-cli         Use Gemini CLI as LLM backend
      --loop <N>           Autonomous loop (BigHead mode)
      --max-hours <FLOAT>  Time limit for loop/evolve mode
      --evolve             Self-evolution mode
  -h, --help               Print help
  -V, --version            Print version
```

### OpenAPI → Tool

Convert any REST API into a searchable, callable tool — no code generation needed.

```bash
# The agent can search and call APIs on the fly:
# "search github repos" → finds GET /search/repositories → calls it
```

- 10 popular APIs pre-configured: GitHub (1093 endpoints), Cloudflare (2656), Stripe, OpenAI, Supabase, PostHog, Slack, Linear, Vercel, Sentry
- APIs.guru fallback: 2800+ APIs searchable by name
- Auto-cache specs to `~/.sgr-agent/openapi-cache/`
- TOML registry at `~/.sgr-agent/apis.toml` for custom APIs
- Auto-detect auth from env vars (`GITHUB_TOKEN`, `STRIPE_SECRET_KEY`, etc.)
- Full `$ref` resolution, path-level parameter inheritance, YAML support

### BigHead Mode (Autonomous Loop)

Run the agent in a loop for autonomous task execution:

```bash
rust-code -p "build a CLI tool for air quality" --loop 10 --max-hours 2
```

- Circuit breaker: stops after 3 consecutive identical failures
- Control file: `.rust-code/loop-control` (write `stop`, `pause`, `skip`)
- Signal: agent outputs `<solo:done/>` when task is complete
- Skills: `--loop` auto-loads `skills/bighead/SKILL.md`

### Self-Evolution

The agent can evaluate and improve itself:

```bash
rust-code -p "improve your error handling" --evolve
```

- Evaluates each run: error rate, loop warnings, patch failures, steps
- Analyzes session history for recurring patterns
- Proposes and applies improvements to its own code
- Rebuilds and restarts via `RESTART_AGENT` signal
- Evolution log: `.rust-code/evolution.jsonl`

## Development

The workspace lists 8 crates; two forks sit beside them under `crates/`:

| Crate | What |
|-------|------|
| `rc-cli` | Main binary — TUI, headless mode, 28 tools, agent loop |
| `sgr-agent` | LLM client + agent framework + session/memory/providers/OpenAPI |
| `sgr-agent-core` | Core types: `Tool` and `FileBackend` traits, `ToolDef`, `AgentContext`, schema helpers |
| `sgr-agent-tools` | 16 reusable tools; the file ones are generic over `FileBackend` |
| `sgr-agent-tui` | Shared TUI shell — chat panel, fuzzy picker, focus system |
| `solograph` | MCP server for code intelligence |
| `sgr-agent-ml` | ONNX embeddings, centroid classifier, k-NN store |
| `autoresearch` | Prompt optimization loop |
| `llm-json` (fork) | Repairs malformed JSON from LLMs, used by `sgr-agent` and `sgr-agent-tools` |
| `genai` (fork) | rust-genai, excluded from the workspace; `sgr-agent` uses the published crate behind its `genai` feature |

```bash
make build    # dev build
make test     # run all tests (450+ in sgr-agent alone)
make lint     # clippy on sgr-agent + sgr-agent-tui + solograph (-D warnings)
make check    # test + clippy + fmt (pre-commit gate)
make install  # build + strip + install to /usr/local/bin
make audit    # unused deps + large files audit
make help     # show all targets
```

## Built With

| What | Crate / Link |
|------|-------------|
| Agent architecture | [Schema-Guided Reasoning (SGR)](https://abdullin.com/schema-guided-reasoning/) — typed tool dispatch via union types |
| LLM client | `sgr-agent`: [openai-oxide](https://crates.io/crates/openai-oxide) for OpenAI and compatible APIs, its own Gemini client, and [rust-genai](https://github.com/jeremychone/rust-genai) behind the optional `genai` feature |
| TUI framework | [Ratatui](https://github.com/ratatui/ratatui) + [Crossterm](https://github.com/crossterm-rs/crossterm) |
| Text input | [tui-textarea](https://github.com/rhysd/tui-textarea) |
| Fuzzy search | [Nucleo](https://github.com/helix-editor/nucleo) (from Helix editor) |
| Async runtime | [Tokio](https://tokio.rs) |
| MCP client | [rmcp](https://github.com/modelcontextprotocol/rust-sdk) — Rust SDK for Model Context Protocol |
| CLI | [Clap](https://github.com/clap-rs/clap) |
| File traversal | [ignore](https://github.com/BurntSushi/ripgrep/tree/master/crates/ignore) (from ripgrep, respects `.gitignore`) |
| Skills registry | [skills.sh](https://skills.sh) |
| Background tasks | [tmux](https://github.com/tmux/tmux) |

## Status

The crate is published on crates.io:

- https://crates.io/crates/rust-code

Release artifacts (Linux x86_64 + macOS aarch64) are published on GitHub when you push a tag matching `v*`.

## Comparison with Other Terminal Agents

| | rust-code | Claude Code | [claw-code](https://github.com/instructkr/claw-code) | Codex CLI | Aider |
|---|---|---|---|---|---|
| **Language** | Rust | TypeScript | Rust | TypeScript | Python |
| **LLM providers** | Gemini, OpenAI, Anthropic, Vertex, Ollama, OpenRouter | Anthropic only | Anthropic (+ OpenAI via [openai-oxide](https://crates.io/crates/openai-oxide)) | OpenAI only | Multi-provider |
| **Agent variants** | 5 (structured, tool-calling, flexible, hybrid, planning) | 1 | 1 | 1 | 1 |
| **Loop detection** | 4-tier (exact, semantic, output stagnation, frequency churn) | Unknown | None | None | None |
| **Context compaction** | LLM-based + incremental | LLM-based | Heuristic (no LLM) | Sliding window | Repo map |
| **Memory** | JSONL typed entries + GC + token budget | File-based | None | None | Repo map |
| **Tools** | 28 with fuzzy matching | 20+ | 19 | ~10 | Edit/shell |
| **MCP support** | Yes (rmcp) | Yes | Yes (stdio) | Yes | No |
| **OpenAPI → Tool** | 11 pre-configured APIs + APIs.guru (2800+) | No | No | No | No |
| **Background tasks** | Yes (tmux) | No | No | No | No |
| **Agent swarm** | Yes (multi-agent) | Yes (Agent tool) | Agent tool (stub) | No | No |
| **Self-evolution** | Yes (`--evolve`) | No | No | No | No |
| **Autonomous loop** | Yes (`--loop N`) | No | No | Yes | No |
| **TUI** | Full (ratatui) | Inline terminal | Inline REPL | Inline terminal | Inline terminal |
| **Session resume** | Yes (fuzzy search) | Yes | Yes | No | Yes |
| **Config layering** | Global → project → local → env → CLI | 5-level JSON merge | 2-level | Env only | YAML |
| **License** | MIT | Proprietary | MIT | Apache-2.0 | Apache-2.0 |
