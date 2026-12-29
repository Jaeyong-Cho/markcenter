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

# Tells for each repository of its index, and of the file with the rules that are not in it. In a
# worktree, `.git` is a file that names another folder.
outside() {
    for repository do
        git=$repository/.git
        if [ -f "$git" ]; then
            IFS= read -r git <"$git"
            git=${git#gitdir: }
            case $git in /*) ;; *) git=$repository/$git ;; esac
        fi
        printf '//i%s|\n' "$repository"
        each "$git/index"
        if [ -f "$repository/.git" ]; then
            if IFS= read -r common <"$git/commondir"; then
                case $common in /*) git=$common ;; *) git=$git/$common ;; esac
            fi
        fi
        printf '//x%s|\n' "$repository"
        each "$git/info/exclude"
    done
}

# Sets `to` to where the symlink $1 leads.
lead() {
    # The dot keeps a line break at the end of the name. Not every POSIX system has `readlink`, and
    # `ls` may print a `?` for a line break.
    if to=$(readlink -n "$1" && echo .); then
        to=${to%?}
    else
        to=$(ls -ld "$1" && echo .) || return 1
        to=${to#*"$1 -> "}
        to=${to%??}
    fi
}

# Sets `file` to where the symlinks at $1 lead, so that they stay.
follow() {
    file=$1
    steps=0
    while [ -h "$file" ]; do
        steps=$((steps + 1))
        [ "$steps" -le 40 ] && lead "$file" || return 1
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

# Removes what a save leaves, and returns its status $1. One of another program than these functions
# says that it could not write.
end() {
    rm -f "$new" "$old"
    case $1 in 0 | 4[4-9] | 5[0-5]) return "$1" ;; esac
    return 48
}

# Removes what the save $2 of the file $1 left when it was cut off.
clean() {
    follow "$1" && beside "$2" && rm -f "$new" "$old"
    return 0
}

# Whether something is at $1, be it a symlink that leads nowhere.
there() {
    [ -e "$1" ] || [ -h "$1" ]
}

# Prints what tells the item $1 from the others on its disk, also from one of the same name.
number() {
    ls -di "$1" | { read -r number _ && printf %s "$number"; }
}

# Prints the disk of the item $1.
disk() {
    df -P "$1" | { read -r _ && read -r name _ _ _ _ top && printf %s "$name $top"; }
}

# Why nothing could get the name $1.
refused() {
    there "$1" && return 50
    [ -w "${1%/*}" ] && [ -x "${1%/*}" ] || return 52
    return 48
}

# Creates the folders on the way to $1 that are missing. `made` counts them, and `deepest` is the
# last one.
parents() {
    made=0
    deepest=.
    left=${1#./}
    while :; do
        case $left in */*) ;; *) return 0 ;; esac
        deepest=$deepest/${left%%/*}
        left=${left#*/}
        if mkdir "$deepest"; then
            made=$((made + 1))
        elif [ ! -d "$deepest" ]; then
            refused "$deepest"
            why=$?
            deepest=${deepest%/*}
            unmake
            return "$why"
        fi
    done
}

# Removes those folders, as far as they are still empty.
unmake() {
    while [ "$made" -gt 0 ]; do
        rmdir "$deepest"
        deepest=${deepest%/*}
        made=$((made - 1))
    done
}

# Creates the empty Document or the folder $1, as $2 says, if nothing has the name. Prints how many
# folders on the way it created.
create() {
    parents "$1" || return
    if [ "$2" = folder ]; then
        mkdir "$1"
    else
        # `set -C` never opens a file that is there. Something else it might.
        ! there "$1" && (set -C && : >"$1")
    fi && printf %s "$made" && return
    refused "$1"
    why=$?
    unmake
    return "$why"
}

# Takes back the creation of $1 with $2 folders on the way, unless another program uses it already.
uncreate() {
    if [ -d "$1" ]; then
        rmdir "$1"
    elif [ ! -s "$1" ]; then
        rm -f "$1"
    fi
    leave "$1" "$2"
}

# Removes the $2 folders that were created on the way to $1, as far as they are empty.
leave() {
    deepest=${1%/*}
    made=$2
    unmake
}

# Whether the item $1 can be at $2. `alike` as $3 says that the names differ at most in how they are
# written. Then `rewrite` is set when the disk takes them for the same.
may_rename() {
    rewrite=
    if [ -d "$1" ] && [ ! -h "$1" ]; then
        # Not all folders on the way have to be there.
        above=${2%/*}
        until [ -d "$above" ]; do above=${above%/*}; done
        moved=$(number "$1")
        vault_number=$(number .)
        (
            cd -P "$above" || exit 1
            while at=$(number .) && [ "$at" != "$moved" ]; do
                [ "$at" != "$vault_number" ] && [ "$(pwd -P)" != / ] && cd .. || exit 1
            done
        ) && return 53
    fi
    there "$2" || return 0
    [ "$3" = alike ] || return 50
    # On other disks it is another item.
    for item in "${2%/*}"/*; do
        [ "$item" = "$2" ] && return 50
    done
    rewrite=yes
}

# Gives the item $1 the name $2 on the same disk, if nothing has it. $3 is free for use beside $1.
place() {
    there "$2" && return 50
    [ -w "${1%/*}" ] || return 52
    if [ -h "$1" ]; then
        lead "$1" || return 48
        old_lead=$to
        # A stand-in, which takes the name or fails.
        if ln -s "$old_lead" "$2"; then
            [ -h "$2" ] && lead "$2" && [ "$to" = "$old_lead" ] && mv -f "$1" "$2" && return
            # It went into a folder that just appeared.
            [ -h "$2/${old_lead##*/}" ] && rm -f "$2/${old_lead##*/}"
            return 50
        fi
        refused "$2"
        return
    fi
    moved=$(number "$1") || return 48
    # Unlike `mv`, it never replaces anything. No folder has links, and not every disk.
    if [ ! -d "$1" ] && ln "$1" "$2"; then
        if [ "$(number "$2")" != "$moved" ]; then
            [ "$(number "$2/${1##*/}")" = "$moved" ] && rm -f "$2/${1##*/}"
            return 50
        fi
        if ! mv -f "$1" "$3"; then
            rm -f "$2"
            return 52
        fi
        if [ "$(number "$3")" = "$moved" ]; then
            rm -f "$3"
        else
            # Another program just saved it.
            mv -f "$3" "$2"
        fi
        return 0
    fi
    [ "$(disk "$1")" = "$(disk "${2%/*}")" ] || return 54
    # Nothing may come between these two: a file replaces another here.
    there "$2" && return 50
    if ! mv -f "$1" "$2"; then
        refused "$2"
        return
    fi
    if [ "$(number "$2/${1##*/}")" = "$moved" ]; then
        # It went into a folder that just appeared.
        mv -f "$2/${1##*/}" "$1"
        return 50
    fi
}

# Moves the item $1 to $2, with the folders on the way that are missing, and never replaces what is
# there. $3 is as for `may_rename`, and $4 names what it writes on the way. Prints how many folders it
# created.
rename() {
    there "$1" || return 51
    may_rename "$1" "$2" "$3" || return
    parents "$2" || return
    aside=${1%/*}/$4.tmp
    if [ -n "$rewrite" ]; then
        # No program renames it to what the disk takes for itself.
        if ! mv -f "$1" "$aside"; then
            refused "$aside"
            return
        fi
        place "$aside" "$2" "$aside.old" && return
        why=$?
        restore "$aside" "$1" "$4"
        return "$why"
    fi
    place "$1" "$2" "$aside" && printf %s "$made" && return
    why=$?
    unmake
    return "$why"
}

# Gives the item $1, which is aside, the name $2 again. When another program took that meanwhile, it
# gets one with $3 in it: under a hidden one nobody would find it.
restore() {
    if ! there "$2"; then
        mv -f "$1" "$2"
    elif [ -d "$1" ]; then
        mv -f "$1" "$2$3"
    else
        mv -f "$1" "$2$3.md"
    fi
}

# Gives what the `rename` $3 of $1 to $2 left aside when it was cut off its name back.
recover() {
    aside=${1%/*}/$3.tmp
    for left in "$aside" "$aside.old"; do
        there "$left" || continue
        if ! there "$2"; then
            mv -f "$left" "$2"
        elif [ "$(number "$left")" = "$(number "$2")" ]; then
            rm -f "$left"
        else
            restore "$left" "$1" "$3"
        fi
    done
    return 0
}

# Deletes the item $2 in the folder $1 of the Vault for good, with all that is in it.
delete() (
    # The dot keeps a line break at the end.
    top=$(pwd -P && echo .)
    top=${top%??}
    cd -P "$1" || exit 51
    here=$(pwd -P && echo .)
    here=${here%??}
    # Else a symlink on the way leads elsewhere. From here on none can.
    [ "${here%/}" = "${top%/}${1#.}" ] || exit 55
    there "./$2" || exit 51
    # Of a symlink it removes only that.
    rm -rf "./$2"
    there "./$2" && exit 52
    exit 0
)

# Prints the path of the user's own ignore rules.
start() {
    # Else a Vault would look empty when a command is missing.
    [ -n "$(look /.)" ] || return 47
    git config --global --path core.excludesFile ||
        printf '%s\n' "${XDG_CONFIG_HOME:-$HOME/.config}/git/ignore"
}
start
