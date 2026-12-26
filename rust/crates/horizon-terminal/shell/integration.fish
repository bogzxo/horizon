# Shell integration for fish, given to the shell by the terminal with --init-command as it
# starts, after the user's own config and never written into it. It says where the prompt starts and ends, where a
# command's output starts and how the command ended (FinalTerm's OSC 133, A B C D) and which folder the shell is in
# (OSC 7), the same as integration.bash.

if not set -q __horizon_integrated
    set -g __horizon_integrated 1

    function __horizon_folder --on-event fish_prompt
        printf '\e]7;file://%s%s\a' (hostname) (string replace -a '%' '%25' -- $PWD)
    end
end

# fish 4 says the marks of OSC 133 itself, an older one is given them
if not set -q __horizon_marked; and test (string split . -- $version)[1] -lt 4
    set -g __horizon_marked 1

    function __horizon_prompt_start --on-event fish_prompt
        printf '\e]133;A\a'
    end

    function __horizon_preexec --on-event fish_preexec
        printf '\e]133;C\a'
    end

    function __horizon_postexec --on-event fish_postexec
        printf '\e]133;D;%s\a' $status
    end
end

# The end of the prompt (B), after whatever the prompt is (theirs, a theme's or fish's own), which fish 4 doesn't say
if not functions -q __horizon_their_prompt
    functions -q fish_prompt; and functions -c fish_prompt __horizon_their_prompt
    function fish_prompt
        functions -q __horizon_their_prompt; and __horizon_their_prompt
        printf '\e]133;B\a'
    end
end

# What commands the shell has (its builtins and functions now, every program on its PATH a moment later in the
# background), for the terminal to colour the first word of a line green or red
if set -q HORIZON_COMMANDS_FILE
    mkdir -p (dirname $HORIZON_COMMANDS_FILE) 2>/dev/null
    begin
        builtin -n
        functions -an
    end > $HORIZON_COMMANDS_FILE.fish 2>/dev/null
    command sh -c 'IFS=:; for d in $PATH; do ls "$d" 2>/dev/null; done | cat "$1.fish" - | sort -u > "$1.all" && mv -f "$1.all" "$1"; rm -f "$1.fish"' sh $HORIZON_COMMANDS_FILE &
    disown 2>/dev/null
end
