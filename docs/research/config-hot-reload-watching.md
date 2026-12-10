# Watching config files for hot reload without idle wakeups (macOS)

Ticket: JRST-883 (issue 19364), map JRST-881. Scope: how to detect edits to a config dir (layouts, themes, keymaps, fonts) made by hand, by an agent, or by `git pull` in a dotfiles repo that may symlink the dir or single files, with zero idle wakeups.

Note: `Cargo.toml` pins **iced 0.14**, not 0.13 as the ticket says. Nothing below depends on the difference.

## Recommendation

Use the **`notify` crate (v9, default `macos_fsevent` backend)** and feed it into one `Subscription::run` stream, shaped like `src/claude/watcher/runner.rs`.

1. Watch **directories, never single files**. Watch the canonicalized config dir (non-recursive, or recursive if layouts/fonts live in subdirs). Filter events by path in our code.
2. For every config file that is itself a symlink, also watch the **canonical parent of its target**. A dotfiles repo checkout is then covered.
3. On any event, arm one trailing settle timer (about 150-300 ms, re-armed by each new event, with a hard max wait of about 1 s). When it fires, re-read what changed (stat + content hash), re-resolve symlinks, adjust the watch set, and emit one `ConfigChanged` message.
4. Add a cheap `stat` rescan on `WindowFocused` as a safety net (one syscall per file, no timer). It is not the primary mechanism.
5. Do **not** use kqueue and do **not** use `PollWatcher`.

Idle cost: nothing runs. The FSEvents thread is blocked in `CFRunLoop`, and our task is parked on a channel `recv`. The only timer is the settle timer, and it exists only between the first event of a burst and the emit.

## Options compared

| Option | Idle wakeups | Symlinks | Atomic save | Verdict |
|---|---|---|---|---|
| `notify` + FSEvents (default on macOS) | None. Dedicated thread parked in `CFRunLoop` (see below). | Watch is keyed on the canonical path; events are reported under the path the caller registered. Targets outside the watched tree need their own watch. | The watch survives rename and delete, and a new item at the original path can be reported (notify docs, "Known problems"). | Recommended. |
| `notify` + kqueue (`macos_kqueue` feature) | None, but one fd per watched file/dir. | Follows by fd, so it tracks the inode. | Rename and delete **end the watch**; it must be re-armed after every save (notify docs). | Rejected: fd cost and the re-arm race. |
| Re-read on window focus only | None. | Works trivially (`stat` follows links). | Works. | Not enough alone. Misses edits made while the window is focused (an agent editing in a terminal pane inside the app, which is the main case). Keep as a safety net only. |
| `PollWatcher` / our own timer | A wakeup every interval forever. Default `poll_interval` is 30 s (notify `config.rs`). | Works. | Works. | Rejected: it violates the zero-idle rule. |

## Evidence by topic

### FSEvents and idle behaviour

- Apple's programming guide: you create a stream, schedule it on a run loop with `FSEventStreamScheduleWithRunLoop`, and "the API posts events by calling the callback function". Delivery is callback-based, so it is push, not poll. The guide does not say outright that nothing wakes while idle; that follows from the callback model.
- notify's `fsevent.rs` runs each stream on a dedicated thread named `"notify-rs fsevents loop"` that schedules the stream on its own `CFRunLoop` and loops on `run_in_mode` until a stop flag is set. `stop()` sets the flag, calls `runloop.stop()` and `wake_up()`, then joins. `Drop` calls `stop()`.
- Stream flags are `FileEvents | NoDefer | WatchRoot`. `FileEvents` gives per-file events; the header warns it "will generate significantly more events than without it", which matters only for a busy tree, not a config dir. `WatchRoot` delivers a `RootChanged` event if the watched dir is moved or deleted.
- `latency` (FSEvents.h): "The number of seconds the service should wait after hearing about an event from the kernel before passing it along. Specifying a larger value may result in more effective temporal coalescing, resulting in fewer callbacks." With `NoDefer`, "if more than latency seconds have elapsed since the last event, your app will receive the event immediately", and later events in the burst are coalesced. notify's default `fsevent_latency` is `Duration::ZERO` (`config.rs`), so no coalescing happens in the kernel by default. Setting about 100-200 ms is free and cuts callback count; it is not a replacement for our own settle timer.
- notify limits FSEvents roots to `floor(soft RLIMIT_NOFILE / 12)` per process (21 at a soft limit of 256). A few config roots are far below that. Watch dirs, not every file, so we never approach it.

### Symlinks

