# The Host runs as a Login Item the user allows, and upgrades itself when no Terminal is Open

The Host process ships inside JAIT.app as its own signed binary, `jait-host`, and is registered as a per-user LaunchAgent through `SMAppService` (macOS 13+). It starts at login and launchd restarts it only after a crash. It is registered only after the user says yes to a one-time question in the Terminal panel, asked the first time a Terminal is needed. If the user says "Not now", or later turns the Login Item off, the app runs the Host itself only while the app is open and stops it on a Clean quit. An app Update doesn't upgrade a running Host. The Host upgrades itself as soon as no Terminal is Open, or when the user chooses to restart their Open Terminals. Decided in JRST-763, under the map JRST-757. The facts behind it are in JRST-759.

## Considered Options

- **A hand-written `~/Library/LaunchAgents` plist.** It works on older macOS, but it lives outside the bundle, survives the app being deleted, and doesn't get the Login Items approval flow. It's kept only as a fallback if `SMAppService` misbehaves.
- **Registering without asking.** macOS would show its own "Background item added" notice, but we don't start background work without telling the user first. Asking costs nothing.
- **Starting only when the app launches.** Rejected: the phone couldn't reach a Mac that rebooted overnight until someone opened the app. An idle Host runs no shells, no git and doesn't prevent sleep, so starting at login costs close to nothing.
- **A "quit the Host" button.** Rejected: the user-facing action is "Stop all Terminals", which leaves the process idle. The Host is the Mac in our language, and an idle process costs nothing and keeps the phone's way in. The process exits only on logout, when the Login Item is turned off, or when the app is removed.
- **A detached, app-started Host when the user declines.** Rejected: it would keep running after quit, the very thing the user declined.
- **Upgrading the Host as soon as the app updates.** Rejected: screens live only in Host memory (ADR 0007), so this would end every Open Terminal without warning. A no-loss `exec` handoff is possible later but not built now.
- **The same `JAIT` executable with a `--host` flag.** Simpler to bundle, but it shows up as a second "JAIT" process and links Iced for no reason.

## Consequences

- `scripts/build-release.sh` copies `jait-host` into `Contents/MacOS` and signs it, then signs the app. The updater's deep `codesign --verify` already covers nested code.
- The app speaks the Host's current protocol major version and the one before it. With a bigger gap in either direction, the Terminal panel shows only a "Terminals need a restart to update" screen that lists Busy Terminals.
- After a crash, Terminals that were Open show as Stopped with "Ended because the Terminal host stopped unexpectedly" and Restart. Three crashes within five minutes show one "Terminals keep failing" error, and the app stops reconnecting until the user clicks Retry.
- With the Host allowed to run in the background, quitting the app only detaches. When the user has declined, Terminals stop when the app quits, as they did before ADR 0007, and quitting asks about Busy Terminals again.
- Unbundled dev builds (`cargo run`) start their own Host from `target/` with their own data directory and socket, so they never attach to or upgrade the installed Host.
