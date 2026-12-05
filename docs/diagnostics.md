# Diagnostics: logs and failure classes

Two things let a failure be understood after the toast faded: a log file, and a
machine-readable class on every command failure.

## The log

`src-tauri/src/logging.rs` installs the only `tracing` subscriber.

| | |
|---|---|
| Release | `~/Library/Logs/Stacks/stacks.log` |
| Debug | `~/Library/Logs/Stacks/stacks-dev.log` |
| Rotation | at 4 MB, keeps one previous file as `<name>.1` |
| Level | `STACKS_LOG` = `trace` / `debug` / `info` (default) / `warn` / `error` / `off` |

Anything that used to disappear into `let _ =` now goes through `degrade`:

- `degrade::best_effort(what, result)` — the failure loses state; logged at `warn`.
- `degrade::incidental(what, result)` — cosmetic (temp files, exiting children, a
  rollback); logged at `debug`.

The board's write lock logs its wait and hold time on **every** mutation, warning past
2 s. A mutation that stalls the app therefore says so by itself.

"Copy diagnostics" in the command palette copies the last 300 lines to the clipboard
(`diagnostics_tail`).

## Failure classes

Commands return `Result<T, AppError>` (`src-tauri/src/app_error.rs`):

```text
{ kind, message, retryable, reload }
```

`kind` is one of `conflict | blocked | transient | invalid | internal`, decided by
`failure::classify`, which reads the retirement prefixes (`retirement_blocked:<code>`,
`retirement_conflict`, `retirement_transient`) and the message shapes this crate writes.
The message is unchanged, so every surface that showed the text still shows the same
text.

The frontend normalises whatever a rejection carries through `appError.ts`:

```ts
errorMessage(error)     // the text, identical to before
appErrorInfo(error)     // { kind, message, retryable, reload }
errorNeedsReload(error) // re-read the card, then retry
errorIsRetryable(error) // retrying the same action can succeed
```

`KanbanCardDetail` uses `reload`: a failed workflow action that reports "the card
moved" re-reads the card instead of asking the operator to.

## Journal codes

A retirement writes its class into `operations.error_code`:

| code | meaning |
|---|---|
| `retirement_blocked:<blocker>` | the gate refused; the blocker names the repair |
| `retirement_blocked:workflow` | the card's own state disallows the action |
| `retirement_conflict` | stale revision; reload and retry |
| `retirement_transient` | timeout or spawn failure; retrying can succeed |
| `retirement_failed` | anything else |

`Operations` payloads carry `__schema`; a payload from a newer build is refused with an
instruction instead of being misread.
