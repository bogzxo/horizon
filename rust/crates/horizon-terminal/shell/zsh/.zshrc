# Shell integration for zsh, see .zshenv. The user's own .zshrc, then the marks of integration.zsh. ZDOTDIR is
# theirs again after it, so a login shell's .zlogin is theirs, and a zsh started inside this one is plainly theirs.

ZDOTDIR="${HORIZON_USER_ZDOTDIR:-$HOME}"
[[ -f "$ZDOTDIR/.zshrc" ]] && source "$ZDOTDIR/.zshrc"

source "${__horizon_zdotdir:h}/integration.zsh"

if [[ -n "$HORIZON_USER_ZDOTDIR" ]]; then
    ZDOTDIR="$HORIZON_USER_ZDOTDIR"
else
    unset ZDOTDIR
fi
unset HORIZON_USER_ZDOTDIR __horizon_zdotdir
