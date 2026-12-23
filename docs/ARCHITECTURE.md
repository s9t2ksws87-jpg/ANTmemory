# Native architecture

```text
MCP clients -> antmemory serve (stdio shim per connection)
            -> deployment-specific local IPC
               -> antmemory daemon (one writer per workspace)
                  -> stores/<workspace>/v4.db
                  -> local embedding worker
```

am-domain defines commands/contracts; am-store owns transactions, lifecycle, snapshots/import and learning indexes; am-anchor re-observes source handles; am-embed runs tokenizers/ONNX; am-tools implements the 12 listed tools (the 4.x names still answer), the board, ranking, output and cards; am-cli owns IPC, maintenance, migration, installation and Viewer.

Raw is append-only. Lifecycle, visibility and search indexes are separate. Search/read/use are distinct observations: opening a result is a recall association, not proof of usefulness. Explicit rejection also reduces recall. Learned words do not enter the ranking; they are offered as a hint only when no record contains the words of the query. "Not here" is decided from the text alone (including withdrawn and hidden records), never from vector distance. Derived summaries can be rebuilt from retained evidence without changing Raw.

Two embedding models are supported. Ruri (Japanese) uses retrieval prefixes; all-MiniLM-L6-v2 (English, 384 dimensions, up to 512 tokens) uses none; both use masked mean pooling and L2 normalization. The language setting (`runtime/settings.json` or `ANT_MEMORY_LANG`) chooses which model is tried first and which language ANTmemory writes its own text in; it never translates stored records. Model identity includes the file fingerprint/contract, so model changes queue re-embedding rather than reusing incompatible vectors. The bundled INT8 ruri-v3-70m has 384 dimensions and up to 8,192 input tokens; project/language quality still needs observation. Arbitrary ONNX architectures are not automatically interchangeable: supported directory contracts are explicit.

Normal output prioritizes Raw excerpts, whole-response estimates and continuation. C2 reuse requires observable compaction generations. C0/C1 never assume an agent retained old replies. Unshown pages are not marked read.

The board is a rendering of records (goals, posted cards, pinned notices, newest notes, connections), not instructions. Cards are short headings, not an autonomous planner. Agents control work cards. An overall goal needs a quote that contains "overall goal" (or 「全体目標」) and is found in a supported conversation log; any other request is posted as a work card. This checks the words, not the user's approval of their use. Viewing another card never implicitly selects its work. Reports differ from MCP-observed execution; actions outside MCP can remain unobserved.

The daemon checks the installation every 6 hours (leftover shims, runtime size, old executables, failing hooks) and reports problems as facility warnings on the board and in status/doctor. It also refreshes the SQLite row statistics (opening a store does too), without which searches slow down as a room grows. On Windows it ends `serve` processes of this installation that never ran and lost their parent, once a minute.

After compaction, the hook reply adds a short continuation to the conversation (its cards, its notes, other conversations' newest notes): Claude Code through `SessionStart`, Codex through the first hook after `PostCompact`. The text is a rendering of records made at that moment.

The IDE-style Viewer is read-only on loopback. Human browsing neither trains recall nor changes a session's work. This is a trusted local-user tool, not a remote tenant boundary.
