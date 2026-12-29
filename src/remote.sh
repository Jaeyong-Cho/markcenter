# Sent to the shell of the other Machine (src/remote.rs), which may be any POSIX shell on Linux,
# macOS or BSD. `vault` is set before.
LC_ALL=C
export LC_ALL
unset CDPATH

# Goes to the folder of the Vault.
enter() {
    cd -- "$vault" && [ -r . ] && return
    [ -e "$vault" ] || return 44
    [ -d "$vault" ] || return 45
    return 46
}

# Prints a file.
get() {
    [ -e "$1" ] || return 44
    [ -f "$1" ] || return 45
    [ -r "$1" ] || return 46
    cat "$1"
}

# `look` tells of what is in folders, each given as `./folder/.`, and `each` of files. One record
# for each: `//`, a letter, the length, what else changes with the file, its type, `/`, the path, `|`,
# since a name may end in a line break, after which BSD adds no other.
# `each` takes full paths, whose first `/` is that one: a second `//` would start a record.
# Of a symlink that is no folder it tells where that leads.
if stat -L -c %i / >/dev/null; then
    # GNU and BusyBox.
    each() { stat -L -c '//a%s %i %y %F%n|' "$@"; }
    look() {
        find "$@" ! -name . -prune \( ! -name '.*' -o -name .git -o -name .gitignore \) \
            \( -type d -exec stat -c '//d%s %i %y %F/%n|' {} + \
            -o ! -type d -exec stat -L -c '//f%s %i %y %F/%n|' {} + \)
    }
elif stat -L -f %i / >/dev/null; then
    # macOS and BSD.
    each() { stat -L -f '//a%z %i %Fm %HT%N|' "$@"; }
    look() {
        find "$@" ! -name . -prune \( ! -name '.*' -o -name .git -o -name .gitignore \) \
            \( -type d -exec stat -f '//d%z %i %Fm %HT/%N|' {} + \
            -o ! -type d -exec stat -L -f '//f%z %i %Fm %HT/%N|' {} + \)
    }
else
    # POSIX has no `stat`. The time that `ls` tells is only good to the minute.
    one='tag=$1
        shift
        set -f
        for file do
            type=other
            [ -d "$file" ] && type=directory
            [ -f "$file" ] && type=regular
            line=$(ls -dniL "$file") || continue
            printf "//%s" "$tag"
            (set -- $line; printf "%s %s %s %s %s %s" "$6" "$1" "$7" "$8" "$9" "$type")
            printf "/%s|\n" "${file#/}"
        done'
    each() { sh -c "$one" sh a "$@"; }
    look() {
        find "$@" ! -name . -prune \( ! -name '.*' -o -name .git -o -name .gitignore \) \
            \( -type d -exec sh -c "$one" sh d {} + -o ! -type d -exec sh -c "$one" sh f {} + \)
    }
fi

# Tells for each repository of the file with the rules that are not in it. In a worktree, `.git` is
# a file that names another folder.
excludes() {
    for repository do
        printf '//x%s|\n' "$repository"
        git=$repository/.git
        if [ -f "$git" ]; then
            IFS= read -r git <"$git"
            git=${git#gitdir: }
            case $git in /*) ;; *) git=$repository/$git ;; esac
            if IFS= read -r common <"$git/commondir"; then
                case $common in /*) git=$common ;; *) git=$git/$common ;; esac
            fi
        fi
        each "$git/info/exclude"
    done
}

# Prints the path of the user's own ignore rules.
start() {
    # Else a Vault would look empty when a command is missing.
    [ -n "$(look /.)" ] || return 47
    git config --global --path core.excludesFile ||
        printf '%s\n' "${XDG_CONFIG_HOME:-$HOME/.config}/git/ignore"
}
start
