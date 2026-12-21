# Release 6.0.0 validation

The 6.0.0 source is the development tree tagged v6.0.0 (development commit 7153e03) plus two fixes found by this release's CI (development 0d9109a: a Linux-only unused-function warning; 86b2bf3: the same folder reached under a Windows 8.3 short name such as `RUNNER~1` was treated as a different room and given a second database), exported with public metadata (version 6.0.0, MIT), the archived public-2.x writer path that legacy-writer discovery recognizes, and comments that name no private project. No development stores, registries or conversation material are part of the export.

## What was run (Windows 11 x64, 2026-12-15)

- `cargo test --workspace --release --locked`: 204 passed, 1 ignored (the model-family stress test that needs both downloaded models), 0 failed. The source has 210 `#[test]` attributes; five are compiled only off Windows (four in `crates/am-cli/src/ipc.rs` on Unix install names and sockets, one in `crates/am-anchor/src/proc.rs` on a grandchild process), so Windows lists 205 (`cargo test … -- --list`, rechecked 2026-12-22).
- `cargo clippy --workspace --all-targets --release --locked -- -D warnings`: no warnings.
- The same tests with `TMP`/`TEMP` set to an 8.3 short-name folder (as on GitHub's Windows runners): 204 passed. Before the 8.3 fix, two tests failed this way.
- Source layout, Japanese: `python scripts/smoke_mcp.py --migration --upgrade-from <4.0.0 antmemory.exe>`: 34 checks passed.
- Source layout, English: the same with `--lang en`: 35 checks passed.
- Extracted ZIP in a path with a space and Japanese characters, Japanese: `--exe … --release-root … --semantic --compat --migration --lang ja`: 38 checks passed; records were embedded with cl-nagoya/ruri-v3-70m.
- The same extracted ZIP, English: `--lang en`: 39 checks passed; records were embedded with Xenova/all-MiniLM-L6-v2; instructions and tool descriptions contain no Japanese.
- `scripts/setup_clients.py` against two fake home folders (fresh configurations, and configurations holding an older ANTmemory entry, other servers, an older work-room section, 4-space YAML and a multi-line TOML array): plus copies of real Codex and Antigravity hook files: preview wrote nothing; apply changed only the ANTmemory entry, section and hooks (unrelated hooks kept); a second run reported nothing to change; the resulting TOML and YAML parse with tomllib and PyYAML; backups were written.

The smoke checks cover: the twelve-tool list and its language, the board, search budget (≤1,400 estimated tokens), Raw and partial reads, read-reference learning across reconnection and its later rejection, correction/withdrawal/restoration with history, compare-and-set shared state, an older tool name, UNKNOWN resolution, card focus and report links, bounded lists, a record/card/shared value written by the 4.0.0 executable read unchanged (`--upgrade-from`), the daemon's language, semantic inference with the expected model, both Node compatibility launchers, the read-only Viewer over HTTP, public-2.x migration (source DB unchanged; Raw, lifecycle, state and extra tables kept) and `doctor --all`.

GitHub's workflow runs the Rust tests, clippy, the Japanese smoke with migration and the English smoke on Windows and Linux; Linux checks the core and BM25 path, not the Windows runtime libraries or model inference. It passed on both for commit 9c53523, the last code change of this release (run 49354676052). The first two pushes failed on Windows with the 8.3 short-name problem described above.

## Not covered

- The setup script was not run against a live client installation for this release; only the file changes were checked. Whether each client accepts the result is observed by its next start.
- Agents using the English instructions in real work have not been observed yet. The Japanese instructions were checked blind (the agent was not told which version it had) with Claude Sonnet 5.5 through `claude -p` and Hermes, and with an OpenRouter free model through Hermes, each on its own copy of a long-used room.
- Going back from 6.0.0 to 4.0.0 on a store 6.0.0 has written.
- Search relevance on every query, provider token savings, and conversation-log formats other than those in the fixtures. C0/C1 clients, unmatched overall-goal quotes and unlinked historical revisions keep their documented limits.

The ignored per-run `runtime/smoke-*` folders hold result.json and every tool reply as evidence. The release SHA256SUMS.txt and manifest.json bind the ZIP to its files and source commit.