- Apple's guide does not document symlink handling for watched paths. The only statement is about `lstat`: "changes to the underlying file will not result in a change notification for the directory containing the symbolic link to that file". In other words, **watching the dir that holds a symlink does not tell you the symlink's target changed.** The FSEvents.h header says nothing about symlinks in `pathsToWatch` either (it only defines `ItemIsSymlink`, set when `FileEvents` is on).
- notify (`fsevent.rs`) calls `path.canonicalize()` in `watch_entry`, builds the FSEvents path from the canonical path, and stores the caller's path as `reported_path`. Events are reported back under the registered path. One of notify's own tests creates a symlink alias and expects events under the alias.
- Consequences for us:
  - A config dir that is a symlink (`~/.config/jait -> ~/dotfiles/jait`): watching it works, because notify watches the resolved dir.
  - A config file that is a symlink into a dotfiles repo: the **target's** directory must be watched too. `git pull` rewrites the target, and no event fires in the config dir. Resolve each file's target with `canonicalize` on every reload and keep a `BTreeMap<watched_dir, refcount>`; add or remove watches when the set changes.
  - A symlink being repointed (`ln -sfn`) fires in the dir that holds the link, so the settle-timer re-resolve step picks up the new target.
  - `RootChanged` / a failed `canonicalize` means a watched dir vanished (for example, the dotfiles repo was moved). Treat it as "rescan everything and re-watch what exists". notify returns `PathNotFound` when asked to watch a missing path, so re-watch must tolerate that and retry on the next event or focus.
- Unverified: the exact behaviour when a *file* in the config dir is a symlink to a path that changes via rename in another dir. The design above covers it by watching the target's parent, but build a throwaway test (symlinked file, `git checkout` in the target repo) before committing to it.

### Atomic-save editors (write temp, rename over)

- notify docs ("Known problems"): editors either truncate in place or create a new file and replace the old one. With inotify the watch follows the inode and can go stale; with kqueue rename and delete end the watch; **with FSEvents the watch survives and events for a new item at the original path are possible.** Its general advice is to watch the parent directory and filter by path, which is what the recommendation does.
- FSEvents does not pair renames: notify emits `Modify(Name(Any))` for `ITEM_RENAMED` (comment in `fsevent.rs`: "FSEvents does not pair the old and new paths"). So we must not interpret event kinds. Treat **any** event on a config path as "re-stat and re-hash this path". A temp file such as `.theme.toml.swp` or `theme.toml~` produces events for a name we ignore (filter by extension or ignore-list); the rename onto the real name produces an event on the real name.
- Reading on event, then comparing a content hash with the last applied version, makes the pipeline idempotent: a `touch`, a duplicate event, or a rewrite with identical bytes causes no reload and no UI wakeup. The repo already has `sha2`/`md-5` in `Cargo.toml`.

### Debouncing bursts (git checkout, pull, agent writing many files)

- `notify-debouncer-full` 0.8.0 (depends on notify 9) merges rename chains using file ids and deduplicates per path. Its source shows the good property: when idle its thread blocks on a `Condvar` (`while lock.is_idle() ... changed.wait(lock)`); once busy it sleeps in ticks of timeout/4 (125 ms for the 500 ms default) until the queue drains. So it also has zero idle cost.
- Why we still prefer our own settle timer: the debouncer adds a thread plus a file-id cache over the whole watched tree, and its output is per-path events that we would then re-collapse into one "reload" anyway. We need only "something under these paths changed, wait until it stops, then rescan". That is a few lines on the stream task (below) and keeps the "watchers own their clocks" rule. If we later need rename tracking, the debouncer is a drop-in.
- Settle policy: trailing debounce of 150-300 ms, reset by each event, capped by a max wait of about 1 s so a long checkout still applies promptly. Apply the whole batch atomically (parse all changed files, then swap in the new config only if every file parsed; keep the last good config and surface the error otherwise). That avoids a half-checked-out theme or keymap being applied.

## How it feeds an Iced Subscription

Existing pattern to copy: `src/claude/watcher/runner.rs` wraps its work in `iced::stream::channel(16, ...)`, started with `Subscription::run(crate::claude::watcher::stream)` in `App::subscription` (`src/app.rs`, near line 4929). `src/wake.rs` shows the other pattern: a callback pushes into an `UnboundedSender` and the subscription drains the receiver. `Subscription::run` takes a plain `fn() -> impl Stream` and identifies the subscription by that fn pointer (iced_futures 0.14 `subscription.rs`), so it starts once and keeps running; use `run_with(data, builder)` if the watched root set should restart the stream.

Sketch:

