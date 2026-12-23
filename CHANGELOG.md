# Changelog

## 7.0.2 — 2026-12-23

The room answers quickly however long it has been used, says so when it has nothing, and hands a conversation its own thread back after compaction. Agents only search and write; ANTmemory does the rest. The tools (twelve) and the store format are unchanged: 7.0.2 opens 6.0.0 and 4.x stores in place. 7.0.0 and 7.0.1 were development builds.

- **Search stays fast as a room grows.** SQLite's row statistics kept the values from when a room was nearly empty, so each search scanned a whole table and repeated the full-text query for every row. They are now refreshed when a store opens and at each maintenance run. On a copy of a room with about 2,200 records the median went from 12.5 s (5 questions) to 0.34 s (25 questions), with the same records found. Every room that has grown is affected, so this alone is a reason to update.
- **"Not here" is an answer.** When none of the words of a query appear in any record, search says so and suggests the files and git, instead of listing neighbours as if they were answers. Records that contain part of a word are offered as titles only. When only some words are missing, one line names them.
- **After compaction, the conversation gets its thread back.** ANTmemory's hooks add this conversation's cards, the notes it wrote and other conversations' newest notes, as they are now (Claude Code: right after compaction; Codex: with the next hook). The agent calls nothing.
- **Notes after compaction still belong to the card.** Compaction used to clear the work target, so later notes were not linked to the card they were about. Only `/clear` clears it now.
- **Overall goals are only what the user calls one.** The quote must contain "overall goal" (or 「全体目標」) and match the conversation log. Any other request becomes a work card straight away; no new proposals are created. Taking an overall goal down needs a later quote that names its number or says "overall goal". The board shows the user's own words beside each title. `antmemory overall` lists the posted ones and can turn those you no longer want into work cards (preview by default).
- **Learned words no longer move the ranking.** Replaying 238 past queries, the records that had been read ranked lower the more weight learned words got (mean reciprocal rank 0.631 without them, 0.595 with the old weight). They are now a hint only when the text has none of the query's words. `used` and `verdict` are no longer listed; they are still accepted.
- **Shared connections do not mix conversations.** For clients that use one connection for several conversations, `show_board` counts as entering and does not inherit the previous conversation's card.
- **Shorter replies.** The room line under search results appears once per connection until something changes, on every client. Follow-ups show their title, not only an id. A handle that is not found is reported as "not at this place".
- **Leftover `serve` processes.** A client that is killed while it starts its MCP servers can leave them suspended, before their first instruction, for ever. The daemon now ends such processes when they belong to this installation, have never run, have no parent and are at least 10 minutes old (Windows). A shim whose parent is already gone when it starts also stops.
- **Setup.** `setup_clients.py` keeps an existing command that runs the same executable in another spelling, so Codex does not ask you to trust unchanged hooks again, and leaves Antigravity hooks that were changed by hand. `scripts/test_setup_clients.py` tests it on made-up home folders.
- **Documents.** The field report said the cause of reads with no known reader was untraced. It was found and fixed in 6.0.0: `antmemory call` did not record its connection.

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
