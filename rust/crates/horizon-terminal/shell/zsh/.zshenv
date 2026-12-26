# Shell integration for zsh. The terminal starts zsh with ZDOTDIR pointing here, and the
# user's own (or nothing, for their home) in HORIZON_USER_ZDOTDIR, so these files are read in place of theirs and read
# theirs in turn, never written into anybody's dotfiles. This one is read by every zsh, first.

__horizon_zdotdir="$ZDOTDIR"
ZDOTDIR="${HORIZON_USER_ZDOTDIR:-$HOME}"
[[ -f "$ZDOTDIR/.zshenv" ]] && source "$ZDOTDIR/.zshenv"

# Their .zshenv may say ZDOTDIR is elsewhere, which is where the rest of theirs is
[[ "$ZDOTDIR" != "${HORIZON_USER_ZDOTDIR:-$HOME}" ]] && HORIZON_USER_ZDOTDIR="$ZDOTDIR"
ZDOTDIR="$__horizon_zdotdir"
