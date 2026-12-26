# Shell integration for bash, given to the shell by the terminal with --init-file as it starts and never written into
# anybody's profile. The login files and .bashrc are read first as a login shell would, then it says where the prompt
# starts and ends, where a command's output starts and how the command ended (FinalTerm's OSC 133, A B C D) and which
# folder the shell is in (OSC 7).

[ -f /etc/profile ] && . /etc/profile
if [ -f ~/.bash_profile ]; then . ~/.bash_profile
elif [ -f ~/.bash_login ]; then . ~/.bash_login
elif [ -f ~/.profile ]; then . ~/.profile
elif [ -f ~/.bashrc ]; then . ~/.bashrc
fi

if [ -z "$__horizon_integrated" ]; then
    __horizon_integrated=1
    __horizon_ran=

    # How the command ended, taken before anything else in PROMPT_COMMAND runs, and still there for what comes after it
    __horizon_status() {
        __horizon_code=$?
        return $__horizon_code
    }

    __horizon_prompt() {
        if [ -n "$__horizon_ran" ]; then printf '\e]133;D;%s\a' "$__horizon_code"; fi
        __horizon_ran=

        # Git Bash calls C:\work /c/work, which nothing else on Windows understands. Its other folders are its own
        local folder="$PWD"
        if [ -n "$MSYSTEM" ]; then
            case "$PWD" in
                /[a-zA-Z]) folder="/${PWD:1:1}:/" ;;
                /[a-zA-Z]/*) folder="/${PWD:1:1}:${PWD:2}" ;;
                *) folder="/$(pwd -W 2>/dev/null)" ;;
            esac
        fi
        printf '\e]7;file://%s%s\a' "${HOSTNAME:-localhost}" "${folder//%/%25}"

        # The marks round the prompt (A and B) are in it, so a prompt drawn again without PROMPT_COMMAND (Ctrl+L) has
        # them as well, put back on every time as a theme may make PS1 anew
        case "$PS1" in *'\e]133;A'*) ;; *) PS1='\[\e]133;A\a\]'"$PS1" ;; esac
        case "$PS1" in *'\e]133;B'*) ;; *) PS1="$PS1"'\[\e]133;B\a\]' ;; esac
        __horizon_at_prompt=1
    }

    # The status first and the prompt's mark last, round whatever else is in PROMPT_COMMAND (a newer distribution's
    # systemd hook, a theme). It is an array since bash 5.1, a line before (a Mac's bash is 3.2)
    if [ "${BASH_VERSINFO[0]}" -gt 5 ] || { [ "${BASH_VERSINFO[0]}" -eq 5 ] && [ "${BASH_VERSINFO[1]}" -ge 1 ]; }; then
        PROMPT_COMMAND=(__horizon_status "${PROMPT_COMMAND[@]}" __horizon_prompt)
    else
        PROMPT_COMMAND="__horizon_status${PROMPT_COMMAND:+;$PROMPT_COMMAND};__horizon_prompt"
    fi

    # Where the output starts. bash 4.4 writes PS0 between reading a command and running it, and the part of no length
    # after the mark notes that something ran. An older one has only the DEBUG trap for it, which stays theirs if
    # somebody has set one
    if [ "${BASH_VERSINFO[0]}" -gt 4 ] || { [ "${BASH_VERSINFO[0]}" -eq 4 ] && [ "${BASH_VERSINFO[1]}" -ge 4 ]; }; then
        __horizon_nothing=x
        PS0="$PS0"'\e]133;C\a${__horizon_nothing:$((__horizon_ran=1)):0}'
    elif [ -z "$(trap -p DEBUG)" ]; then
        __horizon_preexec() {
            if [ -n "$__horizon_at_prompt" ] && [ "$BASH_COMMAND" != __horizon_status ] && [ "$BASH_COMMAND" != __horizon_prompt ]; then
                __horizon_at_prompt=
                __horizon_ran=1
                printf '\e]133;C\a'
            fi
        }
        trap '__horizon_preexec' DEBUG
    fi
fi

# What commands the shell has (every program on its PATH, its builtins, functions and aliases), written once a day in
# the background, so that the prompt isn't kept waiting, for the terminal to colour the first word of a line. It goes
# into a file of its own that is then moved over, so the terminal never reads it half written
if [ -n "$HORIZON_COMMANDS_FILE" ]; then
    ( {
        if [ ! -s "$HORIZON_COMMANDS_FILE" ] || [ -n "$(find "$HORIZON_COMMANDS_FILE" -mmin +1440 2>/dev/null)" ]; then
            mkdir -p "$(dirname "$HORIZON_COMMANDS_FILE")"
            compgen -c | sort -u > "$HORIZON_COMMANDS_FILE.$$" && mv -f "$HORIZON_COMMANDS_FILE.$$" "$HORIZON_COMMANDS_FILE"
        fi
    } > /dev/null 2>&1 & )
fi
