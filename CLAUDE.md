# Lazy Opus (`lazy-opus`)

Terminal application (Rust + ratatui) linking local Git work to tickets: basic tickets managed by the app, or Jira tickets.

The roadmap and its epics are in `ROADMAP.md`.
Epics marked as drafts are not to be implemented.

## Commands

```sh
cargo run                      # launch the TUI
cargo test                     # all tests (the real credential store test is ignored)
cargo test -- --ignored         # also writes/deletes a test entry in the OS credential store
cargo clippy --all-targets -- -D warnings
cargo fmt --check
INSTA_UPDATE=always cargo test # (re)record snapshots, then review the .snap diff before committing
```

On Windows the toolchain may be `x86_64-pc-windows-gnu` (MSYS2 gcc/dlltool). GNU dlltool fails on paths longer than 260 characters: keep `target/` on a short path.

## Architecture

- `src/main.rs`: terminal setup only (`ratatui::run`, which also restores the terminal on panic).
- `src/app/`: state (`App`) and transitions (`App::update(Action) -> Option<Effect>`; `App::start` gives the first effect, run before the first key). No drawing, no I/O: `update` returns an `Effect` (save, delete tokens, inspect a repository, list folders) that the event loop carries out with `perform`, then reports with `App::effect_done` (`Result<Done, String>`, `Done` carrying any data back). A failed save restores the last saved configuration. Confirmations are `Modal`s: only `Entrée` confirms (never `e` or Space).
  - `keymap.rs`: key → `Action`, and the shortcut lists shown in the bar and the help (single source).
  - `selection.rs`: list cursor shared by panels.
  - Panels: `1` Projets, `2` Specs. The specs panel lists the selected project's specs (`App::specs`, a `SpecList`); `update` and `effect_done` read the folder again (`Effect::ListSpecs`) when the selected project or its folder changes, and entering the panel or `r` always does. While it has the focus, the main zone shows the selected spec.
  - `editor/`: projects are created and edited in the main view, every field on one flat page (no wizard). `Ctrl+l` (or `e`) focuses the main view and opens an `Editor` on the selected project, checking its repository; `Ctrl+h` or `Échap` goes back to the panels, keeping unsaved changes; selecting another project or `a` with changes asks first (`Modal::DiscardChanges`). `a` adds a draft at the end of the list, its name being typed; it becomes a project once saved. Fields are browsed vim-style (`j`/`k`, `g`/`G`, `h`/`l` or Space on choices) and `i` types into the focused field until `Échap` or `Ctrl+c`; keys are then read in text mode (`keymap::text_action_for`, chosen by `App::key_mode`), so `q` or `?` are typed. Leaving a field runs the checks it needs (`App::follow_up`: repository, CLI token, files to copy into worktrees; Jira connection after the token, ticket count after the filter, the Jira workflow once the project is known). `Ctrl+s` or `:w` saves (`App::request_save`): invalid fields are focused with their error (`Editor::first_invalid_field`), then the connection tests the changes need run in turn (`effect_done` returns the next effect); a failed one asks whether to save anyway (`Modal::SaveDespiteFailure`). `:wq`/`:x` save then leave, `:q` leaves when nothing changed (`Editor::has_changes`), `:q!` drops the changes. `repository.rs`, `hosting.rs`, `tickets.rs`, `statuses.rs`, `worktree.rs` hold each section's fields and checks. On a status, `h`/`l` change its color, `i` its icon, `o` sets it off the path; `r` reads the Jira workflow again. In the worktree preparation lists, `o` adds a line (typed into right away), `d` deletes it, `Ctrl+j`/`Ctrl+k` move it, as lazygit does with commits.
  - `text_field.rs`: single-line input state (value + cursor in characters).
