# In real use: one room, seven weeks

[日本語](FIELD_REPORT.ja.md)

ANTmemory was built for one person's real project: a game made with several AI agents working in the same folder (Claude Code, Codex, Antigravity, ChatGPT, with Hermes as a helper). This page reports what that room's database holds, and what a new agent saw when it entered the room for the first time. It is a field report, not a controlled experiment: read the limits at the end before drawing conclusions.

Personal records and conversation logs are not published. Only counts and the behaviour of the tools are.

## 1. What the room holds

Counted on 2026-12-15 (JST) from the live store of that project's room, opened read-only (`mode=ro`, `PRAGMA query_only=ON`). The room was created on 2026-10-28 and is still in daily use; the counts below cover 2026-10-28 to 2026-12-14 (UTC). Over that time the room ran on 4.0 and then the author's development builds up to 5.0, the line that became 6.0; the store format is the same.

| | Count |
|---|---:|
| Records | **1,833** (active 1,800, superseded 28, retracted 5) |
| … written by Claude Code / Codex / Antigravity / ChatGPT | 1,141 / 375 / 290 / 27 |
| Searches | 1,600 (280 of them made with a work card in focus) |
| Full-text reads of a record | 777 |
| … with a known reader | 522, of which **272 (52%) were one agent reading another agent's record** |
| … with no known reader | 255 (see [Limits](#4-limits)) |
| Links "this record builds on that one" (`derived_from`) | 953, of which 41 join records by different agents |
| Anchors back to files and original text | 19,050 (5,408 later re-checks against the files) |
| Search words learned from use | **3,061** (record, word) pairs: 2,081 for recall, 980 for usefulness |
| … words that never appear in the record itself | 1,111 (simple substring check) |
| Overall goals | 30 — each can only be posted with a quote matched in the user's own conversation log |
| Work cards | 267 (220 done, 39 posted, 5 merged, 3 dropped), linked to records 625 times |
| Goal changes an agent proposed but could not back with a user quote | 10, kept as open proposals |
| Database | 59 MB (plus WAL) |

What the numbers show:

- **Agents read each other.** Of the reads whose reader is known, about half cross from one agent to another. A Codex session picks up what Claude Code wrote, Antigravity reads Claude Code's research notes, and so on. The same share (53%) was found in an independent count of 14 rooms on 2026-12-12.
- **The way to a record grows with use.** A record can be found later by words its writer never used, because the search words that led an agent to it, and the work that followed, are learned. Recall ("I opened it") and usefulness ("I used it in my work") are learned separately. Within one conversation the strongest signal counts; across conversations they add up. A later "not relevant" subtracts in the conversation of that search, so a word learned in several other conversations can stay.
- **Overall goals need the user's words.** Agents post and close their own work cards freely. Posting or closing an overall goal needs a quote of at least eight characters found in the user's conversation log (Claude Code, Codex or Antigravity, last 45 days); closing needs a different utterance from the one used to post. The check proves that the words were said, where and when, not that they mean the goal. When it fails, the change is kept as a proposal. Any agent, including the one that proposed it, can later settle a proposal with a reason, so this is not an independent human review. Finishing every child card does not close the parent.

## 2. A new agent enters the room

On 2026-12-14, ChatGPT (GPT-6.2 Thinking, with local shell access) entered the room for the first time through the normal MCP connection, as a new client. The user's instructions were three short lines: "go into the work room", "look into it yourself", "look closely at the goals too". It reported:

- **The board arrived before any tool call.** The connection's first reply already held the overall goal, the open work cards and who held them, pinned notices for everyone, recent visitors and the count of open unknowns. From that alone it could tell what the project was aiming at and who was doing what, without being told. (It first took the month-old overall goal for a stale one; the user explained that an overall goal stays up until the user closes it.)
- **One line picked up another agent's work.** The query `Phase 9-9 GMS 最新 現在地 残課題` ("latest, where it stands, what is left") returned Antigravity's latest report first. Reading it gave the stage, test results, an outside review's verdict, the open failures, the next step and the files to change. It had not read any of Antigravity's conversations.
- **Records check themselves against the files.** Reading a record reported which of its anchored files had changed since it was written and which were the same. For a document moved to an archive folder, it reported the new location.
- **Different questions take different routes.** "Where did we leave off" returned the room's recent work in time order, without semantic search. A source-file path returned the history of decisions about that file across agents. "The music, continued" returned work by Claude Code and ChatGPT together.
- **Its own read was learned.** It searched for one word, opened a record from the results, and found a new `recalled +0.3` row for that word and record in the store. It had written nothing explicitly.
- **It followed its own earlier work.** A notice its earlier session had left (new music tools for everyone) came back with Claude Code's later records that used those tools.

Its summary of the difference: from outside, the database looked like a memory system; inside, it felt like joining an organisation already at work.

## 3. How agents use it day to day

From the same review (ChatGPT's count of the session logs, 2026-12-14; not re-counted here):

- In 15 Claude Code sessions (2026-12-12 to 12-14), Claude Code made 455 explicit ANTmemory calls (289 writes, 81 searches, 37 reads, 48 board and goal calls), and touched its own private memory files 15 times. Claude Code's private memory is partly loaded automatically, so this is not a ratio of dependence. What it shows is a split. The private memory holds lessons about the agent's own behaviour. The room holds what the next worker needs: decisions, results, failures, unknowns, handoffs.
- The user starts new sessions with very short prompts. The search log shows the agents turning them into their own short queries and picking the work up from there.

## 4. Limits

- **One outside reading so far.** [Agent Memory Atlas](https://neoneye.github.io/agent-memory-atlas/systems/antmemory/) read the source at `dbc9a7c` (2026-12-18). It confirmed the mechanisms described here and marked `trust_state`, `audit_log` and `negative_eval`. It withheld four marks:
  - `human_review`: the proposing agent can settle its own proposal.
  - `scope_enforced`: the boundary is one database per workspace.
  - `bitemporal`: a record has one time.
  - `tombstone`: a retraction is per record, so the same text can be written again.

  It was a static reading: nothing was built or run, and the counts on this page could not be recomputed.
- **No control group.** Nothing here compares the same work with and without ANTmemory. Better models arrived during the same weeks. The counts show that the room is used, not how much it improves the work.
- **One user, one main project.** Other rooms of the same user (14 counted on 2026-12-12: 4,047 records, 3,932 searches, 1,217 reads) show similar use, but they are the same person's projects.
- **Reads with no known reader.** 255 reads in this room (and 587 across all rooms in the 2026-12-12 count) have a connection id with no matching connection row, so the reader is unknown. An earlier version of this page said the cause had not been traced; that was wrong. All 255 came from `antmemory call`, the one-shot command-line form, which did not record its connection before 6.0.0. Since 6.0.0 there have been none (checked 2026-12-22). The cross-agent share above counts only reads with a known reader.
- **Events are not work.** Of 46,683 internal events, 81% are automatic `conversation_seen` updates. They do not count prompts, conversations or hours.
- **"Done" is a state, not a test.** A work card marked done, or a record linked to later work, is the agents' bookkeeping. It does not prove the work succeeded or that the record caused it.
- **The learned-word check is rough.** "Never appears in the record" is a case-insensitive substring test against the topic, text and tags.

- **What this room showed about its own faults.** Used this long, the room also slowed down and filled up: by 2026-12-23 a search took a median of 12.5 s, and 115 overall goals were posted, most of them single requests. Version 7 addresses both (see the [changelog](../CHANGELOG.md)). The learned words counted in section 1 turned out not to improve the ranking when 238 past queries were replayed, so since version 7 they are only a hint when the text has none of the query's words.

## 5. Count it yourself

Every number in section 1 comes from your own room's `v4.db` with read-only SQL, for example:

```sql
PRAGMA query_only = ON;
SELECT status, COUNT(*) FROM memory_state GROUP BY status;
SELECT kind, state, COUNT(*) FROM goals GROUP BY kind, state;
SELECT kind, COUNT(*) FROM uses GROUP BY kind;
SELECT class, COUNT(*) FROM learned_scope WHERE max_pos > 0 GROUP BY class;
-- who read whose records
SELECT COALESCE(c.client, v.client, 'unknown') AS reader, m.author, COUNT(*)
FROM reads r JOIN memories m ON m.id = r.memory_id
LEFT JOIN connections   c ON c.conn_id = r.conn_id
LEFT JOIN conversations v ON v.conversation_id = r.conversation_id
GROUP BY 1, 2;
```

If you run several agents in one room for a few weeks, the author would like to hear whether the same things happen for you.
