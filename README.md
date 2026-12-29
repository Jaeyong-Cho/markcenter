# markcenter

A desktop app for reading and editing the Markdown documents in a folder, with links between them. It runs on macOS, Linux and Windows. The folder can be on this computer or on another one that you reach over SSH.

![A document beside its rendered view, with the folder on the left and the outline and backlinks on the right](docs/screenshot.png)

Your documents stay plain Markdown files. The app adds nothing to the folder, so git and other editors work on the same files.

## Vaults

A Vault is a folder that you add to the app, with every `.md` and `.markdown` file below it. The app shows one Vault at a time.

To add one, pick **Add a vault…**, which is also in the menu under the name of the Vault at the top left. That menu switches between Vaults, and takes the open one off the list, which leaves its files alone.

The left panel shows the folders and documents of the Vault. It leaves out hidden files and what git ignores. Right-click an item to create, rename, move or delete. A deleted item goes to the trash of your system.

The list of Vaults is a file that you can also edit: `markcenter/config.toml` under `~/Library/Application Support` on macOS, `~/.config` on Linux and `%APPDATA%` on Windows.

```toml
[[vaults]]
path = "~/notes"

[[vaults]]               # add one for each further Vault
host = "my-server"       # host of `~/.ssh/config`. This computer if left out
path = "~/handbook"
```

## Reading and editing

A document opens rendered. Press Cmd+E (Ctrl+E on Linux and Windows) to edit its source, or Cmd+Shift+E (Ctrl+Shift+E) to have the source and the rendered view side by side, which scroll together. The right panel lists the headings of the document.

- Images from the Vault and from the web are shown. On Linux, those from the web need `curl`.
- Callouts such as `> [!NOTE]` are drawn, with the names of GitHub and Obsidian.
- A click on the box of a task checks it. Like all changes, that has to be saved.
- In a list, Enter starts the next item, and on an empty item it ends the list.

The app shows documents of up to 1 MiB in UTF-8. It offers to open any other in your default app.

## Links and Backlinks

Both forms lead to another document of the Vault, and to a heading in it:

```markdown
[the plan](guide/plan.md#next-steps)
[[plan#Next steps]]
```

`[[name]]` finds a document by its file name, in whatever folder it is, without regard to upper and lower case. If several have that name, the one in the same folder comes first, then the one with the shortest path. `[[guide/plan]]` tells the folder too, and `[[plan|the text to show]]` shows another text.

- While you type `[[`, the app suggests documents, and after `#` headings.
- Click a Link to follow it. In the source, hold Cmd (Ctrl) and click.
- A Link to a document that does not exist is faint. A click on it offers to create the document.
- The button beside a heading copies a Link to that heading.
- **Backlinks**, at the bottom right, lists the Links in other documents that lead to the open one.

When you rename or move a document or folder in the app, it also rewrites the Links that would break, after showing you which documents that changes. It saves those files at once.

## Saving

Only Cmd+S (Ctrl+S) writes a document to its file. There is no autosave. Until then your changes are a Draft, which the app keeps on this computer about a second after you type. A dot in the left panel marks each document with a Draft. You can open another document, quit and come back later: the Draft is still there.

The app follows what other programs change. If a document has no Draft, it shows the new text. If it has one, that is a Conflict, and nothing is written until you choose:

- **Keep mine** keeps your Draft. The next save then replaces the file.
- **Read the one on disk** discards your Draft.
- **Compare** shows both side by side.

## Vaults over SSH

Pick **Add a vault over SSH…**, choose a host and type the folder, such as `~/handbook`. The hosts are those in your `~/.ssh/config`, and the files that it includes. Patterns, and hosts whose user is `git`, are left out.

This computer needs the `ssh` command. The other one needs:

- an SSH server that lets you in with a key. The app never asks for a password, so add a key with a passphrase to your SSH agent.
- a POSIX shell with the usual commands, such as `find`, `cat` and `mv`. Nothing has to be installed there. A Vault over SSH cannot be on a Windows computer.

If the app says that the host key is unknown, run `ssh` with that host in a terminal once and check the key.

**Deleting on another computer is permanent.** There is no trash there. The app asks first.

The app looks for changes on the other computer every 5 seconds. It keeps copies of the documents on this computer, and of the images that you have seen, so you can read and search while the connection is lost. Meanwhile:

- You can only edit documents that already have a Draft.
- A save waits, and is written once the connection is back, also after a restart of the app. If the file was changed there in the meantime, you get a Conflict instead.
- You cannot create, rename, move or delete.

The app keeps trying to connect. **Try again** does so at once.

## Keyboard shortcuts

