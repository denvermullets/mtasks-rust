# A phone Terminal types through a Compose line over one Key row

> ADR numbers follow the desktop repo (mtasks-rusty), which keeps a copy of this record.

ADR 0016 opens a Terminal full-width under a thin bar. This record settles the rest of that screen: how it draws, how the phone types into it, and how it shows the Input holder, Host trouble and Needs you. Decided in JRAN-134, under the map JRAN-1 (Map: Android app), from a prototype with three variants (`prototypes/jran-134-terminal-prototype.html`, attached to JRAN-134). Variant B won.

Most phone visits are to answer an agent: read a prompt, pick an option, send a sentence. So the screen is built for that first, and raw keystrokes are one tap away for vim and the shell.

- **Compose line (default).** A text field under the Key row takes typing through the normal IME, so autocorrect, swipe typing and voice input all work. ⏎ sends the text as one paste followed by Enter. ⌨ switches the Terminal to **raw keys**: keystrokes go straight to the Terminal, using an IME with no autocorrect or composing (visible-password style). The phone remembers raw or compose **per Terminal** (phone-local). A new Terminal starts in compose.
- **Key row.** One row of extra keys above the Compose line, with two pages you swipe between. Page 1 is for agents: Esc, ⇧Tab, ^C, ↑, ↓, /, @. Page 2 is for the shell: Tab, Ctrl, Alt, ←, →, |, ~, PgUp. Ctrl and Alt latch for one key on a tap and lock on a second tap.
- **Needs you.** While the Terminal Needs you, page 1 becomes answer keys (1, 2, 3) plus Esc, ↑ and ↓. In the Terminals list, the row is tinted and badged, and the strip's Terminals chip counts these rows. Opening the Terminal focuses it, which clears Needs you (ADR 0011).
- **Who's typing.** The thin bar carries an Input holder chip (This phone / On Mac / Nobody). A strip above the Key row spells it out: "The Mac is typing here · you see its 132-col screen", or "You're typing · the Mac shows your 50-col screen". There's no take-over button: typing or sending a compose line takes input and resizes the PTY to the phone (ADR 0011). Tapping the chip explains this.
- **Another device's size.** While another client holds input, the phone draws that client's grid **1:1, at the phone's font, and pans sideways**, with a "Mac size N cols · ↔ pan" marker. It never scales the grid down to fit and never reflows it.
- **Font and rotation.** Font size is **one app-wide setting** under Settings › Terminal, and pinching on any Terminal changes that same setting. The Terminal screen rotates freely: about 50 columns in portrait and 100 in landscape at 12 px. While the phone holds input, a rotation or font change is a resize like any other client's.
- **Host trouble.** A banner under the thin bar names the state: Reconnecting… (showing the last screen), the Mac is asleep, or it can't be reached (with Retry and a pointer to Tailscale). The last screen stays visible, greyed out. The Key row and Compose line can't send, and text already typed in the Compose line stays there.
- **Exited.** When the program exits, the Terminal is Stopped and a banner offers **Start again** (attaching starts a Stopped Terminal, ADR 0011).
- **Links.** Tapping a link opens a sheet with Open in browser and Copy link.

## Considered Options

- **Termux rows (variant A):** two fixed rows of extra keys and raw keystrokes only, with the keyboard up as soon as the Terminal opens. Another device's grid is scaled to fit and pinch-zoomed. Rejected: raw input fights autocorrect and voice, which is most of what a phone types into an agent. At 132 columns, the scaled grid is unreadable.
- **Gestures (variant C):** no Key row. Swipes send arrows, two fingers scroll, volume-down is Ctrl, and a floating pad holds the rest. The Input holder is a coloured ring around the screen. Rejected: gestures can't be discovered, they clash with scrolling and selection, and a ring is easy to miss.
- **Scale another device's grid to fit.** Rejected for the same reason as variant A.

## Consequences

- **Android**: the Compose line, Key row, Input holder strip and banners are Compose UI. Raw-or-compose per Terminal and the font size are phone-local settings (Settings › Terminal, alongside ADR 0022's entries).
- **`jait-term-ffi`** gives Kotlin each Terminal's grid at the Input holder's size (not the phone's), along with the holder and its size. It also takes the phone's reported size, so Kotlin can tell whether to pan. A compose send is one paste plus Enter, so it takes input the same way a key does.
- **Host protocol and Rails**: nothing new. The `input_holder`, `need`, sizes and Stopped state are all already in the roster and stream (ADRs 0009, 0011 and 0023).
- **Answer keys** only send the digits. They assume the agent's prompt numbers its options, as Claude Code does. If another agent's prompts differ, revisit.
- **Not prototyped; left to implementation**: selection and copy (Android's standard long-press selection handles, plus Copy screen text from ⋮), and how far scrollback scrolls on the phone (it's the phone's own emulator, ADR 0009). Hardware-keyboard shortcuts stay later polish.
