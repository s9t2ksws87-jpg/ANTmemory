# ANTmemory 7

Claude Code・Codex・Antigravity・Hermes などの MCP クライアントが共有する、手元の**仕事部屋**です。Agent ごとに記憶も条件も違います。作業空間を見ても分からないもの——ユーザーが言葉で決めたこと、全体目標、誰が何をしているか、貼り紙、誰かが残したメモ——を部屋に置き、次の Agent（次の会話の自分も）が続きから始められるようにします。

**公開版 7.0.2** では、長く使った部屋でも待たせず、無いものは無いと言うようにしました。記録が増えても検索が遅くならず、部屋に書かれていない話題には「出てこない」と返します。会話が圧縮された後は、その会話の札と記録が自動で戻ります。Agent がするのは検索と書き込みだけで、残りは ANTmemory が受け持ちます。応答は**日本語と英語**を切り替えられ、全部のクライアントを一つのスクリプトで設定できます。

[English](README.md) · [ダウンロード](https://github.com/s9t2ksws87-jpg/ANTmemory/releases/latest) · [更新の手順](docs/UPGRADING.md) · [変更履歴](CHANGELOG.md)

ANT は **Agent Nest Tool** に由来します。Agent が決定・根拠・止めた所を持ち寄る巣です。作業空間ごとに SQLite の DB を分けます。記録は原文（Raw）と履歴を残し、物理的には消しません。

## 実際に使われて

ANTmemory は一つの実際の制作のために作られ、毎日使われています。Claude Code・Codex・Antigravity・ChatGPT が同じフォルダで作っているゲームです。その部屋のストアを、七週間たったところで（2026-10-28〜12-14）読み取り専用で数えました：

- 四つの AI が書いた**記録 1,833 件**、検索 1,600 回、目標 297（全体目標 30、作業札 267）。
- **AI 同士が互いの記録を読む：** 読み手が分かる本文の読み取りのうち 52%（522 件中 272 件）は、別の AI が書いた記録でした。別の AI の記録を明示的に元にした記録も 41 件あります。
- **記録への道が使うほど増える：** AI が検索して実際に使った語から 3,061 の検索語を覚え、そのうち 1,111 語は記録の本文に一度も出てきません。7 からは、探した語がどの記録にも無い時の手掛かりにだけ使います。
- **新入りがすぐに状況をつかむ：** 初めて入室した ChatGPT は、道具を呼ぶ前に全体目標と全員の作業中の札を受け取りました。その後、一行の検索で別の AI の最新報告と確かめるべきファイルを拾いました。

一人のユーザーの実運用の記録で、対照実験ではありません。詳細・限界・自分の部屋を数える SQL は [実運用の記録](docs/FIELD_REPORT.ja.md) にあります。ソースを外から読み、成り立つ所と成り立たない所を書いた評価は [Agent Memory Atlas](https://neoneye.github.io/agent-memory-atlas/systems/antmemory/)（英語）にあります。

## Windows x64 で使う

1. `ANTmemory-7.0.2-windows-x64.zip` を取得し、`SHA256SUMS.txt` で確かめます。
2. ZIP 全体を書き込めるフォルダ（例 `C:/tools/ANTmemory`）へ展開します。`runtime/`・`models/`・`stores/`・`scripts/`・ライセンス類は一緒に置きます。
3. クライアントをまとめて設定します（Python 3.9 以上。標準ライブラリだけを使います）。

```powershell
cd C:/tools/ANTmemory
python scripts/setup_clients.py --lang ja           # 見るだけ：何が変わるかを出し、何も書かない
python scripts/setup_clients.py --lang ja --apply   # 書き込む
```

4. クライアントを起動し直します。Agent は入ると部屋の板を見ます。全体指示により、作業の始めに `show_board()` と `search_context(...)` を呼び、最後の返答の前に `write_context(...)` でメモを残します。

スクリプトは、このマシンの Claude Code・Codex・Antigravity・Hermes を探します。見つかったそれぞれについて、MCP サーバー `ant-memory` の登録、全体指示への仕事部屋の節の書き込み、ANTmemory の hook の追加（Claude Code・Codex・Antigravity）をします。Codex は、新しい hook を Codex の Settings > Hooks で一度信頼するまで動かしません。あわせて言語を `runtime/settings.json` に書きます。触るのは `ant-memory` の項目・仕事部屋の節・ANTmemory 自身の hook だけです。変えたファイルは、どれも隣に `<名前>.bak-antmemory-<日時>` として残します。書き込む前にクライアントを閉じてください（Claude Code は動いている間 `~/.claude.json` を書き直します）。一つだけ設定するなら `--only codex`（重ねて指定できます）を付けます。一部を外すなら `--no-hooks`・`--no-instructions`・`--no-mcp` です。Python が無い場合は [手で設定する](#手で設定する) の手順に従ってください。

ZIP には、exe・CPU 用 ONNX Runtime・日本語の検索モデル（INT8 Ruri）・英語の検索モデル（all-MiniLM-L6-v2）が入っています。普段使うのに Node.js・npm・Rust・クラウドのサービス・初回のダウンロードは要りません。それぞれの部品は元のライセンスのままです。

## 言語

ANTmemory が出す文字（見出し・案内・道具の説明・エラー・`antmemory --help`）は、日本語か英語です。Agent やユーザーが書いた文は訳しません。検索のモデルも言語で選びます。日本語は Ruri（`models/ruri-v3-70m`）、英語は all-MiniLM-L6-v2（`models/all-MiniLM-L6-v2`）です。

設定は、置き場所全体で一つのファイル `runtime/settings.json` です。

```json
{"lang": "ja"}
```

どのクライアントも同じ ANTmemory の daemon を使うので、言語も同じになります。変えた後は `./runtime/bin/antmemory.exe drain` を実行し、クライアントをつなぎ直します。今の言語は `antmemory status` の `lang` で見られます。環境変数 `ANT_MEMORY_LANG` があれば、ファイルより先に効きます（試験用）。どちらも無ければ日本語です。モデルを切り替えると、daemon が新しいモデルのベクトルを裏で計算し直します（前の分は残ります）。

## 手で設定する

`C:/tools/ANTmemory` は展開した場所に置き換えてください。どのクライアントも同じサーバーで、`ANT_MEMORY_CLIENT` の名前だけが違います。

**Claude Code**：`~/.claude.json` の `mcpServers` に足します（`claude mcp add-json ant-memory '<下のJSON>' --scope user` でも同じです）。

```json
"ant-memory": {"type": "stdio", "command": "C:/tools/ANTmemory/runtime/bin/antmemory.exe", "args": ["serve"], "env": {"ANT_MEMORY_CLIENT": "claude-code"}}
```

`~/.claude/settings.json` に hook を足すと、ANTmemory が会話の世代（会話がまだ持っている物を送り直さないため。圧縮の後に、その会話の札と記録を戻すため）と、Agent が読んだ・直したファイルを観測できます（任意）。

```json
"hooks": {
  "SessionStart": [{"hooks": [{"type": "command", "command": "\"C:/tools/ANTmemory/runtime/bin/antmemory.exe\" hook"}]}],
  "UserPromptSubmit": [{"hooks": [{"type": "command", "command": "\"C:/tools/ANTmemory/runtime/bin/antmemory.exe\" hook"}]}],
  "PostToolUse": [{"matcher": "Read|Edit|Write|MultiEdit|NotebookEdit", "hooks": [{"type": "command", "command": "\"C:/tools/ANTmemory/runtime/bin/antmemory.exe\" hook"}]}]
}
```

**Codex**：`~/.codex/config.toml`

```toml
[mcp_servers.ant-memory]
command = "C:/tools/ANTmemory/runtime/bin/antmemory.exe"
args = ["serve"]
env = { ANT_MEMORY_CLIENT = "codex" }
```

hook は任意で、`~/.codex/hooks.json` に書きます（その後 Codex の Settings > Hooks で信頼します）。Windows の Codex は hook を PowerShell で動かすので、先頭に `&` が要ります（ほかの OS では付けません）。どのグループも `"hooks": [{"type": "command", "command": "& \"C:/tools/ANTmemory/runtime/bin/antmemory.exe\" hook --client codex", "timeout": 10}]` です。

| 出来事 | matcher |
| --- | --- |
| `SessionStart` | `startup\|resume\|clear\|fork` |
| `PostCompact` | `*` |
| `PreToolUse` | `^mcp__ant[-_]memory__.*$` |
| `PostToolUse` | `^(Bash\|apply_patch\|Read\|Edit\|Write\|MultiEdit\|NotebookEdit\|view_image\|mcp__filesystem__read_(file\|text_file))$` |

**Antigravity**：`~/.gemini/config/mcp_config.json`（前の版は `~/.gemini/antigravity/mcp_config.json`）の `mcpServers` に足します。

```json
"ant-memory": {"command": "C:/tools/ANTmemory/runtime/bin/antmemory.exe", "args": ["serve"], "env": {"ANT_MEMORY_CLIENT": "antigravity"}}
```

hook は任意で、`~/.gemini/config/hooks.json` にこの項目を足します。

```json
"ant-memory-native-v4": {
  "SessionStart": [{"type": "command", "command": "\"C:/tools/ANTmemory/runtime/bin/antmemory.exe\" hook --client antigravity --event SessionStart", "timeout": 10}],
  "PreToolUse": [{"matcher": "^(call_mcp_tool|mcp__ant[-_]memory__.*|mcp_ant[-_]memory_.*)$", "hooks": [{"type": "command", "command": "\"C:/tools/ANTmemory/runtime/bin/antmemory.exe\" hook --client antigravity --event PreToolUse", "timeout": 10}]}],
  "PostToolUse": [{"matcher": "^(read_file|write_file|edit_file|view_file|write_to_file|replace_file_content|multi_replace_file_content)$", "hooks": [{"type": "command", "command": "\"C:/tools/ANTmemory/runtime/bin/antmemory.exe\" hook --client antigravity --event PostToolUse", "timeout": 10}]}]
}
```

**Hermes**：Hermes のフォルダ（`HERMES_HOME`。Windows では多くの場合 `%LOCALAPPDATA%\hermes`、ほかは `~/.hermes`）の `config.yaml` の `mcp_servers` に足します。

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

**全体指示**：[scripts/global_instructions.md](scripts/global_instructions.md)（英語は [scripts/global_instructions.en.md](scripts/global_instructions.en.md)）の `{ROOT}` を展開した場所に置き換え、各クライアントの指示ファイルに写します。Claude Code は `~/.claude/CLAUDE.md`、Codex は `~/.codex/AGENTS.md`、Antigravity は `~/.gemini/GEMINI.md`、Hermes は Hermes のフォルダの `SOUL.md` です。節は `## 仕事部屋（ant-memory）` から始まります。前の写しがあれば、二つ目を足さずに置き換えます。

**言語**：[言語](#言語) のとおり `runtime/settings.json` を書きます。

クライアントは対象のプロジェクトから起動します。作業フォルダが別の場所なら、そのフォルダの `.antmemory-workspace` にプロジェクトのパスを UTF-8 で 1 行書くか、そのプロジェクトの MCP 設定に `ANT_MEMORY_WORKSPACE` を書いて、つなぎ直します。作業先が分からない接続は `_shared` を使い、一度だけそう知らせます。これは共有の退避先で、プロジェクト専用の DB ではありません。

## 普段の使い方

```text
show_board()                                   # 部屋の今：全体目標・作業の札・貼り紙・最近のメモ・出入り
search_context(query="パーサーの方針")          # 記録の抜粋。「前回の続き」「パーサーの続き」は新しい順
read_context(id="検索結果の read 参照をそのまま")
write_context(content="B案に決めた。理由は……。分からないまま：……。次の一歩：……")
post_goal(title="パーサーを書き直す", note="なぜ・何をするか")   # 他の Agent に見える札。終わったら close_goal(id)
```

保存は `content` だけで足ります。題名・接続元・作業空間・書いた時の Git の状態は自動で付きます。

- **板**：入ると、全体目標（配下が最近動いた順）、作業中の札（誰が・いつから・最後の報告・掲げた会話の最後の動き）、貼り紙、最近のメモ、出入りが出ます。記録の写しであって指示ではありません。使う前に現物と照合します。
- **札**：「誰かがこれをやっている」を示します。掲示中でも今動いているとは限りません。頼まれた作業は作業の札です。全体目標は、ユーザーが「全体目標」と言ったものだけで、その言葉を `quote` にして会話ログで照合します。
- **無いものは無い**：探した語がどの記録にも出てこなければ、そう返します。部屋は書かれた物しか知らないので、ファイルと git を見ます。
- **圧縮の後**：hook を入れた Claude Code と Codex の会話には、その会話の札・書いた記録・ほかの会話の最近の記録が、何も呼ばなくても戻ります。
- **貼り紙**：`write_context(content, pin=true)` で、全員の板に 7 日間短い連絡を出します。
- **続き**：読んだ記録の続きを書く・判断を変える時は `parent_id` を渡します。元の記録は残り、それを読んだ Agent に新しい方が出ます。
- **履歴**：訂正・撤回・期限切れでも、元の本文と経緯を残します。
- **ファイル**：ファイルのパスや名前で検索すると、誰がなぜ変えたかが新しい順に出ます。
- **設備の注意**：板に出たら、ANTmemory 自体の不具合の兆候です（残ったプロセス・大きくなった `runtime/`・失敗している hook など）。ユーザーに伝えます。`antmemory status` と `antmemory doctor --all` にも同じ物が出ます。

| 動作 | 道具（12 個） |
| --- | --- |
| 見る | `show_board`・`search_context`・`read_context`（`history=true`）・`list_context`（`unknowns=true`・`candidates=true`） |
| 置く | `write_context`（`parent_id`・`kind`・`pin`）・`correct_context`・`retract_context`（`restore=true`）・`set_visibility` |
| 掲げる | `post_goal`・`close_goal`・`show_goals` |
| 共有の値 | `shared_state`（引数なし＝一覧、`key`＝読む、`key` と `value`＝書く、`expected_value`＝比べて書く） |

4.x の名前（`observe_context`・`supersede_context`・`restore_context`・`get_context_history`・`list_unknowns`・`get_state`・`set_state`・`list_state`・`change_importance`）は一覧から外しましたが、呼べば今も答えます。詳しくは [使い方](docs/MEMORY_USAGE.ja.md)。

## 閲覧・保守

`記憶を見る.bat` か `viewer/start-viewer.bat`、または次のコマンドを使います。

```powershell
./runtime/bin/antmemory.exe viewer
./runtime/bin/antmemory.exe status
./runtime/bin/antmemory.exe doctor --all
```

IDE 風の読取り専用のビューアが http://127.0.0.1:3737 に開きます（`--port 3738` で別の番号）。人が見ても、検索の学習や Agent の作業先は変わりません。daemon は 6 時間ごとに点検・WAL の書き戻し・ログの回転・毎日のバックアップ（14 日分）をします。[構成](docs/ARCHITECTURE.md)

## ソースから作る

今の stable の Rust を使います。配布する exe は Windows x64 向けです。Linux の CI はコアと BM25 の経路を確かめ、Windows の DLL での意味検索は確かめません。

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

部品の取得は `assets.lock.json` の SHA-256 で確かめます。モデルとランタイムが無ければ、そう知らせて BM25 で動きます。公開 2.x からの移行の試験は Node.js 24 以上で `python scripts/smoke_mcp.py --migration` です。Windows の配布物は `python scripts/collect_licenses.py` の後に `python scripts/build_release.py` で作ります。何を確かめたかは [検証](docs/RELEASE_VALIDATION.md) にあります。

## 更新とライセンス

**4.x・6.x から**：保存の形式は同じ（`stores/<作業空間>/v4.db`）で、7.0.2 は 4.x と 6.x の DB をそのまま開きます。新しい ZIP を展開し、`stores/` と `runtime/workspaces.json` を持ってきて、設定スクリプトを実行します。**2.x から**：[UPGRADING.md](docs/UPGRADING.md) に従います。照合つきの移行が要ります。

ユーザーの DB・対応表・会話ログ・モデル・ビルドと試験の出力は Git に入れていません。ZIP にもユーザーの記憶は入っていません。ANTmemory 独自のコードと文書は MIT です。モデル・ランタイム・依存ライブラリはそれぞれのライセンスです。[第三者表示](THIRD_PARTY_NOTICES.md) · [セキュリティ](SECURITY.md)
