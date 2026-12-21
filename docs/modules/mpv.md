# mpv

Select `mpv` or run `dotfiles --modules mpv --yes` to install the media player
and apply the embedded [mpv-config](https://forge.licht.moe/Licht/mpv-config)
snapshot at commit `4f047ff45400d1d1be3d49345e9cce5aac16d23e`, with
shader presets adapted for both Linux and Windows.

- Linux: `$XDG_CONFIG_HOME/mpv`, falling back to `~/.config/mpv`.
- Windows: `%APPDATA%\mpv`, falling back to `~\AppData\Roaming\mpv`.

The built-in context menu and blurred border background require mpv 0.41 or
newer. Ubuntu 26.04 LTS and 26.10 meet this requirement; the standard packages
in Ubuntu 24.04 LTS and Debian 13 stable are older.

The module manages `mpv.conf`, `input.conf`, `menu.conf`, `script-opts/`, and
the first-party `scripts/uosc-availability.lua` helper. Changed managed files
are backed up. `local.conf` is seeded from the upstream example only if absent;
use it for machine-specific settings such as the screenshot directory.

Third-party scripts, shaders, and fonts are optional separate downloads. To
install them, run `install.py` from a separate checkout of the upstream
repository with `--config-dir` pointing at the installed mpv directory. Leave
off `--force` to preserve the installed configuration. Some bindings and shader
presets require these downloads. Upstream installs uosc disabled by default.
