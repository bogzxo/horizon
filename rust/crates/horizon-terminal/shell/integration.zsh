# Shell integration for zsh, read by zsh/.zshrc after the user's own (see zsh/.zshenv for how). It says where the
# prompt starts and ends, where a command's output starts and how the command ended (FinalTerm's OSC 133, A B C D) and
# which folder the shell is in (OSC 7), the same as integration.bash.

if [[ -z "$__horizon_integrated" ]]; then
    __horizon_integrated=1
    __horizon_ran=

    # First of the precmd functions, before any of theirs changes $?
    __horizon_status() {
        local code=$?
        [[ -n "$__horizon_ran" ]] && printf '\e]133;D;%s\a' "$code"
        __horizon_ran=
    }

    # Last of them, after a theme has made its prompt: the folder, and the marks round the prompt, put back on every
    # time as a theme may make PS1 anew
    __horizon_prompt() {
        printf '\e]7;file://%s%s\a' "${HOST:-localhost}" "${PWD//\%/%25}"
        [[ "$PS1" == *$'\e]133;A'* ]] || PS1="%{"$'\e]133;A\a'"%}$PS1"
        [[ "$PS1" == *$'\e]133;B'* ]] || PS1="$PS1%{"$'\e]133;B\a'"%}"
    }

    __horizon_preexec() {
        __horizon_ran=1
        printf '\e]133;C\a'
    }

    autoload -Uz add-zsh-hook
    precmd_functions=(__horizon_status ${precmd_functions[@]})
    add-zsh-hook precmd __horizon_prompt
    add-zsh-hook preexec __horizon_preexec
fi

# What commands the shell has (every program on its PATH, its builtins, functions and aliases), written in the
# background so the prompt isn't kept waiting, for the terminal to colour the first word of a line green or red
if [[ -n "$HORIZON_COMMANDS_FILE" ]]; then
    # Into a file of its own and then moved over, so the terminal never reads it half written
    { mkdir -p "${HORIZON_COMMANDS_FILE:h}" 2>/dev/null; print -rl -- ${(k)commands} ${(k)builtins} ${(k)functions} ${(k)aliases} | sort -u > "$HORIZON_COMMANDS_FILE.$$" 2>/dev/null && mv -f "$HORIZON_COMMANDS_FILE.$$" "$HORIZON_COMMANDS_FILE" } &!
fi
