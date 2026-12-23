# Design of the GUI

How the GUI looks and behaves, and which component to use. The layout of the
application is in `docs/SPEC.md` (5.2). The values here are copies: where they
differ from the code, the code is right.

## Principles

- **The style of egui, as it is.** No theme or visuals of our own: the colours
  follow the light or dark mode of the system. Set a colour only to say
  something.
- **One component for one thing.** What looks the same is the same code. Look
  in the table below before drawing a table, a page or a question.
- **Draw the state, emit actions.** A component returns what the user did;
  its caller acts on it. None of them does I/O or calls the SDK.
- **Say why.** What is disabled or not obvious has a tooltip.

## Components

| To show | Use | In |
|---|---|---|
| Rows to select | `List` with a `Selection` | `list.rs` |
| Pages as small images | `Gallery` | `gallery.rs` |
| One page, to zoom and move | `Viewer` | `viewer.rs` |
| A question | `widgets::confirm` | `widgets.rs` |
| Which results, previous and next | `widgets::pager` | `widgets.rs` |
| A field that Enter submits | `widgets::entry` | `widgets.rs` |
| A row of the list at the left | `widgets::side_row` | `widgets.rs` |
| Entries about documents in a context menu | `menu::links`, `menu::open_folder`, `menu::delete` | `menu.rs` |
| A file dialog of the system | `Picker` | `picker.rs` |
| Images read in the background | `Thumbnails` | `thumbs.rs` |

To make something the target of a download, call `GuiApp::set_target`.

### List

Used by the queue, the documents of the library and the results of the
catalogue.

- Rows are 20 points high and striped. Fixed columns for what has a known
  size, `remainder()` for one column, clipped if it is text.
- A click selects a row, Shift up to there, Ctrl one more or less. Ctrl+A
  selects all, with the pointer over the list.
- A right click acts on the whole selection when the row is in it, and else
  selects the row alone.
- Rows are known by a key and not by their place if the list can change while
  it is shown.
- Checkboxes either select the row (`ticks: None`) or mean something else, as
  "to download" in the queue. The one of the header is for all rows.

### Gallery

Used by the queue, the documents, the search and the collections.

- An image fits in 130 × 180 points, with its name centred under it: `f3`, then
  the printed page if it is known, `f3 · p. 5`.
- `show_with` adds details under each image. They get a fixed room, so that the
  rows stay aligned.
- While an image is read the card shows "…", and "no image" if there is none.
- All of them share the cache of `GuiState::thumbnails`. Only the rows in sight
  are read.

### Viewer

The wheel zooms and dragging moves the page. On a trackpad two fingers move
it, and zoom with Ctrl. Pinching works where winit reports it, which is macOS
and not Linux. A double click shows the whole page. It is drawn on a dark grey
background (40), in both modes.

### Questions

- Ask before what does not come back or stops something. The question names
  what it is about and says what happens to it.
- Escape says no. Enter says yes, but not to delete: pass `deletes: true`.

### Context menus

In this order: what the item is for (Read, Skip), where it is (Open in the
library, Open the folder), Use as target, the entries of `menu::links`, then
after a separator what deletes. An entry for one item is absent when several
are selected. Give the number in the label when it acts on several.

## Colours

Constants of `panels.rs`, for a state and never for decoration:

| Colour | Value | Means |
|---|---|---|
| `GREEN` | `#3cb043` | done, complete, running |
| `YELLOW` | `#d9a400` | under way, incomplete, paused, warning, no result |
| `RED` | `#d33c3c` | failed, error, required and missing |
| `BLUE` | `#3a7bd5` | skipped: on disk already |

A state is always written too: the colour is never alone in telling it. Text
of less importance uses `RichText::weak`, not a grey of its own.

## Text

- `heading` for the title of a panel, `strong` for a label over a group and the
  headers of a table, the default for the rest.
- `gallery::SMALL` (11 points) for the details under an image or a title. The
  `small()` of egui is smaller: only for a remark under a field.
- Details on one line are separated by `"  ·  "`.
- Every text goes through `t!`, with its translation in all of `locales/`.
  Leave room: other languages are longer than English.
- A label that opens a window or a question ends with "…".
- Numbers, sizes, durations go through `gallica_core::format`.

## Symbols

Taken from the fonts of egui, which do not have them all: a missing one is an
empty square, and stops the tests. In use: `▶ ⏸ ■ ↻` for a run, `◀ ▶` for the
pages, `⬅` back, `➖ ➕` zoom, `✔ ✖ ●` states, `⏷` a menu, `🔍` search. A button
that is only a symbol needs a tooltip.

## Layout

- Panels at the sides and the bottom, resizable with a minimum size; the
  central panel takes the rest. The window is at least 800 × 520 points: check
  that a new panel leaves room at that size.
- Space of 4 points at the edges of a bar, 8 between groups.
- Forms are a `Grid` of two columns, label and field, with a spacing of 8 × 6.
  Fields are 160 points wide in the settings, 140 beside a button.
- Enter in a field does the same as the button beside it (`widgets::entry`).
- The lists at the left of the library are rows of a name, and under it weak
  details (`widgets::side_row`), with a context menu.
- While waiting, a spinner. When there is nothing, a weak line that says what
  to do.

## Check

- Test what can be clicked with `egui_kittest` (`library/tests.rs`), which also
  finds the widgets without a name for screen readers.
- Look at it, in the light mode too, and in a language with longer words.

## Not there yet

- The light mode was never looked at, `YELLOW` on white in particular.
