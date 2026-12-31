## Onix Kanban

## Setup

The GUI is built with [iced](https://iced.rs), so only a Rust toolchain is needed; there
are no system libraries to install.

```bash
// build project.
$ cargo build --release

// run app.
$ ./target/release/onix-kanban
```

## Install

```bash
// build and install for the current user (binary, launcher and icon).
$ ./install.sh
```

## Todo

- [x] Scrolling lags, make it smooth
- [x] client-side decoration glitches and changes color. fix it.
