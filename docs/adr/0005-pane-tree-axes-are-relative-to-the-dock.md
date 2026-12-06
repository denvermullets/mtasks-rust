---
status: accepted
---

# Pane splits are stored "along" or "across" the Dock, not as columns or rows

A Tab's Panes form a hand-rolled n-ary split tree (up to 4 Panes), and each split's axis is stored relative to the Dock: **along** lays its children side by side down the panel's long edge, **across** stacks them against it. On a bottom Dock, along is left-to-right; on a left or right Dock, it is top-to-bottom. We did this because the arrangement belongs to the Tab while the Dock is device-wide: with literal axes, three columns built on a bottom Dock become three slivers the moment the panel is docked to a side, in every Tab at once. Relative axes let one stored arrangement fit whichever Dock is in use, and they generalise the old rule that a right Dock forces one column.

## Considered Options

- **Literal axes (columns / rows).** What you build is what you see on every Dock, but changing the Dock wrecks every Tab's arrangement, and nothing stops a narrow side panel from holding four columns.
- **Literal axes, flattened to one stack on a side Dock** (the old rule, generalised). Keeps bottom layouts intact, but throws away the user's side-Dock arrangement and can't express a two-by-two on a side Dock.
- **Iced's `pane_grid`.** Rejected separately (JRST-570): chip drags from the strip can't drive it, its state doesn't serialise, and its Pane ids are opaque.

## Consequences

- A drop on a Pane's right edge while docked left is stored as an across split. Code that turns screen directions into tree edits must go through the Dock.
- A right-docked Grid, shown as one column of four before this, shows as two-by-two turned sideways after conversion.
- A split never directly contains a split on the same axis; nested same-axis splits merge, so three Panes side by side are one row of three with weights.
- A Tab's Claude panel isn't part of the Pane tree: it holds no Pane, doesn't count toward the four-Pane limit and has no axis. Its open state, mode and width are stored beside the tree. Trees stored with Claude panes are read by removing those Panes like closed ones and opening the panel (JRST-747).
