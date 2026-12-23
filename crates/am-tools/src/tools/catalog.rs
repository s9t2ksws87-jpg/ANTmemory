//! 公開するtoolの一覧（名前・説明・引数）と、接続時の案内。
//!
//! V5の一覧は12個。動作は「見る（show_board・search_context・read_context・list_context）」
//! 「置く（write_context・correct_context・retract_context・set_visibility）」
//! 「掲げる（post_goal・close_goal・show_goals）」と、共有の値（shared_state）。
//! v4まで別のtoolだった操作は、同じ動作の引数に畳んだ（`FOLDED`）。古い名前で呼ばれても同じ処理をする。

use super::*;

pub(super) fn schema(props: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": props, "required": required, "additionalProperties": true })
}

/// v4までのtool名と、V5での呼び方。一覧には出さない（毎回の会話に定義を載せない）が、呼ばれれば同じ処理をする。
pub const FOLDED: &[(&str, &str)] = &[
    ("observe_context", "write_context(kind=…)"),
    ("supersede_context", "correct_context(id, content, reason)"),
    ("restore_context", "retract_context(id, reason, restore=true)"),
    ("change_importance", "（重要度は選別に使っていない / importance is not used for ranking）"), // 両語
    ("get_context_history", "read_context(id, history=true)"),
    ("list_unknowns", "list_context(unknowns=true)"),
    ("get_state", "shared_state(key)"),
    ("set_state", "shared_state(key, value)"),
    ("list_state", "shared_state()"),
];

/// 一覧の説明には出さないが、渡されても黙って受け取る引数（細かい調整・v4までの名前）。
pub(super) const QUIET_ARGS: &[&str] = &[
    "importance", "reason", "source_ref", "via", "min_score", "search_mode", "known_revisions", "fresh", "goal", "limit", "detail",
    "include_resolved", "include_history", "clear_ttl", "revision", "full",
    // 役に立ったか・無関係かの申告（V7で一覧から外した）。作者「AIエージェントが検索や書き込みを行うだけで完結し、
    // それ以外のすべてをANTmemory側で受け持つ」。渡されれば今まで通り記録する。
    "used", "verdict", "not_relevant",
];

