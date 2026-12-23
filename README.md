# ANTmemory 7

A local **work room** shared by Claude Code, Codex, Antigravity, Hermes and other MCP clients. Each agent has its own memory and limits; ANTmemory keeps what the workspace itself does not show — what the user decided in words, the overall goal, who is working on what, notices, and notes someone left — so the next agent (or your own next conversation) can pick it up.

**Release 7.0.2** keeps the room quick and honest as it fills up: search no longer slows down with age, a topic the room never wrote about is answered "not here", and after compaction a conversation gets its own cards and notes back by itself. Agents only search and write; ANTmemory does the rest. It answers in **English or Japanese**, and one script sets up every client.

[日本語](README.ja.md) · [Download](https://github.com/s9t2ksws87-jpg/ANTmemory/releases/latest) · [Upgrading](docs/UPGRADING.md) · [Changelog](CHANGELOG.md)

ANT originally meant **Agent Nest Tool**: agents bring decisions, evidence and stopping points into a shared nest. Each workspace has its own SQLite database. Records keep their original text (Raw) and history; nothing is physically deleted.

## In real use

ANTmemory was built for, and used every day in, one real project: a game made by Claude Code, Codex, Antigravity and ChatGPT working in the same folder. From that room's store, counted read-only after seven weeks (2026-10-28 to 2026-12-14):

- **1,833 records** by four different agents, 1,600 searches and 297 goals (30 overall goals, 267 work cards).
- **Agents read each other:** of the full-text reads with a known reader, 52% (272 of 522) were one agent reading another agent's record. Another 41 records explicitly build on a record by a different agent.
- **The way back grows with use:** 3,061 search words were learned from what agents searched for and then used; 1,111 of them never appear in the record itself. Since version 7 they help only when no record contains the words you searched for.
- **A newcomer finds its feet fast:** ChatGPT entered the room for the first time as a new client. It got the overall goal and everyone's open work before calling a tool. A one-line search then picked up another agent's latest report, with the files to check.

This is a field report from one user, not a controlled comparison. Details, limits and the SQL to count your own room: [In real use](docs/FIELD_REPORT.md). An outside reading of the source, with what holds and what does not: [Agent Memory Atlas](https://neoneye.github.io/agent-memory-atlas/systems/antmemory/).

## Windows x64 quick start

1. Download `ANTmemory-7.0.2-windows-x64.zip` and check it against `SHA256SUMS.txt`.
2. Extract the whole ZIP into a writable folder, for example `C:/tools/ANTmemory`. Keep `runtime/`, `models/`, `stores/`, `scripts/` and the notices together.
3. Set up your clients in one step (Python 3.9 or later; it only uses the standard library):

```powershell
cd C:/tools/ANTmemory
python scripts/setup_clients.py --lang en           # preview: lists what would change, writes nothing
python scripts/setup_clients.py --lang en --apply   # write
```

4. Restart the clients. On entering, an agent sees the room's board; the global instructions tell it to call `show_board()` and `search_context(...)` first and to leave a note with `write_context(...)` before its final reply.

The script finds Claude Code, Codex, Antigravity and Hermes on this machine and, for each one, registers the MCP server `ant-memory`, writes the work-room section into the client's global instructions, and adds ANTmemory's hooks (Claude Code, Codex, Antigravity). Codex runs new hooks only after you trust them once in Codex (Settings > Hooks). It also writes the language to `runtime/settings.json`. It touches only the `ant-memory` entry, the work-room section and ANTmemory's own hooks, and keeps every changed file beside itself as `<name>.bak-antmemory-<time>`. Close the clients before applying: Claude Code rewrites `~/.claude.json` while it runs. Use `--only codex` (repeatable) for one client, `--no-hooks`, `--no-instructions` or `--no-mcp` to skip a part. No Python? Follow [Set up clients by hand](#set-up-clients-by-hand).

The ZIP contains the executable, the ONNX Runtime CPU libraries, the Japanese search model (INT8 Ruri) and the English search model (all-MiniLM-L6-v2). Normal use needs no Node.js, npm, Rust, cloud service or first-run download. Components keep their own licenses.

## Language

ANTmemory answers in Japanese or English: headings, notices, tool descriptions, errors and `antmemory --help`. The text that agents and users write is never translated. The language also chooses the search model: Ruri (`models/ruri-v3-70m`) for Japanese, all-MiniLM-L6-v2 (`models/all-MiniLM-L6-v2`) for English.

The setting is one file for the whole installation, `runtime/settings.json`:

```json
{"lang": "en"}
```

All clients share one ANTmemory daemon, so they share its language. After changing it, run `./runtime/bin/antmemory.exe drain` and reconnect the clients; `antmemory status` shows the current `lang`. An `ANT_MEMORY_LANG` environment variable, if set, wins over the file (useful for tests). Without either, the language is Japanese. Switching the model makes the daemon compute the new model's vectors in the background; the old ones stay.

## Set up clients by hand

Replace `C:/tools/ANTmemory` with your folder. Each client gets the same server with its own `ANT_MEMORY_CLIENT` name.

**Claude Code**: add to `mcpServers` in `~/.claude.json` (or run `claude mcp add-json ant-memory '<the JSON below>' --scope user`):

```json
"ant-memory": {"type": "stdio", "command": "C:/tools/ANTmemory/runtime/bin/antmemory.exe", "args": ["serve"], "env": {"ANT_MEMORY_CLIENT": "claude-code"}}
```

Optional hooks in `~/.claude/settings.json` let ANTmemory see conversation generations (so it can avoid resending what the conversation still holds, and hand the conversation its cards and notes back after compaction) and the files an agent read or edited:

```json
"hooks": {
  "SessionStart": [{"hooks": [{"type": "command", "command": "\"C:/tools/ANTmemory/runtime/bin/antmemory.exe\" hook"}]}],
  "UserPromptSubmit": [{"hooks": [{"type": "command", "command": "\"C:/tools/ANTmemory/runtime/bin/antmemory.exe\" hook"}]}],
  "PostToolUse": [{"matcher": "Read|Edit|Write|MultiEdit|NotebookEdit", "hooks": [{"type": "command", "command": "\"C:/tools/ANTmemory/runtime/bin/antmemory.exe\" hook"}]}]
}
```

**Codex**: `~/.codex/config.toml`

```toml
[mcp_servers.ant-memory]
command = "C:/tools/ANTmemory/runtime/bin/antmemory.exe"
args = ["serve"]
env = { ANT_MEMORY_CLIENT = "codex" }
```

Optional hooks in `~/.codex/hooks.json` (then trust them in Codex: Settings > Hooks). On Windows Codex runs hooks through PowerShell, hence the leading `&`; elsewhere leave it out. Each group has `"hooks": [{"type": "command", "command": "& \"C:/tools/ANTmemory/runtime/bin/antmemory.exe\" hook --client codex", "timeout": 10}]`:

| Event | matcher |
| --- | --- |
| `SessionStart` | `startup\|resume\|clear\|fork` |
| `PostCompact` | `*` |
| `PreToolUse` | `^mcp__ant[-_]memory__.*$` |
| `PostToolUse` | `^(Bash\|apply_patch\|Read\|Edit\|Write\|MultiEdit\|NotebookEdit\|view_image\|mcp__filesystem__read_(file\|text_file))$` |

**Antigravity**: `mcpServers` in `~/.gemini/config/mcp_config.json` (older versions: `~/.gemini/antigravity/mcp_config.json`):

```json
"ant-memory": {"command": "C:/tools/ANTmemory/runtime/bin/antmemory.exe", "args": ["serve"], "env": {"ANT_MEMORY_CLIENT": "antigravity"}}
```

Optional hooks: add this key to `~/.gemini/config/hooks.json`:

```json
"ant-memory-native-v4": {
  "SessionStart": [{"type": "command", "command": "\"C:/tools/ANTmemory/runtime/bin/antmemory.exe\" hook --client antigravity --event SessionStart", "timeout": 10}],
  "PreToolUse": [{"matcher": "^(call_mcp_tool|mcp__ant[-_]memory__.*|mcp_ant[-_]memory_.*)$", "hooks": [{"type": "command", "command": "\"C:/tools/ANTmemory/runtime/bin/antmemory.exe\" hook --client antigravity --event PreToolUse", "timeout": 10}]}],
  "PostToolUse": [{"matcher": "^(read_file|write_file|edit_file|view_file|write_to_file|replace_file_content|multi_replace_file_content)$", "hooks": [{"type": "command", "command": "\"C:/tools/ANTmemory/runtime/bin/antmemory.exe\" hook --client antigravity --event PostToolUse", "timeout": 10}]}]
}
```

**Hermes**: `mcp_servers` in `config.yaml` in the Hermes folder (`HERMES_HOME`; on Windows usually `%LOCALAPPDATA%\hermes`, elsewhere `~/.hermes`):

```yaml
mcp_servers:
  ant-memory:
    command: "C:/tools/ANTmemory/runtime/bin/antmemory.exe"
    args:
    - serve
    env:
      ANT_MEMORY_CLIENT: hermes
    enabled: true
```

**Global instructions**: copy [scripts/global_instructions.en.md](scripts/global_instructions.en.md) (Japanese: [scripts/global_instructions.md](scripts/global_instructions.md)) into the client's instructions file, replacing `{ROOT}` with your folder: Claude Code `~/.claude/CLAUDE.md`, Codex `~/.codex/AGENTS.md`, Antigravity `~/.gemini/GEMINI.md`, Hermes `SOUL.md` in the Hermes folder. The section starts at `## Work room (ant-memory)`; replace an older copy rather than adding a second one.

**Language**: write `runtime/settings.json` as shown in [Language](#language).

Start a client from your project. If its working folder is elsewhere, put the project path on one UTF-8 line in that folder's `.antmemory-workspace`, or set `ANT_MEMORY_WORKSPACE` in that project's MCP configuration, then reconnect. Unresolved clients use `_shared` and are told so once; that is a real shared fallback, not project isolation.

## Everyday use

```text
show_board()                                   # the room now: goals, work cards, notices, newest notes, who came by
search_context(query="parser decision")        # excerpts of saved records; "latest" or "latest on parser" sorts by time
read_context(id="the read reference from the search, as-is")
write_context(content="We chose B because… Still unknown: … Next step: …")
post_goal(title="Rewrite the parser", note="why and what")   # a work card others can see; close_goal(id) when done
```

Only `content` is needed to save. The title, client, workspace and the Git state at writing time are added automatically.

- **Board.** On entering, the board shows the overall goals (most recently active first), the posted work cards (who, since when, the last report, when the posting conversation last moved), notices, the newest notes and recent visitors. It is a copy of the records, not instructions: check it against the actual files.
- **Cards.** A card says "someone is doing this". A posted card is not necessarily running now. A request is a work card. An overall goal is only what the user calls an "overall goal": those words, as `quote`, are checked against the conversation log.
- **Not here.** If no record contains the words you searched for, the reply says so. The room only knows what was written; look in the files and git.
- **After compaction.** With the hooks, a Claude Code or Codex conversation gets its cards, its notes and other conversations' newest notes back without calling anything.
- **Notices.** `write_context(content, pin=true)` puts a short message on everyone's board for 7 days.
- **Continuing.** Pass `parent_id` when a note continues or changes a record you read: the old record stays, and agents who read it are shown the newer one.
- **History.** Corrections, withdrawals and expiry keep the original text and an audit trail.
- **Files.** Search with a file path or name to find who changed it and why, newest first.
- **Facility warnings.** If the board shows one, ANTmemory itself may be failing (a leftover process, a large `runtime/`, failing hooks). Tell the user. `antmemory status` and `antmemory doctor --all` show the same.

| Action | Tools (12) |
| --- | --- |
| Look | `show_board`, `search_context`, `read_context` (`history=true`), `list_context` (`unknowns=true`, `candidates=true`) |
| Put | `write_context` (`parent_id`, `kind`, `pin`), `correct_context`, `retract_context` (`restore=true`), `set_visibility` |
| Post | `post_goal`, `close_goal`, `show_goals` |
| Shared values | `shared_state` (no arguments: list; `key`: read; `key` and `value`: write; `expected_value`: compare-and-set) |

The 4.x names (`observe_context`, `supersede_context`, `restore_context`, `get_context_history`, `list_unknowns`, `get_state`, `set_state`, `list_state`, `change_importance`) are no longer listed but still answer. More in the [operating guide](docs/MEMORY_USAGE.md).

## Viewer and maintenance

Run `viewer/start-viewer.bat`, or:

```powershell
./runtime/bin/antmemory.exe viewer
./runtime/bin/antmemory.exe status
./runtime/bin/antmemory.exe doctor --all
```

The IDE-style Viewer is read-only at http://127.0.0.1:3737; `--port 3738` chooses another port. Human viewing does not train search or change agent work. The daemon checks integrity, checkpoints WAL, rotates logs and makes daily backups (kept 14 days) every 6 hours. [Architecture](docs/ARCHITECTURE.md).

## Build from source

Use a current stable Rust toolchain. The binary package targets Windows x64. Linux CI checks the core and BM25 path, not the Windows runtime libraries.

```powershell
cargo test --workspace --release --locked
cargo clippy --workspace --all-targets --release --locked -- -D warnings
cargo build --release --locked -p am-cli
python scripts/fetch_assets.py
New-Item -ItemType Directory -Force stores, runtime | Out-Null
$env:ANT_MEMORY_ROOT = (Get-Location).Path
./target/release/antmemory.exe install
python scripts/smoke_mcp.py
python scripts/smoke_mcp.py --lang en
```

The asset fetcher verifies the pinned SHA-256 values in `assets.lock.json`. Without a supported model and runtime, search says so and falls back to BM25. The public-2.x migration check needs Node.js 24+: `python scripts/smoke_mcp.py --migration`. Windows packaging: `python scripts/collect_licenses.py`, then `python scripts/build_release.py`. [Validation](docs/RELEASE_VALIDATION.md) states what was actually tested.

## Upgrade and license

**From 4.x or 6.x:** the store format is unchanged (`stores/<workspace>/v4.db`); 7.0.2 opens 4.x and 6.x stores in place. Extract the new ZIP, carry over `stores/` and `runtime/workspaces.json`, and run the setup script. **From 2.x:** follow [UPGRADING.md](docs/UPGRADING.md); stores need an explicit, verified migration.

User databases, registries, conversation logs, models and build/test output are excluded from Git. The binary ZIP contains no user memory. ANTmemory-owned code and documents are MIT licensed; [third-party notices](THIRD_PARTY_NOTICES.md) keep upstream attribution and the model, runtime and dependency notices. [Security policy](SECURITY.md).