- `src/ui/`: rendering only; reads `&App`, never mutates it (the exceptions are the `main_view` and `editor_scroll` cells, which tell the app how far the main zone can scroll and keep the focused field in view). One file per panel in `ui/panels/`; `project_view.rs` shows a project, `editor.rs` the same layout while it is edited, `spec_view.rs` a spec (Markdown, wrapped).
- `src/config/`: the `config.toml` model (`model.rs`) and its atomic load/save. Versioned (`CURRENT_VERSION`); a newer or invalid file is reported and never overwritten. `LAZY_OPUS_CONFIG` overrides its path, e.g. to try the app without touching the real configuration. `config::fixtures` holds sample projects for tests.
- `src/secrets.rs`: `SecretStore` trait; `KeyringStore` (OS credential store via `keyring`, service `lazy-opus`) and `MemoryStore` for tests. Typed tokens travel as `secrets::Secret`, whose `Debug` hides the value. Tokens shared by several projects are only deleted with the last one (`Config::secrets_of`).
- `src/git/`: read-only inspection of a repository through the `git` CLI (root, remotes, branches, default branch); `git::testing` builds temporary repositories for tests.
- `src/specs.rs`: a project's specs folder (`Project::specs_dir`, else `specs/<id>` next to `config.toml`; never inside the repository, `specs::is_inside`), its `.md` files and their titles. The folder is not created until a spec is written.
- `src/branch.rs`: slugs, branch names from the `{key}-{slug}` template, worktree folders (`../{branch}`) and their checks. `src/completion.rs`: path (folders, or files of a repository) and list completion. `src/statuses.rs`: the basic workflow, the proposed icon and color of each status, the proposed Git step → status mapping, and how a workflow read again keeps the chosen looks. A project with basic tickets and no saved statuses follows the basic workflow (`statuses::effective`).
- `src/http.rs`: the `ureq` agent shared by the HTTP clients (timeout, system certificates for company proxies).
- `src/jira/`: Jira Cloud REST API (e-mail + API token): connection and project list, ticket count of a JQL filter, statuses of a project's workflows. Read-only for now. Jira tokens are stored per site and account (`lazy-opus:jira:<host>:<email>`) and shared by the projects using them.
- `src/hosting/`: GitHub and GitLab REST APIs, read-only for now; `remote.rs` deduces platform, host and repository from a remote URL; `cli.rs` reads the `gh` / `glab` token at each use (never copied, never sent back to the app state).
- Slow effects (`Effect::is_slow`: CLI token detection, hosting and Jira requests) run on a background thread through `perform_slow` and come back to the event loop over a channel; the loop polls keys every 100 ms. Local git calls are fast enough to run in `perform`.

## Rules

- Never write to Jira, the Git host or a project's repository without an explicit user action. Adding a project only writes the app config and the tokens.
- No file is ever created inside the projects lazy-opus manages.
- Secrets live only in the OS credential store: never in config files, logs, snapshots or test fixtures, and never shown in clear after input.
- External service errors are shown in clear with what was attempted; user input is kept on error.
- Code must stay cross-platform (Windows first): no hardcoded `%APPDATA%`, shell or path separators.
- Only `KeyEventKind::Press` events trigger actions (Windows also sends releases).
- The repository is public (github.com/zenon-sh/lazy-opus): no company, customer or personal names, internal hosts or local paths in code, tests, snapshots or docs; use fictive ones (`Acme Store`, `WIDGET`, `github.example.org`). Commits are authored as `zenon-sh` with its GitHub noreply address (set in the repository's git config).

## Conventions

- UI text in French; code, identifiers, comments and commit messages in English.
- Ticket kinds are named `Basic` and `Jira` ("ticket basique" / "avec Jira" in the UI).
- Each delivery step comes with tests: `TestBackend` + `insta` snapshots for screens, fake servers (`wiremock`, run from `#[tokio::test]` with the blocking client in `spawn_blocking`) for HTTP clients; editor tests answer slow effects (CLI, network) with fakes, temporary repositories for Git. `src/acceptance.rs` checks an epic's criteria end to end: whole sessions driven by key presses through the real keymap and effects (configuration file, git, a `wiremock` Jira), only `gh` and the hosting API faked.
