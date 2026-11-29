## Onix

Kanban boards and notes for your projects, in the terminal.

## Setup

```bash
// build project.
$ cargo build --release

// run app.
$ ./target/release/onix
```

## Install

```bash
// build and install for the current user (binary, launcher and icon).
$ ./install.sh
```

## Keys

Everywhere:

- `Tab` switches between Projects and Notes
- `q` quits (`Ctrl+C` or `Ctrl+Q` while typing)
- `Esc` goes back, or closes a dialog

On the projects, kanban and notes screens:

- arrow keys (or `h` `j` `k` `l`) select an entry, `Enter` opens it
- `/` opens the actions menu
- `f` searches
- `c` creates an entry (on the kanban board, in the selected column)
- `e` edits the selected entry
- `Delete` deletes the selected entry, after asking

On the kanban board, `Shift`+arrow keys move the selected ticket.

On a note, `y` copies it to the clipboard, `f` finds text in it, and `n` / `N` go to the next
and previous match.

In the editors, `Ctrl+S` saves and `Tab` moves to the details. Notes are also saved every few
seconds, and when you leave them.

Deleted projects, tickets and notes can be restored with `r` from their lists in the actions
menu, or deleted permanently with `Delete`.
