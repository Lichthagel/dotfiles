if [ -n "${ZSH_VERSION:-}" ]; then
    eval "$(zoxide init zsh)"
else
    eval "$(zoxide init bash)"
fi

__dotfiles_zoxide_jump() {
    local base="$1" candidate matches
    shift

    # Use ranked results so this also works without query --base-dir.
    matches=$(zoxide query --list --exclude "$PWD" -- "$@") || return
    while IFS= read -r candidate; do
        case "$candidate" in
            "${base%/}/"?*) builtin cd -- "$candidate"; return ;;
        esac
    done <<< "$matches"

    printf 'zoxide: no match inside %s\n' "$base" >&2
    return 1
}

zh() {
    __dotfiles_zoxide_jump "$PWD" "$@"
}

zr() {
    local root
    root=$(git rev-parse --show-toplevel) || return
    __dotfiles_zoxide_jump "$root" "$@"
}
