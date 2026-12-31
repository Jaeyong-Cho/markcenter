# Markcenter

A desktop app for reading and editing the Markdown documents held in a folder, on this computer or on one reached over SSH.

## Language

**Vault**:
A folder that the user has registered, taken together with every **Document** below it. The app shows one at a time.
_Avoid_: Workspace, project, notebook, repository

**Document**:
A Markdown file in a **Vault**.
_Avoid_: Note, page, file

**Machine**:
The computer that holds a **Vault**: this computer or one reached over SSH.
_Avoid_: Host, remote, server. Only the name that OpenSSH has for a **Machine**, in the user's SSH configuration, is its host, also in the settings of the app.

**Link**:
A reference written in a **Document** to another **Document**, or to a heading in one, in standard Markdown or as `[[name]]`.
_Avoid_: Wikilink (names only the second form), reference

**Backlink**:
A **Link** seen from the **Document** it leads to.
_Avoid_: Incoming link, mention

**Source**:
The Markdown of a **Document** as it is written, where the user edits it.
_Avoid_: Editor, raw view

**Rendered**:
A **Document** shown as Markdown draws it, with headings, links and code laid out.
_Avoid_: Preview, reading view

**Draft**:
The user's changes to a **Document** that are not yet saved to its **Vault**.
_Avoid_: Buffer, unsaved copy

**Conflict**:
The state of a **Document** that has a **Draft** and was also changed outside the app since it was last read.
_Avoid_: Merge, clash
