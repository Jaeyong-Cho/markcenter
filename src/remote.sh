# Sent to the shell of the other Machine (src/remote.rs), which may be any POSIX shell on Linux,
# macOS or BSD. `vault` is set before.
LC_ALL=C
export LC_ALL
unset CDPATH QUOTING_STYLE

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

# Sets `file` to where the symlinks at $1 lead, so that they stay.
follow() {
    file=$1
    steps=0
    while [ -h "$file" ]; do
        steps=$((steps + 1))
        [ "$steps" -le 40 ] || return 1
        # The dot keeps a line break at the end of the name. Not every POSIX system has `readlink`,
        # and `ls` may print a `?` for a line break.
        if to=$(readlink -n "$file" && echo .); then
            to=${to%?}
        else
            to=$(ls -ld "$file" && echo .) || return 1
            to=${to#*"$file -> "}
            to=${to%??}
        fi
        case $to in /*) file=$to ;; *) file=${file%/*}/$to ;; esac
    done
    # As `each` takes it.
    case $file in /*) ;; *) file=$PWD/$file ;; esac
}

# Names what a save writes beside the file: its `new` text, and the `old` one that it expects.
beside() {
    new=${file%/*}/$1.tmp
    old=${file%/*}/$1-old.tmp
}

# Starts to replace the file $1. `new` is a copy, for the permissions.
begin() {
    [ -e "$1" ] || return 49
    follow "$1" && [ -f "$file" ] || return 48
    # To replace a file takes no right to write to it.
    [ -w "$file" ] || return 48
    beside "$2"
    # The file may be nobody else's to read.
    cp -p "$file" "$new" && (umask 077 && : >"$old") || return 48
}

# Starts to create the file $1, with the folders on the way.
begin_new() {
    [ -e "$1" ] || [ -h "$1" ] && return 49
    mkdir -p "${1%/*}" || return 48
    file=$PWD/$1
    beside "$2"
}

# Whether the file $1 has the length $2, which also tells of a full disk.
whole() {
    [ "$(($(wc -c <"$1")))" -eq "$2" ]
}

# Has `new` reach the disk where `dd` can do that, and prints its stamp, which it keeps when it is
# renamed.
settle() {
    dd if=/dev/null of="$new" conv=notrunc,fsync
    whole "$new" "$1" && each "$new" || return 48
}

# Puts `new`, of the length $1, in place of the file, if that is still like `old`, of the length $2.
commit() {
    settle "$1" && whole "$old" "$2" || return 48
    # Nothing may come between these two: what another program saves there is lost.
    cmp -s "$old" "$file" && mv -f "$new" "$file" && return
    [ -e "$file" ] || return 49
    cmp -s "$old" "$file"
    [ $? -eq 1 ] && return 49
    return 48
}

# Gives `new`, of the length $1, the name of the file, if nothing has it.
commit_new() {
    settle "$1" || return 48
    # Unlike `mv`, it never replaces anything. Not every disk has links.
    ln "$new" "$file" && return
    [ -e "$file" ] || [ -h "$file" ] && return 49
    mv -f "$new" "$file" || return 48
}

# Removes what a save leaves, and returns its status $1.
end() {
    rm -f "$new" "$old"
    return "$1"
}

# Removes what the save $2 of the file $1 left when it was cut off.
clean() {
    follow "$1" && beside "$2" && rm -f "$new" "$old"
    return 0
}

# Prints the path of the user's own ignore rules.
start() {
    # Else a Vault would look empty when a command is missing.
    [ -n "$(look /.)" ] || return 47
    git config --global --path core.excludesFile ||
        printf '%s\n' "${XDG_CONFIG_HOME:-$HOME/.config}/git/ignore"
}
start
