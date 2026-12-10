# A phone issue is a document, with its fields in a bar

> ADR numbers follow the desktop repo (mtasks-rusty), which keeps a copy of this record.

On the phone, an issue reads like a note. The title and the rendered Markdown body fill the screen. The fields sit out of the way in a one-line **Fields bar** at the bottom, and comments live on their own page. The point is to keep it minimal: you open an issue to read it, and editing is a step you choose. Decided in JRAN-16, under the map JRAN-1 (Map: Android app). The prototype (variant C) is attached to that ticket.

- **Reading**: the top bar shows ←, the issue key, then Lane and project as a subtitle, 💬 with the comment count, and ⋮. Below the body come the Attachments strip and one line with the latest Activity event, which opens the Activity page.
- **Fields**: the Fields bar summarises Lane, priority, assignee, the label count and the due date. Tapping it opens a sheet of tiles for all seven fields (Lane, priority, assignee, labels, estimate, due date, project). Each tile opens a picker sheet, and labels pick several at once. Every change writes locally and queues for sync, like any edit.
- **Title**: tap it to edit in place. The keyboard's Done saves it.
- **Body**: ✎ (a floating button) switches the body to raw Markdown, edited in place. 👁 previews it, and Done or Back saves it. There's no discard prompt.
- **While typing**, the Fields bar and the tab strip hide. A formatting row sits above the keyboard: bold, italic, code, bullet, checkbox and heading, then @ and #, then 📷 for an Inline image and 📎 for an Attachment (in the description only), then 👁 and ⌄ to hide the keyboard. Typing @ suggests members and # suggests issues, in a list above the row.
- **References**: tapping an issue key opens that issue in a new Tab (ADR 0016). Long-pressing an issue key or an @mention shows a **Reference preview**, a floating card by the finger, in place of desktop's Hover card. For an issue it offers Open here and Open in new Tab.
- **Activity**: 💬 pushes an Activity page onto the Tab's back stack. It shows the timeline (filter: All, Comments, Changes), with the comment composer pinned to the bottom. Comments are Markdown with the same formatting row. Pending changes show a ⏳ badge.
- **Files**: ＋ on the Attachments strip offers the camera, the photo picker and the document picker. 📷 in the formatting row puts an Inline image at the cursor, from the camera or the photo picker. Pasting an image into the text does the same. A Pending upload shows where it will land, and a failed one asks for a tap to retry.
- **Share into JAIT**: the app is a share target for images. The choices are: attach to the active Tab's issue, start a comment on it with the image inline, pick another issue through Jump, or start a new issue.
- **⋮** holds Copy link, Open in new Tab, Sub-issues & Hierarchy, Dependency map (both designed in JRAN-17) and Delete.

## Considered Options

- **Scroll page**: field chips under the title, then the body, Attachments and the whole Activity on one page, with a pinned comment box. A separate full-screen editor with Raw | Preview. Rejected: the page is busy and every screen carries the fields and the comment box.
- **Tabbed**: a Details | Activity | Files tab row, one field per labelled row, and the body edited in place. A tap on a reference always previews first. Rejected: more chrome than an issue needs, and reading starts below a list of fields.
- **Tapping a reference previews first.** Rejected: a tap opens the issue (in a new Tab, as ADR 0016 has links do), and the preview is for long-press.

## Consequences

- Desktop's Hover card becomes the Reference preview. Rust needs to answer quick lookups of issue and member summaries for it, plus suggestion queries for @ and #.
- Kotlin renders Markdown and owns editor state (raw vs preview, cursor, drafts) as UI state, per ADR 0013. Rust supplies the issue, its Activity with Pending changes, and Pending upload states.
- The share target needs an Android intent filter for images. Shared and pasted images go through the same Pending upload queue as desktop uploads.
- Back saves the description with no prompt, so an accidental edit is undone by editing again, not by a discard dialog.
