# Roadmap

Lazy Opus (`lazy-opus`) links local Git work to tickets, in a lazygit-like
terminal UI driven with vim keys. Tickets are either **basic** (managed by the
app) or **Jira** tickets; a project can live without Jira.

Epics are delivered one at a time, in small tested steps. Epics marked
**draft** are ideas to refine: they are not to be implemented yet.

## Principles

- The app lives in its own repository and never creates a file inside the
  projects it manages.
- Secrets (Jira, GitHub, GitLab tokens) live only in the OS credential store;
  the configuration keeps references to them. No secret is ever sent to Claude.
- Nothing is written to Jira, the Git host or a repository without an explicit
  action in the app.
- Git through the `git` CLI, to honour the user's configuration (identity,
  hooks, line endings). Jira Cloud REST API (e-mail + API token). GitHub and
  GitLab behind one internal interface: a "merge request" covers both.
- Windows first (Windows Terminal), cross-platform code.

## Epic 1: projects (done)

Create, edit and delete a project: a Git repository, its hosting (GitHub or
GitLab), its tickets (basic, optionally Jira), how Git steps map to ticket
statuses, and how worktrees are prepared when a ticket starts.

Projects are created and edited in place, in the main view: every field on
one flat page, browsed with `j`/`k`, edited with `i`, saved with `:w` or
`Ctrl+s` (no multi-screen wizard).

Done:

- Layout, configuration loading and display, project deletion with its tokens.
- Repository: checked through `git`, base branch proposed from the remote,
  branch and worktree name templates with examples.
- Git hosting: deduced from the remote, `gh`/`glab` token reused or a token
  typed, connection test before saving.
- Tickets: basic tickets' key prefix; optional Jira (site, account, token,
  project, filter of the followed tickets with their count).
- Statuses: the Jira workflow read once the project is chosen (`r` reads it
  again, keeping the chosen looks), a fixed workflow for basic tickets; each
  Git step mapped to a status or disabled; an icon and a color per status,
  off-path statuses set apart.
- Worktree preparation: shell, files copied from the main repository
  (missing ones flagged, paths kept inside it), commands run in order, each
  always or only when a file differs from the main repository's.
- Acceptance: the epic's criteria checked end to end by whole sessions
  driven by key presses (first launch, refused repositories, invalid
  credentials, persistence after restart, deletion touching nothing outside
  the app).

## Epic 2: writing specs

Help write a feature spec before turning it into tickets: from raw notes to a
reviewed `.md` file in the project's specs folder. Claude (headless) proposes
a structured spec and lists what the notes leave open; refined by
instructions in the same conversation.

Specs folder:

- Each project has a specs folder, outside its repository: by default
  `specs/<project id>/` next to the configuration file, changeable in the
  project editor (refused if it lies inside the repository). The rule "no
  file inside the managed projects" stays intact.
- A specs panel lists the project's `.md` files (title from the first
  heading, else the file name); the main view shows the selected one.

Writing a spec:

- `n` starts a spec: the TUI is suspended and the raw notes are typed in
  `$VISUAL` / `$EDITOR` (Notepad on Windows when neither is set), on a
  temporary file outside the repository; an empty file cancels.
- Claude runs headless (`claude -p`, JSON output) in the project's
  repository with read-only tools (`Read`, `Grep`, `Glob`) so it can ground
  the spec in the code; it never writes a file. The prompt holds the notes,
  the project's name, base branch and ticket kind, and the expected spec
  structure: never a token, a Jira setting or the configuration file.
- Claude's answer gives a title, the spec in Markdown, and the open
  questions the notes leave open. The spec is shown in the main view, the
  open questions in their own panel; neither is saved yet.
- `i` types a refinement instruction (answers to open questions included),
  sent in the same conversation (`--resume <session>`); the spec and the
  open questions are replaced by the new answer. `u` goes back to the
  previous version.
- `:w` (or `Ctrl+s`) writes the spec to the specs folder, under a file name
  slugged from the title and editable before writing; an existing file is
  never overwritten without a `Modal`. Open questions are not written in the
  file unless the user keeps them (`Modal` on save while some remain).
  `:q` with an unsaved spec asks first.
- `e` on a saved spec reopens it for refinement: a new conversation starting
  from the file's content.

Errors and waits:

- Claude calls are slow effects (`perform_slow`) with a waiting indicator;
  `Échap` abandons the wait (the answer, if it comes, is dropped).
- `claude` missing, not logged in, a refusal, a timeout or an answer that
  cannot be read are shown in clear with what was attempted; notes and
  instructions are kept so the call can be retried (`r`).

Delivery steps:

1. Specs folder: project setting, its checks, the specs panel and the view
   of a saved spec.
2. Notes in `$EDITOR`: suspend and restore the TUI, temporary file, cancel.
3. Claude client (`src/claude/`): command line, prompt, JSON answer parsed
   into title, spec and open questions, errors; tested with a fake `claude`
   binary chosen by an environment variable.
4. Draft view: spec and open questions shown, refinement in the same
   conversation, undo.
5. Saving: file name, overwrite and open-question modals; reopening a saved
   spec.
6. Acceptance: whole sessions driven by key presses (notes → spec →
   refinement → saved file outside the repository, errors, nothing written
   into the repository).

## Epic 3: creating a story (draft)

From a spec file, produce a complete Jira ticket, review and adjust it in the
app, then create it in Jira. Presets per project (ticket type, priority,
labels, language, description template, where acceptance criteria go, specs
folder). Claude writes the ticket as JSON from the spec and the project's Jira
metadata; open questions are shown first and never sent to Jira. The ticket is
created only after an explicit confirmation. Creating a ticket will offer a
choice between a basic ticket and a Jira one.
