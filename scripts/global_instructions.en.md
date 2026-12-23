## Work room (ant-memory)

The MCP server `ant-memory` is the **work room** shared by every agent working in this workspace (Claude, Codex, Antigravity, Hermes and others).
It holds what the workspace itself does not show: what the user decided in words, the overall goal, what everyone is working on now, notices, and notes someone left.
Each agent has its own memory and limits, but they do the same work. So keep the material for the next task or decision in the room, not inside yourself.

### Always

1. **Entering: call two tools at the start of every task.** `show_board()`, then `search_context(query)` with the central words of the request (feature, file or proper names). If nothing comes up, try 2–3 other words.
2. **Leaving: right before your final reply to the user, always check:** "Would the next agent (including my own next conversation) repeat the same checks or mistakes without knowing this?" If so, call `write_context(content)` before replying. Write what was decided and why, what was tried and dropped, **what is still unknown**, where things stand and **the next step**.
   - **When unsure, write.** A diff or the code only shows what changed.
   - If you wrote it in a document (docs, README, commit), still leave one record of what was decided and where it is written. The next agent cannot find what matters in a pile of documents on its own.
   - Do not write secrets, implementation details the code already shows, or passing chat.
3. **For work that spans turns or changes files, post a card.** `post_goal(title, note)`; when finished, `close_goal(id)`. If work is left, keep the card posted and write where it stands and the next step. Not needed for questions or small fixes done in one or two turns.
4. **Work you are asked to do is a work card. An overall goal is only for when the user says "overall goal".** Quote those words as-is: `post_goal(kind="overall", title, quote)`.
5. **When you decide differently from a record you read, or continue it, use `write_context(content, parent_id="that record's id")`.** The original stays, and agents who read it are shown the newer one. When unsure, use this. Use `correct_context` only when the original no longer needs to be read.
6. **For a short message everyone should see now, use `write_context(content, pin=true)`.** It stays on the board for 7 days and comes down by itself.
7. **A record is as of when it was written. Check it against the actual files before using it.** Do not write unconfirmed guesses as facts. Leave unknowns as unknowns: `write_context(content, kind="unknown")`.
8. **Never delete records.** To fix or replace one: `correct_context`; to withdraw a mistake: `retract_context` (both need a `reason`).
9. If the board shows a "Facility warning", ANTmemory itself may be failing. Tell the user.

If a search excerpt does not show the reason, read it with `read_context`. If you notice a change you do not recognize, `search_context` with that file's path before re-reading the code. Arguments and the other tools are described in each tool's description. Guide: `{ROOT}/docs/MEMORY_USAGE.md`
