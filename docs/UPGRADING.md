# Upgrading ANTmemory

## From 6.x or 4.x to 7.0

7.0 keeps the store format of 4.x and 6.x (`stores/<workspace>/v4.db`) and opens it in place; no migration step is needed. What was tested: a record, its Raw, a posted card and a shared value written by the 4.0.0 and by the 6.0.0 executable are found and read unchanged by 7.0.2 (`smoke_mcp.py --upgrade-from`).

1. Close the MCP clients and run `./runtime/bin/antmemory.exe drain` in the old installation, so its daemon stops.
2. Back up `stores/` and `runtime/workspaces.json`.
3. Either extract the 7.0.2 ZIP over the old folder (it does not contain `stores/` or `runtime/workspaces.json`), or extract it into a new folder and copy `stores/` and `runtime/workspaces.json` there.
4. Run `python scripts/setup_clients.py --lang en` (or `ja`) to see what changes, then again with `--apply`. It points every client at the new executable, replaces the older work-room section of the global instructions and adds ANTmemory's hooks for Claude Code, Codex and Antigravity (Codex asks you to trust new hooks once). From 6.x this step is still needed: the rule for overall goals changed. Hooks that already run this executable stay as they are. Without Python, follow "Set up clients by hand" in the README.
5. Restart the clients. The 4.x tool names still answer, so older notes and habits keep working.

Two things behave differently after the update. A request quoted with `kind="overall"` is posted as a work card unless the quote says "overall goal" (or 「全体目標」). Overall goals that older versions posted stay as they are; `antmemory overall --store <workspace>` lists them if you want to turn some into work cards.

Going back to 6.0.0 or 4.0.0 on a store that 7.0 has written to was not tested. To go back, stop 7.0 the same way and restore the backup from step 2 into the older installation.

## From public 2.x

Version 4 changed the runtime and storage layout, and later versions keep it. Keep an offline backup of the whole stores/ directory and runtime/workspaces.json, plus the old release. Never run both generations against one installation.

The CLI calls the older store.db format **v3** internally; its importer also handles public 2.x native databases. The public-2.x fixture verifies Raw, withdrawal, state and unmapped rows; it is not proof that every user's database is already migrated. Old source remains at tag v2.0.0 and legacy/v2/.

## Windows procedure

1. Stop MCP clients using the old installation. Back up stores/ and the workspace registry. An offline folder copy or SQLite backup API retains WAL data; copying only a live main DB file may not.
2. Extract the complete 7.0 ZIP into a new folder. Copy the backed-up stores/ and registry into that folder, retaining the original backup. Use another copy for rehearsal when possible.
3. Open PowerShell in the new installation and rehearse a store conversion:

```powershell
$env:ANT_MEMORY_ROOT = (Get-Location).Path
./runtime/bin/antmemory.exe migrate --rehearse --from ./stores/my-project/store.db --out-dir ./runtime/rehearsal-my-project --registry ./runtime/workspaces.json
```

Replace my-project with the actual old store name. If no registry exists, use --workspace-root C:/projects/my-project instead. Inspect the migration report and equality results. Rehearsal snapshots into a separate v4.db and retains unmapped tables; it does not replace the source DB.

4. Freeze old-format writers, convert and verify:

```powershell
./runtime/bin/antmemory.exe cutover freeze --all
./runtime/bin/antmemory.exe migrate --final --all
./runtime/bin/antmemory.exe doctor --all
```

Freeze will not call a running writer stopped. Close listed clients and retry; --confirm-stop explicitly authorizes stopping matching processes. Enumeration failures are not zero writers. A failed conversion leaves a failed candidate/report instead of declaring success.

5. Configure the new executable with args ["serve"], or the new Node bridge, and restart MCP connections. Check the route and representative Raw, history, state and UNKNOWNs.

Old stores/snapshots remain. Already-running old launchers do not gain new freeze rules merely because their files were replaced; keep old clients stopped. Never upload store files or private configuration to the public repository.

## Rollback

Stop the new version before using the old release. If no new data needs retaining, restore the offline pre-upgrade backup. Otherwise use export-v3 --store my-project --out C:/recovery/store.db against the final migration snapshot, inspect its verification, and keep the new data and reports. Supplemental export tables retain data only the new format has; goal cards and connection observations do not acquire identical 2.x behavior.

## 日本語の要点

**6.x・4.x から 7.0**：保存の形式は同じで、移行の手順は要りません。クライアントを閉じて旧版で `antmemory drain`→`stores/` と `runtime/workspaces.json` をバックアップ→7.0 の ZIP を展開（上書きでも新しいフォルダでもよい。ZIP に `stores/` の中身と対応表は入っていません）→`python scripts/setup_clients.py --lang ja` で確かめて `--apply`→クライアントを起動し直す、の順です。6.x からでも設定スクリプトは要ります（全体目標の決まりが変わったため）。同じ exe を指している hook は書き換えません。4.0.0 と 6.0.0 が書いた記録・原文・札・共有の値を 7.0.2 が読めることを確かめています。7.0 が書いた後に前の版へ戻すことは試していないので、戻すならバックアップを使います。変わった点は二つです。`kind="overall"` で呼んでも、引用に「全体目標」が無ければ作業の札になります。前の版が掲げた全体目標はそのまま残り、`antmemory overall --store <作業空間>` で一覧を出して整理できます。

**公開 2.x から**：旧クライアント停止→フォルダ全体のバックアップ→新しい配置へコピー→予行照合→凍結と最終変換→点検→MCP再接続の順です。CLI内の「v3」は公開2.xのnative DBも含む旧形式の呼称です。store.dbを消して置換する手順ではありません。停止未確認や照合失敗のまま進めず、切戻しでも両世代を同時起動しません。
