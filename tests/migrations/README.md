# Copy idle sessions to an offline node

**English** · [简体中文](README.zh-CN.md)

`tools/dev/migrate-idle-sessions.py` copies local RPC sessions to an offline HTTP node. Explicitly exclude the current session. Other locked sessions are skipped. The script leaves source registrations and JSONL intact, reads no passwords and sends no process signals.

```powershell
python -m unittest discover -s tests/migrations -v
python tools/dev/migrate-idle-sessions.py `
  --source-data "$env:LOCALAPPDATA/rpi-work/node" `
  --http-data "$env:USERPROFILE/.rpi-web" `
  --default-project 'D:/Projects/rpi-work' `
  --exclude-session '<ACTIVE_SESSION_ID>'
```

Replace the placeholder with your actual session ID. Default preflight temporarily locks or creates `.jsonl.lock` files. Review results before adding `--apply` to copy history, back up and replace target registrations. SHA-256 checks cover copies. Archive, pins, tags, titles, times, branches and unknown destination fields survive. Duplicate IDs fail.

Under the HTTP data directory, `migrations/<timestamp>/` holds registry, selected history, timing, merge and journal backups. `session-store-<timestamp>/` holds independent histories. `node-migrated-<timestamp>.json` lists paths, projects and loopback settings without credentials. Explicit projects keep the managed root unchanged.

Point `RPI_HTTP_CONFIG` in ignored `.env.local` at the absolute generated file before `task node`, or run `rpi-http --config <path>`. Preserve authentication variables and avoid starting a second node. Continue migrated sessions on HTTP. Source copies diverge independently. Review `preexistingUnresolvedHistories` separately.

Verify bytes, authenticated listing and bounded HTTP open/snapshot separately. Reading starts a managed host. Avoid prompt, resume and model changes. Roll back only offline with `target-sessions.json`, previous launch configuration and `target-projects.json` if required. Keep the new session store for later messages. Check incomplete journals before any retry.
