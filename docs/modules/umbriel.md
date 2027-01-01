# Umbriel and Noctalia

Select `--modules ghostty,umbriel` on Linux. Umbriel requires the
[`ghostty`](ghostty.md) module to be explicitly selected. On systems with
Pacman, the module can install the `umbriel` and `noctalia` packages. On other
distributions, install the two applications separately. Umbriel starts Noctalia
when the session starts.

The module manages `umbriel/config.toml` under `$XDG_CONFIG_HOME` (default
`~/.config`). Noctalia manages its own shell settings.

Umbriel loads the device-local `outputs.toml` and the Noctalia-generated
`noctalia.toml` when present. The terminal shortcut uses Ghostty, and the cursor
setting uses the Capitaine cursor theme.
