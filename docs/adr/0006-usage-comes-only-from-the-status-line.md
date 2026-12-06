---
status: accepted
---

# Usage comes only from Claude Code's status line, never from its OAuth login

The bottom bar's Usage reads `rate_limits` from Claude Code's documented status-line JSON. A small shell script, installed only when the user clicks "Set up Usage", sits in the global `statusLine` setting. It saves `rate_limits` to a file in the app's data folder when they change and passes the JSON on to any status-line command the user already had. The app never reads, uses or refreshes Claude Code's OAuth token and never drives Claude itself (no `claude -p`). We did this because the only source with more numbers, the undocumented `GET api.anthropic.com/api/oauth/usage` endpoint behind `/usage`, needs that token, and Anthropic's terms bar third parties from collecting or intermediating Claude.ai credentials. We won't expose users to that risk even as an opt-in. The status line involves no credential and is the use that feature exists for.

## Considered Options

- **OAuth endpoint, as the main source or as an opt-in.** It has per-model weekly limits and extra-usage spend, and works before any session has run. Rejected outright because of the terms, and also because the API is undocumented and already churning.
- **The app binary as the status-line command** (`jait --usage-tee`). Real JSON parsing and no extra file, but it breaks when the app is moved or renamed, differs between dev and release builds, and costs more to launch several times a second than a shell one-liner.
- **Hooks, OpenTelemetry, transcript sums, rate-limit headers.** None carry plan-window percentages without proxying Claude Code's traffic.

## Consequences

- Usage shows only the 5h and weekly windows. Per-model weekly limits and extra-usage spend are not shown; adding them means revisiting this ADR, and only if Anthropic documents a safe source.
- The app edits the user's global `~/.claude/settings.json`, so only on request. It backs the file up first, and "Remove" restores the previous `statusLine` exactly.
- Usage is blank until some Claude session has had a reply after setup; the bar shows last-known numbers after that, and a window past its `resets_at` shows as reset.
