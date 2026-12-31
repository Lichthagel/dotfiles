for brew_prefix in /home/linuxbrew/.linuxbrew /home/linuxbrew/.linuxbrew/bin; do
    [[ -x "$brew_prefix/bin/brew" ]] && export PATH="$brew_prefix/bin:$brew_prefix/sbin:$PATH"
done

if (( $+commands[brew] )); then
    eval "$(brew shellenv)"
    if [[ -n "$HOMEBREW_PREFIX" && -d "$HOMEBREW_PREFIX/share/zsh/site-functions" ]] &&
        (( ! ${fpath[(Ie)$HOMEBREW_PREFIX/share/zsh/site-functions]} )); then
        fpath=("$HOMEBREW_PREFIX/share/zsh/site-functions" "${fpath[@]}")
    fi
fi