```rust
pub fn changes() -> impl Stream<Item = ConfigChanged> {
    iced::stream::channel(8, |mut out| async move {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<notify::Result<notify::Event>>();
        let mut w = notify::recommended_watcher(move |ev| { let _ = tx.unbounded_send(ev); })
            .expect("fsevents");
        let mut set = rewatch(&mut w, &config_dir());      // canonical dir + symlink targets' parents
        loop {
            // Idle: parked here, no timer armed.
            let Some(first) = rx.next().await else { return };
            if !relevant(&first, &set) { continue }
            // Burst: trailing settle timer, with a max wait. The only timer in the design.
            let deadline = Instant::now() + MAX_WAIT;
            loop {
                let wait = SETTLE.min(deadline.saturating_duration_since(Instant::now()));
                match tokio::time::timeout(wait, rx.next()).await {
                    Ok(Some(_)) => continue,   // more events: restart settle
                    Ok(None) => return,
                    Err(_) => break,           // quiet
                }
            }
            // stat + hash off the async worker; re-resolve symlinks; fix the watch set.
            let changed = tokio::task::spawn_blocking(|| scan_and_diff()).await.unwrap();
            set = rewatch(&mut w, &config_dir());
            if !changed.is_empty() { let _ = out.send(ConfigChanged(changed)).await; }
        }
    })
}
```

Notes:
- The notify callback runs on the FSEvents thread; it only does an `unbounded_send` (as `wake.rs` does), so no locking or parsing happens there.
- Nothing is sent to the UI unless a hash actually changed, so the app does not wake for no-op events.
- `Subscription::run` keeps the watcher alive for the app's lifetime. Dropping the stream drops the `RecommendedWatcher`, which stops and joins the FSEvents thread.
- Window focus: `iced::Event::Window(Focused)` already maps to `Message::WindowFocused` (`src/app.rs`, near line 4891). On it, send a "rescan" command to the stream (the `Output::Ready(CommandSender)` handshake in `runner.rs`) rather than scanning in `update`.
- Writes: this design writes nothing to disk. The hash cache is in memory; on startup, load and hash once.

## Dependency cost

`notify` is **not** in `Cargo.lock` today (no `notify`, `fsevent-sys` or `kqueue` entries). Adding it brings in notify 9 plus the macOS FSEvents binding crates; that is a build-time cost only. Because it is a macOS-only app, `default-features = false, features = ["macos_fsevent"]` keeps the footprint minimal.

## Open items to verify with a prototype

1. Symlinked file whose target is rewritten by `git checkout`/`git pull` (target repo on the same volume): confirm the target-parent watch fires, and that no extra events arrive in the config dir.
2. Atomic save from the editors we care about (Vim default, VS Code, Zed): confirm one settled reload each and no reload from swap/backup files.
3. Repointing a symlinked dir (`ln -sfn`) while running: confirm `RootChanged` or a parent event arrives and that re-watch recovers.
4. Measure idle wakeups with `sudo powermetrics --samplers tasks` or Instruments (System Trace) for a minute at idle to confirm zero.

## Sources

- notify 9.0.0 docs, "Known problems" and macOS/FSEvents sections: https://docs.rs/notify/latest/notify/
- notify `fsevent.rs` (flags, canonicalize, reported_path, thread model, rename kinds): https://github.com/notify-rs/notify/blob/main/notify/src/fsevent.rs
- notify `config.rs` (`fsevent_latency` default `Duration::ZERO`, `poll_interval` 30 s, `follow_symlinks`): https://github.com/notify-rs/notify/blob/main/notify/src/config.rs
- notify-debouncer-full 0.8.0 docs and source (Condvar idle wait, tick = timeout/4, per-path queues): https://docs.rs/notify-debouncer-full/latest/notify_debouncer_full/ and https://github.com/notify-rs/notify/blob/main/notify-debouncer-full/src/lib.rs
- Apple, File System Events Programming Guide (run-loop scheduling, `WatchRoot`/`RootChanged`, `lstat` remark): https://developer.apple.com/library/archive/documentation/Darwin/Conceptual/FSEvents_ProgGuide/UsingtheFSEventsFramework/UsingtheFSEventsFramework.html
- Apple `FSEvents.h` (latency, `NoDefer`, `FileEvents`, `WatchRoot`, `ItemIsSymlink`), read via the MacOSX10.15 SDK header mirror at github.com/phracker/MacOSX-SDKs
- iced_futures 0.14.2 `subscription.rs` (`Subscription::run`, `run_with`), local registry copy
- Our code: `src/claude/watcher/runner.rs`, `src/claude/watcher/cadence.rs`, `src/wake.rs`, `src/app.rs` (`subscription`, `WindowFocused`), `Cargo.toml`