| | macOS | Linux and Windows |
| --- | --- | --- |
| Save | Cmd+S | Ctrl+S |
| Edit, or back to reading | Cmd+E | Ctrl+E |
| Source and rendered view side by side, or only the source | Cmd+Shift+E | Ctrl+Shift+E |
| Open a document by name | Cmd+P | Ctrl+P |
| Search the text of the Vault | Cmd+Shift+F | Ctrl+Shift+F |
| Find in the document | Cmd+F | Ctrl+F |
| Back, forward | Cmd+[, Cmd+] | Ctrl+[, Ctrl+] |
| Quit | Cmd+Q | Ctrl+Q |

While you write in the source:

| | macOS | Linux and Windows |
| --- | --- | --- |
| Bold, italic | Cmd+B, Cmd+I | Ctrl+B, Ctrl+I |
| Make a link | Cmd+K | Ctrl+K |
| Follow the Link under the pointer | Cmd+click | Ctrl+click |
| Indent, outdent | Tab, Shift+Tab | Tab, Shift+Tab |
| Undo, redo | Cmd+Z, Cmd+Shift+Z | Ctrl+Z, Ctrl+Y |

## Language

The app is in English or Korean. It starts in Korean when the language of your system is Korean, and in English otherwise. The language button at the top left switches, and the app remembers your choice.

## Updates

When there is a new release, a button **Update** appears at the top right of the app. It installs the release, and **Restart** then opens the new version.

## Install on macOS

You need a Mac with Apple silicon. Run this command in a terminal:

```sh
curl -fsSL https://raw.githubusercontent.com/Jaeyong-Cho/markcenter/release/install.sh | bash
```

[`install.sh`](install.sh) copies the latest release to `/Applications/markcenter.app`. To update the app, use the [button in the app](#updates), or quit it and run the command again.

### Install from the dmg

1. Download `markcenter-macos-arm64.dmg` from the [latest release](https://github.com/Jaeyong-Cho/markcenter/releases/latest).
2. Open the dmg and drag **markcenter** onto **Applications**.
3. Open the app. macOS blocks it because the app is not notarized by Apple.
4. In **System Settings > Privacy & Security**, click **Open Anyway**.

macOS does not block the app when you install it with `curl`.

## Install on Linux

You need an x86_64 computer with glibc 2.35 or later, as on Ubuntu 22.04, a Vulkan or OpenGL driver, and `libxkbcommon-x11`. On Ubuntu, `sudo apt install mesa-vulkan-drivers libxkbcommon-x11-0` installs the last two. Then run this command in a terminal:

```sh
curl -fsSL https://raw.githubusercontent.com/Jaeyong-Cho/markcenter/release/install.sh | bash
```

[`install.sh`](install.sh) puts the latest release in `~/.local/bin/markcenter` and adds it to the application menu. To update the app, use the [button in the app](#updates), or quit it and run the command again. The release has the same files in `markcenter-linux-x64.tar.gz`.

## Install on Windows

You need 64-bit Windows.

1. Download `markcenter-windows-x64-setup.exe` from the [latest release](https://github.com/Jaeyong-Cho/markcenter/releases/latest).
2. Run it. If Windows warns about an unknown publisher, click **More info**, then **Run anyway**. The program is not signed.

It puts the app in `%LOCALAPPDATA%\Programs\markcenter\markcenter.exe` and adds it to the Start menu. It needs no administrator rights. To remove the app, use **Settings > Apps > Installed apps**.

To update the app, use the [button in the app](#updates), or run a newer setup program. An update always installs to that directory, so an exe downloaded elsewhere stays behind and can be deleted.

### Install with PowerShell

This command puts the latest release in the same directory and in the Start menu, but not in the installed apps:

```powershell
curl.exe -fsSL https://raw.githubusercontent.com/Jaeyong-Cho/markcenter/release/install.ps1 | Out-String | iex
```

You can also download `markcenter-windows-x64.exe` from the [latest release](https://github.com/Jaeyong-Cho/markcenter/releases/latest) and run it without installing.

## Where the app keeps its data

Drafts, the copies of Vaults on other computers and the state of the window are in `markcenter` under `~/Library/Application Support` on macOS, `~/.local/share` on Linux and `%LOCALAPPDATA%` on Windows. Do not delete that folder while you have Drafts: they are nowhere else.

## Build from source

Install [Rust](https://rustup.rs), which then fetches the version that [`rust-toolchain.toml`](rust-toolchain.toml) names, and the tools to link programs: the Xcode Command Line Tools on macOS, the Visual Studio C++ build tools on Windows. On Ubuntu, install these packages:

```sh
sudo apt install build-essential libfontconfig-dev libfreetype-dev libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev
```

Then build and start the app:

```sh
cargo build --release --locked
target/release/markcenter
```

`cargo test --release --locked` runs the tests. Some of them need [Taskwarrior](https://taskwarrior.org), where this project keeps its tickets. On a Mac, `scripts/bundle-macos.sh target` then makes the app bundle and the dmg.

The words used here are defined in [GLOSSARY.md](GLOSSARY.md), and the main decisions are in [docs/adr](docs/adr).

## License

[MIT](LICENSE)
