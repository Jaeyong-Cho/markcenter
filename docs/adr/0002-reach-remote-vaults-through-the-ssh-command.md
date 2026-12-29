# Reach remote vaults through the ssh command

The app reads and writes a vault on another machine by running shell commands there through the system's `ssh`, and keeps a copy of its documents on this computer for search, backlinks and reading while disconnected. The system's `ssh` already honours `~/.ssh/config`, agents and jump hosts, and the other machine needs nothing installed.

## Considered Options

- **An SFTP crate**: proper file operations, but configuration, agents and jump hosts would be ours to handle.
- **`rsync`**: efficient copies, but it must be installed on both ends, which is awkward on Windows.

## Consequences

- Only key-based access works, since the app never asks for a password.
- The other machine must have a POSIX shell, so a Windows machine cannot hold a remote vault.
- There are no change notifications, so the app polls.
- A save has to check for outside changes and replace the file by commands of our own.
- One connection stays open for each open vault, so that a poll costs one request and no login. Windows has no connection sharing in `ssh`, so the app keeps the shell itself.
- The app applies the ignore rules of git itself, and reads the index of a repository for the files that git tracks in spite of them, so the other machine needs no git.