pub fn list() -> Value {
    let strs = json!({ "type": "array", "items": { "type": "string" } });
    let anchors = json!({ "type": "array", "items": { "type": "string" },
        "description": pick!("現物のパス（doc/a.md#見出し、src/x.rs:L10-L30）", "Paths of the actual files (doc/a.md#heading, src/x.rs:L10-L30)") });
    let budget = json!({ "type": "integer", "minimum": 100, "description": pick!("応答の概算token上限", "Approximate token limit of the reply") });
    let tools = vec![
        json!({ "name": "show_board",
            "description": "Call on entering. See the overall goal, work cards, notices, newest notes and recent visitors. To resume a card, open its last report with read_context.",
            "inputSchema": schema(json!({ "token_budget": budget.clone() }), &[]) }),
        json!({ "name": "search_context",
            "description": pick!(
                "Search the room's records. Try \"前回の続き\" for newest notes or \"GMS の続き\" for one topic. A file path/name finds records with file handles or edits, newest first with writers. Default: 4 excerpts, ~1400 tokens. Pass the read reference to read_context as-is.",
                "Search the room's records. Try \"latest\" for newest notes or \"latest on login\" for one topic. A file path/name finds records with file handles or edits, newest first with writers. Default: 4 excerpts, ~1400 tokens. Pass the read reference to read_context as-is."
            ),
            "inputSchema": schema(json!({
                "query": { "type": "string" },
                "top_k": { "type": "integer", "minimum": 1, "maximum": 20, "description": pick!("件数（既定4）", "Number of results (default 4)") },
                "tags": strs.clone(), "agent": { "type": "string", "description": pick!("書き手で絞る", "Only records by this writer") },
                "include_history": { "type": "boolean", "description": pick!("置き換え・撤回済みも含める", "Include replaced and retracted records") },
                "include_hidden": { "type": "boolean", "description": pick!("cold/archiveも含める", "Include cold/archive records") },
                "full_content": { "type": "boolean", "description": pick!("抜粋でなく全文", "Full text instead of excerpts") },
                "token_budget": { "type": "integer", "minimum": 50, "description": pick!("応答の概算token上限", "Approximate token limit of the reply") },
                "verbose": { "type": "boolean" }
            }), &["query"]) }),
        json!({ "name": "read_context",
            "description": "Read a record in full, with its handles re-checked against the files as they are now, its follow-ups and later records on the same files. start/length/around or token_budget read part of it; anchor_offset pages the handles; history=true shows its events and replacement links.",
            "inputSchema": schema(json!({
                "id": { "type": "string", "description": pick!("検索結果のread参照（id@…）をそのまま。普通のidも可", "The read reference from a search result (id@…) as-is; a plain id also works") },
                "history": { "type": "boolean" }, "verbose": { "type": "boolean" },
                "start": { "type": "integer", "minimum": 0 }, "length": { "type": "integer", "minimum": 1 }, "around": { "type": "integer", "minimum": 0 },
                "token_budget": budget.clone(),
                "anchor_offset": { "type": "integer", "minimum": 0 }, "anchor_limit": { "type": "integer", "minimum": 1, "maximum": 50 }
            }), &["id"]) }),
        json!({ "name": "list_context",
            "description": "List records newest first with short previews and continuation. unknowns=true lists open questions with their follow-ups; candidates=true lists ordinary notes that may hold an open question (not confirmed).",
            "inputSchema": schema(json!({ "agent": { "type": "string" }, "tags": strs.clone(), "unknowns": { "type": "boolean" }, "candidates": { "type": "boolean" },
                "offset": { "type": "integer", "minimum": 0 }, "token_budget": budget.clone(), "verbose": { "type": "boolean" } }), &[]) }),
        json!({ "name": "write_context",
            "description": "Leave material for the next decision: what was decided and why, what was dropped, what is still unknown, the next step. When unsure, write. Only content is needed. parent_id links this to a record it continues or changes (the old record stays and shows this one). kind=unknown keeps an open question (list_context(unknowns=true)); hypothesis needs a parent unknown; resolves_unknown=true needs kind=observation and its parent. pin=true posts it on the board for 7 days.",
            "inputSchema": schema(json!({
                "content": { "type": "string" }, "topic": { "type": "string" }, "tags": strs.clone(),
                "parent_id": { "type": "string" }, "kind": { "type": "string", "enum": ["unknown", "hypothesis", "observation"] }, "resolves_unknown": { "type": "boolean" },
                "pin": { "type": "boolean" }, "anchors": anchors.clone(), "ttl_days": { "type": "number", "exclusiveMinimum": 0 }
            }), &["content"]) }),
        json!({ "name": "correct_context",
            "description": "Replace or fix a record. Give only what changes; the rest is inherited. The old record stays as history and points to the new one. reason required.",
            "inputSchema": schema(json!({
                "id": { "type": "string" }, "reason": { "type": "string" }, "content": { "type": "string" }, "topic": { "type": "string" },
                "tags": strs.clone(), "pin": { "type": "boolean" }, "anchors": anchors.clone(), "ttl_days": { "type": "number", "exclusiveMinimum": 0 }
            }), &["id", "reason"]) }),
        json!({ "name": "retract_context",
            "description": "Withdraw a wrong record without deleting it. restore=true brings back a retracted or expired one. reason required.",
            "inputSchema": schema(json!({ "id": { "type": "string" }, "reason": { "type": "string" }, "restore": { "type": "boolean" } }), &["id", "reason"]) }),
        json!({ "name": "set_visibility",
            "description": "hot = pinned on the board, warm = normal, cold/archive = left out of ordinary search. reason required.",
            "inputSchema": schema(json!({ "id": { "type": "string" }, "visibility": { "type": "string", "enum": VISIBILITY }, "reason": { "type": "string" } }), &["id", "visibility", "reason"]) }),
        json!({ "name": "post_goal",
            "description": pick!(
                "Post a work card (title), or edit one (id). The new card becomes your work target; parent defaults to it (\"none\" for a root card). A request from the user is a work card. kind=overall is only for words where the user says 「全体目標」, quoted verbatim and verified in the conversation log.",
                "Post a work card (title), or edit one (id). The new card becomes your work target; parent defaults to it (\"none\" for a root card). A request from the user is a work card. kind=overall is only for words where the user says \"overall goal\", quoted verbatim and verified in the conversation log."
            ),
            "inputSchema": schema(json!({
                "title": { "type": "string", "description": pick!("短い名前（24字まで。長ければ丸める）", "Short name (up to 24 characters; longer names are shortened)") },
                "note": { "type": "string", "description": pick!("なぜ・何をするか", "Why, and what will be done") },
                "kind": { "type": "string", "enum": ["work", "overall"] },
                "quote": { "type": "string", "description": pick!("ユーザー発言の引用（原文のまま、8字以上）", "The user's words, quoted verbatim (8+ characters)") },
                "parent": { "type": "string" }, "id": { "type": "string", "description": pick!("編集する札（title・note・parent を変える）", "Card to edit (changes title, note, parent)") }
            }), &[]) }),
        json!({ "name": "close_goal",
            "description": pick!(
                "Take a card down when finished: done / dropped / merged (into). A card with work left stays posted. An overall goal comes down with a later user quote that names its number or says 「全体目標」.",
                "Take a card down when finished: done / dropped / merged (into). A card with work left stays posted. An overall goal comes down with a later user quote that names its number or says \"overall goal\"."
            ),
            "inputSchema": schema(json!({
                "id": { "type": "string" }, "state": { "type": "string", "enum": ["done", "dropped", "merged"] },
                "reason": { "type": "string" }, "into": { "type": "string" }, "quote": { "type": "string" }
            }), &["id"]) }),
        json!({ "name": "show_goals",
            "description": "Cards and their basis, without changing your work target. id shows one card and its children; trace=true adds its reports; enter=true makes it your work target (id=\"none\" clears it).",
            "inputSchema": schema(json!({
                "id": { "type": "string" }, "trace": { "type": "boolean" }, "enter": { "type": "boolean" }, "verbose": { "type": "boolean" },
                "offset": { "type": "integer", "minimum": 0 }, "token_budget": budget.clone()
            }), &[]) }),
        json!({ "name": "shared_state",
            "description": "Shared key/value for coordination between agents. No arguments lists the keys; key reads its value as JSON; key and value write it (expected_value makes the write compare-and-set).",
            "inputSchema": schema(json!({ "key": { "type": "string" }, "value": {}, "expected_value": {}, "query": { "type": "string", "description": pick!("keyの部分一致で絞る", "Filter keys by substring") },
                "offset": { "type": "integer", "minimum": 0 }, "token_budget": budget.clone() }), &[]) }),
    ];
    json!({ "tools": tools })
}

/// 接続時の案内（MCP の instructions）。
pub fn instructions() -> &'static str {
    pick!(
        "ANTmemory: この作業空間でAgentたちが共有する仕事部屋。入ったら show_board()、探すなら search_context(query)、残すなら write_context(content)。記録は書かれた時点のもの。現物と照合して使う。ユーザーへ最後の返答を書く前に、決めたこと・理由・分からないまま残したこと・次の一歩を write_context で残す。",
        "ANTmemory: the shared work room of the agents in this workspace. On entering, call show_board(); to look something up, search_context(query); to leave something, write_context(content). A record is as of when it was written; check it against the actual files. Before your final reply to the user, leave what was decided, why, what is still unknown and the next step with write_context."
    )
}
