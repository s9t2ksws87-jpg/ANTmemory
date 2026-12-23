# Release 7.0.2 validation

The 7.0.2 source is the development tree at commit 3ff3c5d, merged into the public 6.0.0 source. It differs from that tree only in public metadata, the archived public-2.x writer path that legacy-writer discovery recognizes, and comments and test sentences that name no private project. No development stores, registries or conversation material are part of the export. The validation of 6.0.0 is in this file at tag v6.0.0.

## What was run (Windows 11 x64, 2026-12-23)

- `cargo test --workspace --release --locked`: 217 passed, 1 ignored (the model-family stress test that needs both downloaded models), 0 failed. The source has 223 `#[test]` attributes; five are compiled only off Windows. The same tests passed with `TMP`/`TEMP` set to an 8.3 short-name folder.
- `cargo clippy --workspace --all-targets --release --locked -- -D warnings`: no warnings.
- Source layout, reading a store written by the **6.0.0** executable: `python scripts/smoke_mcp.py --migration --upgrade-from <6.0.0 antmemory.exe>`: 38 checks passed in Japanese, 40 with `--lang en`.
- Source layout, reading a store written by the **4.0.0** executable (without `--migration`): 33 checks passed in Japanese, 35 in English.
- A ZIP built from this source, extracted into a path with a space and Japanese characters: `--exe … --release-root … --semantic --compat --migration`: 42 checks passed with `--lang ja` (records embedded with cl-nagoya/ruri-v3-70m), 44 with `--lang en` (Xenova/all-MiniLM-L6-v2). The ZIP holds no store and no workspace registry.
- `python scripts/test_setup_clients.py`: 5 tests on made-up home folders (preview writes nothing, a second run changes nothing, only the work-room section is replaced, unrelated hooks are kept, an equivalent command keeps its spelling, Antigravity hooks changed by hand are left). A made-up home configured by the 6.0.0 script was also moved to 7.0.2: every entry pointed at the new folder and a second run changed nothing.

The smoke checks cover what 6.0.0's did, plus: a topic no record mentions is reported as absent, a request quoted as an overall goal becomes a work card and leaves no proposal, the compaction hook hands back the card and the note, and notes written after compaction stay with the card.

## Observed in use (the author's machine, development builds 7.0.0 to 7.0.2)

- **Search time.** On a copy of a room with about 2,200 records, the same questions took a median of 12.5 s in 6.0.0 (5 questions, all that finished in a minute) and 0.34 s in 7.0.0 (25 questions, 1.56 s at most). In the live room, from the client's own logs, the median from call to result went from 11.8 s (73 searches) to 3.0 s (8 searches); that includes the client's own time.
- **Compaction.** The continuation reached the model in real Claude Code (Sonnet, a separate room) and in real Codex (4 compactions, 4 deliveries, a copy of a room).
- **Other agents.** Codex, Antigravity and Hermes, each with a different model and not told which version they had, worked on their own copies of a long-used room. All three found the records they needed, posted the request as a work card, and said that a topic the room never wrote about was not there. Problems they pointed out were fixed in 7.0.1.
- **Leftover processes.** After 7.0.2 was installed, the daemon ended 102 suspended `serve` processes (74 collected over four days, 28 made on purpose to reproduce the cause) and left the 11 running ones alone.

## Not covered

- Linux: the tests, clippy and both smoke runs are run by GitHub's workflow after a push, not on the author's machine. Linux covers the core and BM25 path, not the Windows runtime libraries or model inference.
- Agents using the English instructions in real work have not been observed.
- **Write time in the live room.** The few writes logged after the update took longer (median 6.5 s over 9, against 2.7 s over 56 before). The same writes on copies took the same time in both versions (0.05 s, 0.15 s with file handles), so the cause is not known.
- Going back from 7.0.2 to 6.0.0 or 4.0.0 on a store 7.0.2 has written.
- "Overall goal" is matched as words. A sentence that uses them in another sense passes; the board shows the quote so that people can notice.
- Search relevance on every query, provider token savings, and conversation-log formats other than those in the fixtures.

The ignored per-run `runtime/smoke-*` folders hold result.json and every tool reply as evidence. The release SHA256SUMS.txt and manifest.json bind the ZIP to its files and source commit.
