# Changelog

## 6.0.0 — 2026-12-15

The memory becomes a work room: what agents could not see from the workspace (the overall goal, who is working on what, notices, notes) is shown when they enter. The store format is unchanged; 6.0.0 opens 4.0.0 stores in place.

- **Board.** `show_board` and the connection's entry instructions show overall goals, posted work cards (who, since when, last report, when the posting conversation last moved), notices, the newest notes and recent visitors. In rooms used for a long time, overall goals are ordered by recent activity below them, with "N more".
- **Twelve tools for three actions** (look, put, post) plus `shared_state`. The 4.x names are no longer listed (the tool definitions every conversation carries went from 13,566 to 7,729 characters) but still answer.
- **Leaving notes is the default.** The global instructions ask agents to write what they decided, why, what is still unknown and the next step before their final reply. Notes written while a card is the work target are linked to it as reports, and the reply offers `close_goal`. `write_context(pin=true)` posts a notice for 7 days.
- **Cards.** Move a card under an overall goal with `post_goal(id, parent)`. Unparented cards and duplicate proposals are pointed out; stale proposals close with a reason (nothing is deleted).
- **Facility warnings.** Leftover `serve` processes, a large `runtime/`, piled-up old executables and failing hooks are checked every 6 hours and shown on the board, in `antmemory status` and in `antmemory doctor --all`.
- **Files.** Searching by a file path or name finds who changed it and why, including records written after editing it (through the Claude Code hooks). Records with later records on the same files say so. Very common files (the top 1% of a room) do not produce such links.
- **Continuation questions** ("latest", "continue", "続き" …) return newest first, within the topic if one is given. Excerpts and partial reads end at a natural break.
- **Less repetition.** On Claude Code, `show_board` folds what the entry instructions already showed, and search footers are not repeated within one conversation generation.
- **English.** ANTmemory's own text, tool descriptions, errors and `--help` are available in English, chosen by `runtime/settings.json` (`"lang": "en"`) or `ANT_MEMORY_LANG`. English uses the all-MiniLM-L6-v2 search model, now included in the ZIP.
- **Token estimate** recalibrated against real tokens (about 2.8 ASCII characters per token, about 1.16 tokens per other character); default budgets were raised by the same ratio so replies keep their size (search ~1,400 estimated tokens).
- **Setup.** `scripts/setup_clients.py` registers the MCP server, writes the global instructions for Claude Code, Codex, Antigravity and Hermes, and the hooks for Claude Code, Codex and Antigravity, with a preview, backups, and a manual alternative in the README.
- Fixes: workspace routing when the registry is unreadable or names only a folder, Antigravity routing, stronger evidence for overall goals, read provenance across reconnections, owner-only daemon socket on Unix, anchor excerpts limited to the workspace, only the installed executable may replace the daemon, orphaned shims stop, malformed transcript rows are skipped individually, maintenance runs without the workspace lock, one-shot `antmemory call` connections are recorded, and a folder reached under a Windows 8.3 short name is the same room as under its long name.

## 4.0.0 — 2026-10-25

- Native Rust daemon/shim replaces the JavaScript server; public-2.x source is retained under legacy/v2 and old Node entry points bridge to V4.
- 19 normal tools, content-only saves with automatic Git provenance, source re-observation, UNKNOWNs and lightweight work/overall cards.
- Four default excerpts/~1,000-token search responses, partial Raw reads, bounded lists with totals/continuation, and safe C2 response reuse.
- Pinned local Ruri INT8 model and ONNX Runtime CPU distribution; file-fingerprinted model identity and background vectors.
- Correction/withdrawal/restore and explicit older-format migration retain Raw/history. Later rejection also affects search-derived recall words and past-read suggestions.
- Workspace links and fallback disclosure, old-shim rebinding, UNC paths and link-removal routing recovery. Viewing another card does not select its work.
- IDE-style native read-only Viewer and automatic maintenance/backups.
- Windows x64 offline binary ZIP, dependency notices and checksums. Existing 2.x stores require explicit migration; v1/v2 tags remain available.


## 2.0.0 — 2026-10-23

- Own the native MCP server, SQLite storage, migration, embedding, and retrieval core; remove the runtime dependency on `agent-memory-store` and the install-time patcher.
- Preserve old Raw bodies and metadata through lifecycle operations, migration, and concurrent use. Add metadata-inheriting `correct_context`.
- Reduce the normal agent surface to 16 tools; make maintenance/legacy tools opt-in with `ANT_MEMORY_ADVANCED_TOOLS=1`. Physical deletion is never exposed.
- Consolidate result count into `top_k` and current-state operations into `get_state`, `set_state`, and `list_state`, including conditional updates.
- Add explicit observation/UNKNOWN/hypothesis lineage, reobservation, and unresolved-UNKNOWN listing.
- Expose optional Raw source handles and timestamps through normal memory operations. Document `goal.current` as ordinary shared state without automatic enforcement.
- Update the read-only Viewer and regression coverage.
- Publish only completed model downloads into an atomic cache, avoiding reuse of interrupted initial downloads.
- Refresh dependency locks and public operating/upgrade documentation.

Breaking tool/input changes and database-preserving upgrade steps are in [docs/UPGRADING.md](docs/UPGRADING.md). Development efficiency prototypes are excluded.

## 1.0.0

Initial public stable release with auditable lifecycle, selective recall, workspace-separated stores, and a read-only Viewer. Its historical validation is preserved in [docs/ARCHITECTURE_VALIDATION.md](docs/ARCHITECTURE_VALIDATION.md).
