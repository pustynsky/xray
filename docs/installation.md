# Installation Guide

End-to-end setup for using `xray` as an MCP server with your AI coding agent.

---

## Quick Setup (recommended)

Choose the scope before running setup:

| Scope | Command options | Use it for |
|---|---|---|
| Executable only | `setup-xray.ps1 -UpdateOnly` | Download the latest release and stop Xray processes using that installation without prompts; leave all MCP settings unchanged. |
| One repository | `setup-xray.ps1 -RepoPath <path> -UserMcp` | A first install or update for one checkout. Add `-MigrateLegacy` when moving from old workspace registrations. |
| Previously configured repositories under one directory | `setup-xray-repos.ps1 -Root <path>` | A shared executable update and migration of existing Xray setups only. |
| All discovered repositories under one directory | `setup-xray-repos.ps1 -Root <path> -IncludeNewRepos` | The same update/migration, plus new profiles for repositories without Xray. |

The single-repository walkthrough follows below. For either bulk mode, start with
`-DryRun` and follow [setup across a repository directory](#setup-across-a-repository-directory).

For VS Code Agent Host, ordinary Copilot Chat, and standalone Copilot CLI,
use the opt-in [personal MCP setup](#personal-mcp-with-workspace-profiles).
It does not depend on a CLI wrapper or modify a tracked repository MCP config.
Without `-UserMcp`, setup retains the workspace-local behavior described below.
If a personal Xray registration already exists, workspace setup refuses to
create a conflicting registration. Use `-UserMcp` to update personal setup.
The examples below select personal mode explicitly. Use the same command for a
fresh install and a personal update; the first migration from workspace setup
also requires `-MigrateLegacy`. See [updating](#5-updating-to-a-new-version).

The [`setup-xray.ps1`](../scripts/setup-xray.ps1) script automates the entire installation — download, extension detection, MCP config creation, and git protection — in one command.

### Requirements

- Windows x64 with Windows PowerShell 5.1+ or PowerShell 7+.
- Public releases download directly over HTTPS; GitHub CLI (`gh`) is not required. An authenticated `gh` installation is used only as a fallback for private or restricted repositories supplied through `-GithubRepo`.
- Git-managed operations, including restore, require working Git. A non-Git folder can still be configured, but setup reports that Git exclusion protection is unavailable.
- No bash/perl filter runtime is needed. New installations never install Git filters or hide tracked changes with index flags.
- VS Code and GitHub Copilot CLI do not need to be installed while running setup; the script only writes their selected config files.

Three ways to launch it. Pick whichever fits — they all run the same script and accept the same parameters.

### A1. One-liner (download + run inline)

Shortest. The script is fetched and executed in-memory; nothing is left on disk. The script will prompt for the target repository path; pass `-RepoPath <path>` to skip the prompt.

```powershell
& ([scriptblock]::Create((Invoke-WebRequest 'https://raw.githubusercontent.com/pustynsky/xray/main/scripts/setup-xray.ps1' -UseBasicParsing).Content)) -UserMcp
```

**Using only Copilot CLI?** Select it explicitly so setup does not read or write
personal VS Code configuration or profile-association files:

```powershell
& ([scriptblock]::Create((Invoke-WebRequest 'https://raw.githubusercontent.com/pustynsky/xray/main/scripts/setup-xray.ps1' -UseBasicParsing).Content)) -UserMcp -EnableCopilotCli
```

#### From Command Prompt (`cmd.exe`)

CMD has no PowerShell host, so launch the same installer through the built-in `powershell.exe`:

```cmd
powershell.exe -NoLogo -NoProfile -Command "& ([scriptblock]::Create((Invoke-WebRequest 'https://raw.githubusercontent.com/pustynsky/xray/main/scripts/setup-xray.ps1' -UseBasicParsing).Content)) -UserMcp"
```

Put installer parameters inside the outer double quotes. In CMD, wrap parameter values containing spaces in PowerShell single quotes, not additional double quotes:

```cmd
powershell.exe -NoLogo -NoProfile -Command "& ([scriptblock]::Create((Invoke-WebRequest 'https://raw.githubusercontent.com/pustynsky/xray/main/scripts/setup-xray.ps1' -UseBasicParsing).Content)) -RepoPath 'C:\My Repo' -UserMcp -EnableVSCode"
```

### A2. Download-then-run

Recommended if you want to read the script before executing it. Saves to `%TEMP%`, runs from there.

```powershell
$tmp = Join-Path $env:TEMP 'setup-xray.ps1'
Invoke-WebRequest 'https://raw.githubusercontent.com/pustynsky/xray/main/scripts/setup-xray.ps1' -UseBasicParsing -OutFile $tmp
& $tmp -UserMcp
```

### A3. From a clone of this repo

Use this if you want to pin a specific commit/tag, or if you're iterating on the script locally.

```powershell
git clone https://github.com/pustynsky/xray
cd xray
.\scripts\setup-xray.ps1 -UserMcp
```

> **Pin a release.** Replace `main` in the URLs above with a tag (e.g. `v0.9.2`) to lock the script to a specific release for reproducibility. Use a release with `serve-workspace` support for `-UserMcp`.
>
> **Target a specific repo non-interactively.** Pass `-RepoPath <path>` to skip the path prompt.
>
> **PowerShell drive aliases.** Setup resolves filesystem PSDrives in `-RepoPath` and `-InstallDir` to their backing paths before reading configs or invoking Git. Generated MCP commands use those backing paths, so they do not depend on a drive created only in the setup shell.
>
> **Select clients.** Personal mode configures both by default and always includes CLI/SDK for Agent Host. Add `-EnableCopilotCli` for CLI/SDK-only setup; `-EnableVSCode` still includes CLI/SDK. In workspace mode, either switch selects only that client.
>
> **`-UseBasicParsing`.** Required on Windows PowerShell 5.1 (the default `powershell.exe` on Windows) — without it, `Invoke-WebRequest` uses the IE rendering engine which blocks with a security prompt and can dump the script's `.SYNOPSIS` block to the console. It's a no-op on PowerShell 7+.

**What it does:**

1. Downloads the latest `xray.exe` from [GitHub releases](https://github.com/pustynsky/xray/releases) to `%LOCALAPPDATA%\xray\`
2. Scans the target repository and detects file extensions (shows the top 20, selects frequent extensions, and retains detected structural files below the normal threshold)
3. With `-UserMcp`, merges a personal registration into each selected client and writes a profile for the target workspace under the installation directory. Repository MCP files remain untouched unless an explicit, eligible migration is requested. See [personal config locations](#personal-mcp-with-workspace-profiles). Without `-UserMcp`, creates local `.vscode/mcp.json` and `.github/mcp.json` instead. Roo Code (`.roo/mcp.json`) is not written.
4. In workspace mode, keeps generated configs and backups local through Git's `info/exclude`, resolved with `git rev-parse --git-path info/exclude` for ordinary clones and worktrees. If repository rules re-include a config, setup creates a narrow, untracked per-directory ignore helper. The shared `.gitignore` is never modified.
5. Offers persistent Copilot CLI folder trust interactively. Enter means Yes. Existing trust and unrelated settings are preserved; `COPILOT_HOME` overrides the default home directory. Non-interactive runs and `-Force` skip granting trust.
6. In workspace mode, if a root `.mcp.json` exists, creates a local `copilot-xray.cmd` in the repository root. The launcher explicitly loads `.github/mcp.json` alongside the root servers; the root config remains untouched. Personal mode uses the native launcher without this wrapper.

The CLI definition enables all advertised Xray tools with `tools: ["*"]`. This is separate from CLI tool approval permissions. The VS Code definition has no `tools` field.

**Options:**

```powershell
# Interactive mode (prompts for repo path)
.\scripts\setup-xray.ps1 -UserMcp

# Skip download if xray.exe is already installed
.\scripts\setup-xray.ps1 -RepoPath C:\Repos\MyProject -UserMcp -SkipDownload

# Custom install location
.\scripts\setup-xray.ps1 -RepoPath C:\Repos\MyProject -UserMcp -InstallDir C:\Tools

# Update personal setup non-interactively, without granting trust or migration
.\scripts\setup-xray.ps1 -RepoPath C:\Repos\MyProject -UserMcp -Force

# Use existing xray from a specific location
.\scripts\setup-xray.ps1 -RepoPath C:\Repos\MyProject -UserMcp -InstallDir "$HOME\.cargo\bin" -SkipDownload
```

After setup, **reopen the repo folder in VS Code** to activate the MCP server.

> **Cline users:** the script creates a config for Copilot by default. For Cline, see [Section 3c](#3c-cline-vs-code-extension--global-config-with-workspace-auto-detection) below for the global config format.
>
> **Roo Code users:** the `.roo/mcp.json` install path is disabled. `-EnableRoo` is accepted with a warning but does nothing. Use the manual Roo example below; its format differs from the CLI definition.

---

## Make Xray preferred for code discovery

MCP configuration makes tools available; it does not guarantee which tools an
agent selects. Xray already sends tool-selection instructions during MCP
initialization and reminders in responses. Add persistent client instructions
if you want to explicitly choose Xray-first discovery across sessions.

This is a manual, optional step. The setup script does not create or modify
agent instruction files. Folder trust and tool approval are separate settings;
neither establishes a tool preference.

### 1. Try it in the current chat

With Xray connected to the intended repository, send:

```text
Use Xray first for code discovery in this workspace: file lookup, content
search, symbol exploration, source reading, and caller/callee navigation.
If Xray is unavailable or cannot cover the operation, briefly explain why
before using an alternative. Keep existing editing, build, and test workflows.
```

This requests a preference for the current conversation. It does not save
instructions or guarantee that a new session or subagent inherits them.

### 2. Save the preference in your client's instructions

Start with repository scope. Choose one instruction format supported by the
client and agent harness you actually use:

| Client | Where to put the instruction block |
|---|---|
| VS Code GitHub Copilot | Append to `.github/copilot-instructions.md` at the repository root. Check that the selected harness loads it; discovery rules vary by harness. |
| GitHub Copilot CLI | Append to the repository's `.github/copilot-instructions.md` and start a new session in that repository. |
| Visual Studio GitHub Copilot | Append to `.github/copilot-instructions.md`. Enable custom instruction loading under **Tools > Options > GitHub > Copilot > Copilot Chat**; the exact settings layout varies by version. MCP connection setup is separate from this instruction step. |
| Other MCP clients | Use the client's documented persistent instruction mechanism. Use a root `AGENTS.md` only if that client supports it. |

See the official [VS Code custom instructions](https://code.visualstudio.com/docs/agent-customization/custom-instructions)
and [Visual Studio custom instructions](https://learn.microsoft.com/en-us/visualstudio/ide/copilot-chat-context)
documentation for client settings and discovery details.

Preserve existing instructions and reconcile conflicting tool preferences
before appending the block. Do not create duplicate copies in several formats
unless your clients require them. Repository instruction files may be tracked:
review the change before sharing it with your team. For a personal-only
preference, use your client's supported user-level instructions instead.
User-level instructions can affect other projects, so keep the workspace
condition in the block.

Copy this block into the chosen instruction file:

```markdown
<!-- xray-discovery-preference:start -->
## Code discovery with Xray

When Xray MCP is connected and serves the current workspace, use its tools
before built-in equivalents for code discovery:

- Use `xray_fast` for file and directory lookup.
- Use `xray_grep` for content search and matching-line context.
- Use `xray_definitions` for supported symbols, module structure, and source
  bodies. Use `includeBody=true` when reading a body.
- Use `xray_callers` for supported caller/callee navigation.

Respect the server's workspace scope, indexed extensions, and language support.
Use built-in alternatives when Xray is unavailable, the target is outside its
coverage, or the operation is unsupported. Briefly state the reason before
falling back. Do not bypass content exclusions or access restrictions.

This preference covers discovery only. Keep existing editing, build, and test
workflows. When delegating code discovery, include this preference and its
workspace scope in the delegated task rather than assuming inheritance.
<!-- xray-discovery-preference:end -->
```

The markers make the block easy to find and remove; they have no special meaning
to the client. This block does not change tool permissions or server-side
instructions, which also describe editing and Git tools.

### 3. Verify actual tool selection

Start a new chat or CLI session so the client loads the saved instructions.
Check that Xray is connected to the intended repository and that the instruction
file is loaded:

- **Copilot CLI:** run `/instructions` to list the instruction files discovered
  for the session.
- **VS Code Copilot:** check the response's **References** for applied
  instructions. Use **Chat: Open Customizations** to inspect instructions
  available to the selected harness.
- **Visual Studio Copilot:** check the response's **References** for applied
  repository instructions.

Discovering an instruction file does not prove the agent followed it. Verify
the tool calls separately.

Ask ordinary questions without naming Xray or prescribing a tool. Replace the
examples with files and symbols that exist in your repository:

| Request | Expected discovery calls |
|---|---|
| "Find files whose names contain OrderService." | `xray_fast` |
| "Find occurrences of HttpClient and show the surrounding lines." | `xray_grep` with `showLines=true` |
| "Show the body of OrderService.Submit and find its callers." | `xray_definitions` with `includeBody=true`, then `xray_callers`, where supported |

Inspect the actual tool-call trace, not just the agent's claim that it used Xray.
An explicit request such as "Use xray_grep" checks tool availability, not whether
the agent prefers it. Repeat a request in another fresh session to check
persistence. If discovery is delegated, check the subagent's calls as well.

Also check fallback with a permitted, non-sensitive target outside Xray's
coverage, or in a session with Xray disconnected. The agent should explain the
limitation before using an available alternative, not claim that an unavailable
index proves there are no matches.

Instructions guide model behavior; they do not enforce exclusive use. Strict
Xray-only operation requires client-side tool restrictions or enforcement
supported by the orchestrator. Neither this block nor MCP instructions override
higher-priority host instructions or security policies.

### Remove the preference

Delete only the block between `xray-discovery-preference:start` and
`xray-discovery-preference:end`, including the markers, from the instruction
file you chose. Preserve unrelated instructions, then start a new session.
Xray remains connected and continues to send its own MCP guidance. Removing this
block removes the saved user preference; it does not disable the server.

---

## Local Source Deployment

Use this after changing source in a local clone. It builds and deploys the binary only; run `setup-xray.ps1` separately to configure an MCP client or target repository.

```powershell
.\scripts\install-local.ps1
```

The script performs a locked release build, terminates all running `xray.exe` processes, verifies the staged binary, retries transient deployment locks, deploys to `%LOCALAPPDATA%\xray\xray.exe`, and verifies the installed hash and version. Restart the MCP host after it completes.

---

## Personal MCP with workspace profiles

This mode requires an executable that supports `xray serve-workspace`. Setup
checks that command before writing a profile or personal MCP registration.
An older release binary is rejected explicitly; a newer installer alone is
not enough.

Run once to register Xray with your clients. You can configure additional
workspaces with the installer, using the same installation directory, or use
the [first-use setup](#first-use-setup-for-an-unregistered-workspace) below:

```powershell
.\scripts\setup-xray.ps1 -RepoPath C:\Repos\MyProject -UserMcp
.\scripts\setup-xray.ps1 -RepoPath C:\Repos\OtherProject -UserMcp -Extensions rs,md
```

Setup merges one `xray` registration into each selected client's personal config.
Other servers and settings are preserved. The registration runs
`xray serve-workspace --profiles <InstallDir>\workspaces`, not a PowerShell
dispatcher or `copilot-xray.cmd`.

| Configuration | Default location |
|---|---|
| Copilot CLI and SDK Agent Host | `%USERPROFILE%\.copilot\mcp-config.json`, or `$COPILOT_HOME\mcp-config.json` when set |
| VS Code default profile | `%APPDATA%\Code\User\mcp.json` |
| VS Code named profile | `%APPDATA%\Code\User\profiles\<id>\mcp.json` |
| Workspace-specific Xray settings | `<InstallDir>\workspaces\<workspace-id>\config.json` |

`InstallDir` defaults to `%LOCALAPPDATA%\xray`. The workspace ID combines a
readable version of the normalized absolute path with the first 12 characters
of its SHA256. For example, `C:\Repos\MyProject` uses
`workspaces\c_repos_myproject-22bf3ee8f773\config.json`. Non-alphanumeric
characters become underscores, and the readable prefix is limited to 64
characters. The hash distinguishes paths with the same readable prefix.
Neither profiles nor personal client configs may be stored inside the
repository in this mode.

On the next `-UserMcp` setup for a workspace, the installer renames its old
hash-only directory after client and executable preflight succeeds. The
configuration, backup, and other directory contents move together; profiles
for other workspaces are left alone. This rename does not require
`-MigrateLegacy`, which controls removal of old workspace MCP registrations.
As with any repeat setup, the selected profile is then configured from the
current setup options. `-Restore` also migrates the directory; uninstall
can remove an old profile directly, and `-Uninstall -DryRun` never renames it.
Conflicting profiles or a profile belonging to a different root are refused
without overwriting them.

`-Restore` requires a valid backup for the selected workspace, but can recover a
malformed or missing current profile. Uninstall and dry-run warn about malformed
profile JSON and can remove or report those files without parsing them
successfully. A malformed backup does not block ordinary setup; it is not used
as the source of the new settings. Valid JSON that names a different workspace
is still refused in every mode, and filesystem read errors remain fatal.
Repeated validation reports each unchanged malformed file only once per setup
run. Ordinary setup refuses a malformed current profile without replacing its
backup; use `-Restore` with a valid matching backup to recover it.

For VS Code, setup resolves folder-to-profile associations in the standard
user-data directory and honors profiles that inherit the default MCP config.
Portable installations use `$VSCODE_PORTABLE\user-data\User`. For a custom
user-data directory, another VS Code edition, a saved multi-root workspace,
or a profile not identified by that association, open **MCP: Open User
Configuration** in the intended window and supply its exact path:

```powershell
.\scripts\setup-xray.ps1 -RepoPath C:\Repos\MyProject -UserMcp `
    -VSCodeMcpPath 'C:\Users\you\AppData\Roaming\Code\User\profiles\<id>\mcp.json'
```

`-EnableCopilotCli` selects only the personal CLI/SDK registration.
`-EnableVSCode` also configures CLI/SDK, because Agent Host uses that registration
even when its chat is displayed inside VS Code. Without either switch, both
registrations are configured. Repeat setup for another VS Code profile if
needed; workspace settings stay in the same shared profile directory.

Existing MCP configuration files that are empty or contain only whitespace are
treated as empty objects with a warning. Setup preserves their original contents
in a `.bak` file before writing a registration; workspace `-Restore` can restore
that empty content exactly. `-PlanOnly` does not write configs or backups.
Nonempty malformed JSON is still rejected without overwriting it. Other JSON
files, including workspace profiles, Copilot trust settings, and VS Code
profile-association state, retain their existing strict validation.

Each Xray profile contains the workspace root and ordinary `serve` arguments:

```json
{
  "version": 1,
  "workspaceRoot": "C:\\Repos\\MyProject",
  "args": ["--ext", "cs,ts,md", "--watch", "--definitions", "--debug-log"]
}
```

Xray selects the nearest registered ancestor of its actual launch directory.
Personal registrations contain no `cwd` or unresolved workspace variables, so
VS Code can forward them to the Copilot harness. CLI/SDK sessions launch MCP
in their session working directory. If no profile matches the launch directory,
Xray asks clients advertising MCP roots for `roots/list` after initialization.
Exactly one file root is required. It selects an installed profile or offers
first-use setup for an unregistered workspace. This
also supports ordinary VS Code launching a user MCP server from the home
directory. No backend or indexes start before workspace selection.
Launching from a workspace subdirectory selects the same profile.
Multiple roots during discovery, duplicate canonical roots, malformed profiles,
or invalid arguments fail explicitly. Xray does not
fall back to indexing an arbitrary host directory. Profiles cannot override
`--dir`, select `--standalone`, or run an internal backend directly.

The selected root is passed explicitly to the existing shared backend.
Compatible sessions share indexes and a watcher, but keep separate MCP proxies.
Three active workspaces with five sessions each use 15 proxies and 3 backends.
Different workspace profiles may use different extensions and settings.
Configuration conflicts within one active workspace still fail explicitly.

### First-use setup for an unregistered workspace

With a personal registration, opening another repository no longer requires
running the installer first. This requires an executable with first-use setup
support; updating the installer alone does not update an already running MCP
server.

1. Xray uses exactly one client-provided MCP root. If the client does not support
   roots, its launch directory must be inside a Git workspace; Xray finds the
   nearest ancestor containing a `.git` directory or worktree file. An unrelated
   launch directory, such as the home directory, is not scanned automatically.
   Before initialization, optional client probes such as `server/discover`
   receive JSON-RPC `Method not found` and pings are answered without ending
   the connection or starting workspace discovery.
2. Until configured, `tools/list` includes `xray_setup` alongside the ordinary
   tools. Listing tools does not scan files or start a backend. The first tool
   call scans file names and proposes extensions. Search/edit calls return
   `isError: true` with `XRAY_SETUP_REQUIRED` instead of empty search results.
3. The agent must show the workspace path and extension proposal to the user and
   ask for explicit approval. `xray_setup` with no arguments returns
   `status: "confirmation_required"` and a `proposalId`. Declining or closing
   the session leaves profiles and indexes unchanged.
4. Only after approval, call `xray_setup` with `confirm: true` and that
   `proposalId`. Optional `extensions` selects from the detected extensions.
   If no extensions meet the normal installer threshold, the user must choose
   explicitly. Missing/stale proposals, invalid selections, and scan errors
   return tool errors without starting indexing.
5. Confirmation atomically creates the ordinary version-1 workspace profile
   outside the repository with `--watch --definitions --debug-log`. Existing
   profiles are never overwritten. Xray reports `status: "indexing"`, announces
   a tool-list change, and hands the same MCP connection to the shared backend.
   Refreshing the tool list removes `xray_setup`; subsequent sessions use the
   saved profile without asking again.
6. **Wait before retrying the original request.** Poll `xray_info` until no
   `indexes[]` entry has a `status` field. `"building"` means wait; `"failed"`
   is an error and includes recovery guidance, not permission to query partial
   indexes. Ordinary search readiness gates remain in force.

Detection uses the installer's known extensions, case-insensitive directory
pruning, `max(5, ceil(totalDetectedFiles * 0.005))` threshold, and structural-file
exceptions. It does not follow symlinks/junctions or read file contents. Counts
are estimates: actual indexing retains its normal ignore rules. Regression
tests keep the runtime detection lists and threshold in sync with the installer.
The proposal is reused for blocked tool calls; calling `xray_setup` without
confirmation explicitly refreshes it. Git workspaces use the installer's
`git rev-parse --show-toplevel` path for the profile name and stored root,
preserving drive/junction aliases; canonical paths are used only for safety and
workspace comparisons. Dot-prefixed file extensions follow the installer's
filename rules too.
The confirmation rechecks the proposal; changed file counts require a fresh
proposal and approval. A workspace-root change during setup requires reconnecting.

This two-call confirmation works without MCP interactive-form support. It
does not grant client folder trust, change MCP registrations, migrate legacy
configs, or replace the executable; use the installer for those operations and
for deliberately custom extension scopes not detected by first-use setup.

### Consistent Git environment across MCP hosts

Both personal and workspace-local setup write the same numbered Git overrides
into each selected Xray registration's `env`:

| Git setting | Value | Effect |
|---|---|---|
| `safe.bareRepository` | `explicit` | Bare repositories require an explicit `--git-dir` or `GIT_DIR`; ordinary working checkouts are unaffected. |
| `credential.interactive` | `never` | Git Credential Manager can use cached credentials but cannot prompt for authentication. This is a helper-specific setting, not a universal prompt switch. |
| `core.fsmonitor` | `false` | Git does not use its filesystem monitor or configured fsmonitor hook. Xray's own watcher is unaffected. |

`GIT_CONFIG_COUNT=3` counts these key/value pairs, numbered from zero. The
settings apply to Xray and its child Git processes; setup does not change the
global Git config or other tools' environments. Explicit values prevent
different host-injected overrides from causing `Workspace backend configuration
differs` when VS Code and Copilot CLI/SDK connect to the same backend.

Repeat setup upgrades existing entries, including with `-PreserveSettings` and
bulk setup. Other `env` variables stay with their original client. Additional
numbered Git overrides keep their order, repeated keys and empty values, and
are copied to selected clients that have none. Setup updates the count rather
than truncating them. If selected clients have different additional override
lists, or an explicit setting conflicts with a default above, setup stops
before writing profiles or MCP configs and reports the conflicting location
without printing values. Align those overrides and retry; `-Force` does not
override this check. Malformed counts, incomplete pairs and invalid Git keys are
also refused. Bulk migration accepts the generated workspace defaults; custom
workspace environments still require separate review before promotion to shared
personal registrations.
Other Git environment variables are preserved, not normalized.

After an update, stop and restart **all Xray MCP connections** for the workspace,
not just the failed chat. Verify a real Xray tool call from each host while both
are connected. An active backend keeps its original environment until replaced.

### Migrating and removing personal setup

Workspace setup and workspace `-Restore` check the personal Copilot CLI/SDK
config and, when VS Code is selected, the active VS Code profile's MCP config
before writing files. If either contains `xray`, they stop with instructions
to use `-UserMcp` and, when migration is needed, `-MigrateLegacy`. `-Force`
does not bypass this check. This prevents an ordinary reinstall or a restored
backup from reintroducing a workspace entry that overrides personal setup.
CLI-only setup does not read unrelated VS Code profile settings. Workspace
uninstall remains available and preserves active personal profiles and their
shared executable.

`-Restore` and `-Uninstall` are mutually exclusive in both workspace and personal
modes, including with `-DryRun`. Passing both stops setup before any file changes.

A workspace-level `xray` entry can override the personal registration. Setup
therefore refuses to proceed while one exists unless you pass
`-UserMcp -MigrateLegacy`. Entries using this installation's executable in
untracked configs can be removed. A recognized local `xray-mcp` filter
overlay in the tracked root config can also be removed, but only when
removing its injected line reproduces the Git index JSON exactly. Every
other byte of the working file is preserved, and the index is not written.
This cleanup requires an owned local attributes rule, a single worktree,
and no skip-worktree or assume-unchanged flags. Other local changes or
flags require separate cleanup rather than being discarded.

Migration also removes legacy filter metadata when the workspace file has no
`xray` entry or is missing. This still requires migration consent, a single
worktree, and no legacy index flags; an unchanged or missing config is not
written. Before removing an untracked entry, setup rechecks its ownership,
the original file text, and Git tracking. Concurrent changes stop migration
instead of deleting a replacement entry or overwriting another server.

Xray entries actually present in the index and tracked backups are never
migrated, even with `-Force`; those require a repository-owner change.
The managed old CLI launcher
is removed after the new registrations succeed.

Existing unmanaged personal `xray` entries require replacement consent or
`-Force`. Backups are preserved, and unchanged reruns do not rewrite files.

```powershell
.\scripts\setup-xray.ps1 -RepoPath C:\Repos\MyProject -UserMcp -MigrateLegacy
.\scripts\setup-xray.ps1 -RepoPath C:\Repos\MyProject -UserMcp -Restore
.\scripts\setup-xray.ps1 -RepoPath C:\Repos\MyProject -UserMcp -Uninstall -DryRun
.\scripts\setup-xray.ps1 -RepoPath C:\Repos\MyProject -UserMcp -Uninstall
```

`-Restore` restores only that workspace's profile backup, not the shared client
registrations. Uninstall removes the selected workspace profile. While other
profiles remain, it keeps the shared registrations. After the last profile,
it removes matching managed registrations from the selected personal configs.
Unmanaged entries and personal config backups remain. Concurrent edits to a
personal config stop entry removal rather than deleting a replacement entry or
overwriting another server. The executable is kept, because other VS Code
profiles or clients may still reference it.

Restart affected MCP connections or open a fresh chat after setup. Verify a
real `xray_info` call reports the intended root, wait for definition indexing
to finish, then read a known symbol with `xray_definitions`. A config entry,
a running process, or cached tool names alone does not establish that the
current chat is connected.

## Setup across a repository directory

Use [setup-xray-repos.ps1](../scripts/setup-xray-repos.ps1) with the adjacent
[setup-xray.ps1](../scripts/setup-xray.ps1) from the same checkout or download.
The bulk script reuses the installer's personal MCP setup and legacy migration
checks. It does not install a separate executable per repository.

Use the default mode after upgrading Xray or moving existing checkouts from
workspace-local MCP entries to personal registrations and workspace profiles.
It leaves repositories without Xray unconfigured. Use `-IncludeNewRepos` when
you also want to enroll other discovered checkouts, such as on a new development
machine. Use the single-repository script instead when only one checkout needs
setup.

```powershell
# Inspect the plan without writes, downloads, scans of source extensions, or process stops.
.\scripts\setup-xray-repos.ps1 -Root C:\Repos -DryRun

# Update the shared executable once and migrate only previously configured repositories.
.\scripts\setup-xray-repos.ps1 -Root C:\Repos

# Also create profiles for repositories without Xray.
.\scripts\setup-xray-repos.ps1 -Root C:\Repos -IncludeNewRepos -DryRun
.\scripts\setup-xray-repos.ps1 -Root C:\Repos -IncludeNewRepos

# Skip temporary build trees without entering their contents.
.\scripts\setup-xray-repos.ps1 -Root C:\Repos -ExcludeDirectory '*.obj.temp' -DryRun

# Keep the installed executable, approve eligible migration without prompting.
.\scripts\setup-xray-repos.ps1 -Root C:\Repos -SkipDownload -Force
```

The plan shows each checkout's source, action, extensions, and conflicts.
Before the plan, setup reports directory-discovery progress with the current
path and directory/repository counters. Configuration checks and application
show the current repository and its position in that phase. Plain-text phase
and repository messages remain visible when the host does not render progress
bars. Progress is cleared when a phase finishes or setup exits.
Existing profiles and eligible legacy workspace MCP entries count as configured.
New repositories are skipped unless `-IncludeNewRepos` is set. For new repositories,
the installer detects extensions, or `-Extensions rs,md` supplies an explicit list.
That option does not override existing repository settings.
If a new repository has too few files to meet the installer's existing detection
threshold, setup reports the missing selection and requests `-Extensions`.

Discovery checks at most five directory levels below `-Root`, counting the root
as depth zero, and recognizes both normal checkouts and Git worktree files.
For `-Root C:\Repos`, a checkout at `C:\Repos\a\b\c\d\repo` is included; one at
`C:\Repos\a\b\c\d\e\repo` is not. Directories at depth five are checked for Git
metadata, but their children are not listed. To set up a deeper checkout, pass
it or a closer parent as `-Root`. Discovery stops at each checkout, so nested
repositories inside a checkout are not discovered. Dependency/build directories
and reparse points are skipped; paths outside `-Root` are not enrolled.
`-ExcludeDirectory` adds case-insensitive directory-name wildcard masks, for
example `-ExcludeDirectory '*.obj.temp','scratch'`. Matching child trees are
skipped before listing their contents or checking repositories inside them.
The masks apply at every depth below `-Root`, not to the explicitly selected
root itself, and accept names/masks rather than paths. Without this option,
the five-level discovery limit and built-in dependency/build-directory exclusions
still apply.
Malformed masks fail parameter validation before discovery. For a literal name
containing wildcard characters, use
`[System.Management.Automation.WildcardPattern]::Escape('cache[1]')`.

Supported existing serve arguments are preserved, including watcher/definitions,
metrics, logging, response limits and rescan settings. Extension case/order and
argument order are normalized. Different settings across clients, unknown arguments,
legacy command environments or working directories, malformed profiles, and
foreign personal registrations are reported as conflicts instead of guessed.
Tracked legacy entries retain the single-repository installer's protection.
Eligible repositories can still proceed; any conflict or failed setup makes the
batch exit nonzero. Completed repositories are not rolled back if a later one fails.
The batch stops if its first binary preparation fails rather than retrying the
download for every repository.

**The executable is shared by all registered workspaces**, including those outside
`-Root`. By default the first selected setup downloads the latest published release;
the rest reuse it. Use `-SkipDownload` to keep a local/custom executable.
`-Force` approves the migration plan but does not grant permission to stop processes.
Close Xray connections before updating, or explicitly pass `-KillRunning` to permit
stopping processes using that executable. Other executable paths are not stopped.
Client/UI enablement is not changed; existing managed registration fields such as
tool restrictions and environment overrides are retained.

`-DryRun` performs only discovery and read-only preflight, including when combined
with `-IncludeNewRepos` or `-KillRunning`. It does not create installation directories
or rename old profiles. Conflicts still produce a nonzero exit code.
`-InstallDir` and `-VSCodeMcpPath` can select nondefault personal locations; without
the latter, the installer resolves the VS Code profile separately for each checkout.

## Local MCP configuration and legacy migration

### Configuration and Git protection

CLI uses `mcpServers.xray` in `.github/mcp.json`, with `type: "stdio"` and
`tools: ["*"]`. VS Code uses `servers.xray` in `.vscode/mcp.json`, with the same
type, executable and arguments, plus the informational `"//"` string property.
The VS Code entry has no `tools` field.

Setup rebuilds only the Xray definition. Other servers and root settings remain.
The installer owns `command` and `args`; manual extra launch flags are replaced
on rerun. Invalid JSON, an incompatible container, or nesting beyond the
supported serialization depth of 100 is reported and left untouched, including
any existing backup. Use JSON rather than JSONC for consistent behavior on PowerShell 5.1
and 7.

Tracked target configs or backups are skipped, even with `-Force`.
`info/exclude` does not protect tracked files, and setup never untracks them.
If any selected client cannot be configured, the summary reports an incomplete
setup and exits nonzero. Successfully configured clients remain available.

The local ignore helper is needed when a higher-priority repository rule such
as `!**/.vscode/mcp.json` overrides a per-file exclude. Setup verifies both the
config and helper are ignored; it refuses a tracked helper or ineffective rule
instead of writing an unprotected config. New helper rules are anchored to that
directory, so they do not hide unrelated nested files with the same name.

### Copilot CLI trust

Workspace MCP discovery requires folder trust. Setup checks `trustedFolders`
in `$HOME\.copilot\config.json`, or under `COPILOT_HOME` when set. Existing trust,
including a trusted parent directory, needs no prompt. Otherwise interactive
setup asks with Yes as the default; declining leaves the config unchanged.
Non-interactive setup never grants trust, including with `-Force`.

Copilot-generated leading `//` comment headers are supported on PowerShell 5.1
and 7. An updated config is written as JSON without the header; the backup
retains the original comments.

Changes preserve unrelated settings, create a backup of an existing config,
and use an atomic write with a concurrent-change check. Malformed JSON or an
invalid trust list is reported without overwriting it or logging credentials.
Trust failure does not fail the MCP installation; the summary reports it
separately. This is not VS Code Workspace Trust or Git `safe.directory`.

Verify from the target repository:

```powershell
copilot mcp list
copilot mcp get xray
```

### Local CLI launcher when a root config exists

Copilot CLI 1.0.95 loads the root `.mcp.json` instead of `.github/mcp.json`
when both exist. It does not merge the two files, even when their server names
are different. Setup therefore creates `copilot-xray.cmd` in the repository
root when a root `.mcp.json` remains after any authorized migration.

```powershell
.\copilot-xray.cmd
.\copilot-xray.cmd --resume
```

Verify inside the launched session with `/mcp list` or `/mcp show xray`.
In CLI 1.0.95, the terminal subcommands `copilot mcp list` and `copilot mcp get`
do not include servers supplied through the session-only
`--additional-mcp-config` option, even when invoked through the launcher.

The launcher forwards arguments to Copilot, returns its exit code, and finds
`.github/mcp.json` relative to its own location. It does not embed a machine
or drive path. It passes `-C` to run the Copilot session from the repository
root without changing the caller's directory. This requires a CLI version
that supports `-C`, including the verified version 1.0.95.

Setup verifies that Git ignores the launcher before writing it. A tracked
or unrecognized launcher is never overwritten. If repository rules prevent
excluding this root file, setup leaves it unwritten and reports an incomplete
installation rather than changing the shared `.gitignore`. The summary also
shows the explicit fallback command:

```powershell
copilot --additional-mcp-config '@.\.github\mcp.json'
```

Without a root `.mcp.json`, ordinary `copilot` discovers `.github/mcp.json`
and no launcher is needed. A later setup removes a managed launcher if the
root config is gone. Selecting only VS Code does not create or remove it.

### Explicit legacy migration

Ordinary setup leaves the root `.mcp.json` untouched. It detects root Xray
entries, `_xrayMcpMarker`, old filters, attributes, filter directories, and
index flags. A root definition can override the new CLI entry, so leaving
legacy state behind produces a warning and an incomplete setup result.

Interactive setup asks before cleanup, with No as the default. Automation must
authorize it explicitly:

```powershell
.\scripts\setup-xray.ps1 -RepoPath C:\Repos\MyProject -MigrateLegacy -Force
```

`-MigrateLegacy` also authorizes removing a manually configured root server
named `xray`. Read the reported plan before granting consent. `-Force` alone
does not authorize root edits or clearing index flags.

After the selected new configs are ready, migration backs up the legacy config,
removes only the old Xray entry, clears authorized index flags, and removes
the corresponding filter registration, attributes and directory. Other
servers, settings and attributes are preserved. The old single-line snapshot
form is removed without reformatting the upstream config when possible.
The script never restores the whole root file from `HEAD` or an old backup.

New setup supports Git worktrees. **Legacy filter removal is refused while
multiple worktrees share its metadata.** Coordinate cleanup in a single-worktree
clone before retrying; setup does not edit other worktrees or tear down a filter
they may still depend on. Cleanup failures are reported without claiming a
successful migration.

`-GitVisibility Visible` and `Hidden` are deprecated aliases for the same
local-only setup, accepted with a warning. Neither recreates the old mechanism.
The [retired filter design](mcp-filter-design.md) is kept as historical context.

### Restore and uninstall

`-Restore` restores eligible local CLI and VS Code backups, not the root config.
Unchanged reruns do not rewrite configs or refresh backups.
Restore removes the managed local launcher if the restored CLI config has no
Xray entry or the root `.mcp.json` is gone. If launcher cleanup fails, eligible
CLI and VS Code backups are still restored; setup reports the cleanup failure
and exits nonzero.

```powershell
.\scripts\setup-xray.ps1 -RepoPath C:\Repos\MyProject -Restore
.\scripts\setup-xray.ps1 -RepoPath C:\Repos\MyProject -Uninstall -DryRun
.\scripts\setup-xray.ps1 -RepoPath C:\Repos\MyProject -Uninstall -KeepBinary
```

Uninstall removes local Xray entries, preserves other servers, and deletes
an otherwise empty generated config and the managed, untracked CLI launcher.
Git worktrees share `info/exclude`. Uninstall removes each workspace config
or launcher rule only when that path is absent from every registered worktree.
When the main checkout is cleaned first and a linked checkout still uses the
rule, setup leaves a temporary comment in `info/exclude` with a hash of the
main checkout path. This lets the last linked checkout verify the main path
before removing the rule and comment. Without that confirmation (for example,
after a linked-only install), the rule stays. If `git worktree list` shows
the real main checkout and you also want to uninstall Xray there, retry
`-Uninstall -KeepBinary` from that checkout.
If a worktree is unavailable, Git lists only its metadata directory (for
example, for a submodule), or Git rejects `worktree list --porcelain -z`,
setup warns and keeps the rule. Retry after restoring access or upgrading Git.
If Git does not list the actual checkout, retrying will not clear the rule.
Leave it in place or remove that exact line manually from `info/exclude`
only after verifying that no checkout still needs it.
If an earlier uninstall exposed a sibling's
configs, rerun workspace setup in that sibling before staging changes.
Dry runs leave the launcher unchanged. `-KeepBinary` retains the executable;
`-KeepBackups` retains local backups. Existing configs with other servers stay
locally excluded. If a config changes during uninstall, setup refuses to delete
or overwrite it and retains the backup. Directory-local ignore helpers remain
in place so existing unrelated rules are preserved.
It does not revoke Copilot trust or modify Roo/global configs.
Legacy cleanup during uninstall still requires migration consent:

```powershell
.\scripts\setup-xray.ps1 -RepoPath C:\Repos\MyProject -Uninstall -MigrateLegacy -KeepBinary
```

### Regression tests

[test-mcp-setup.ps1](../scripts/test-mcp-setup.ps1) exercises local configs,
Git ignore precedence, tracked and malformed inputs, atomic writes, trust,
worktrees, standalone execution and explicit legacy cleanup in isolated
temporary directories. It never modifies actual user or repository configs.
[Extension](../scripts/test-detect-extensions.ps1) and
[dependency](../scripts/test-setup-dependencies.ps1) regression tests remain.
[Bulk setup tests](../scripts/test-setup-xray-repos.ps1) cover discovery, worktrees,
preserved settings, conflicts, no-write dry runs, one-time download dispatch and
explicit process-stop consent. They require a built executable via `-XrayBinary`.
CI runs these suites on Windows PowerShell 5.1 and PowerShell 7.

---

## Manual Setup

If you prefer to set things up by hand, or need to configure Cline, follow the steps below.

> **Platform note:** Pre-built releases are currently published for **Windows x64** only. For Linux / macOS, build from source — `cargo build --release` (see [Development guide](development.md#build-from-source)).

> **Tip — let the agent set it up for you:** once you have `xray.exe` on disk, you can also just open a chat in **GitHub Copilot Chat (agent mode)**, **Roo Code**, or **Cline** and ask:
> _"Install the xray MCP server for this workspace. Binary is at `C:\path\to\xray.exe`. I want extensions <list> indexed, with `--definitions` and `--watch` enabled."_
>
> The agent already knows the MCP config schema for its host (it edits `.vscode/mcp.json` / `.roo/mcp.json` / `cline_mcp_settings.json` itself) and will create or patch the file for you. Use this guide as a reference for the exact flags it should write.

---

### 1. Download the pre-built binary

1. Open the [GitHub releases page](https://github.com/pustynsky/xray/releases) — the newest build is always at the top. (Permalink to the latest: <https://github.com/pustynsky/xray/releases/latest>.)
2. Download `xray.exe`.
3. Move it to a stable location, for example:

   ```
   %LOCALAPPDATA%\Programs\xray\xray.exe
   ```

   (or any folder you control — just keep the path stable, MCP clients will reference it).

4. **(Recommended)** Add the folder to your `PATH` so MCP configs can use the bare command `xray` instead of an absolute path:

   ```powershell
   # PowerShell — user-scope PATH
   [Environment]::SetEnvironmentVariable(
     'Path',
     [Environment]::GetEnvironmentVariable('Path', 'User') + ';' + "$env:LOCALAPPDATA\Programs\xray",
     'User')
   ```

   Open a new terminal afterwards (existing shells won't see the change).

5. Verify the install:

   ```powershell
   xray --version
   ```

> **SmartScreen note:** Windows may flag an unsigned `.exe` on first launch ("Windows protected your PC"). Click **More info → Run anyway**, or right-click the file → **Properties → Unblock → Apply** before first run. In practice this prompt does not always appear.

---

## 2. About the indexes (you usually don't run anything here)

**Short version:** skip this section on first install. The MCP server (`xray serve`, configured in step 3) builds and maintains all indexes automatically. There is no separate "install index" step.

What actually happens when `xray serve --watch --definitions` starts the first time:

1. Server's MCP endpoint is up immediately and answers `initialize` / `tools/list`.
2. In the background it scans `--dir`, builds the file-list, content (inverted) and definitions (AST) indexes, and writes them to disk.
3. Until that finishes, search tools return a friendly _"Index is being built, please retry"_ message instead of erroring.
4. From then on, `--watch` keeps everything fresh on every file change (< 1 sec per change).

So step 3 below is all you need for a working MCP setup.

### Where indexes are stored

All indexes live under a single per-user directory:

```
%LOCALAPPDATA%\xray\
```

They are shared between the CLI and the MCP server, and keyed by workspace root — so multiple projects coexist without conflict. Files written there:

| File | Built by | Used by |
|---|---|---|
| `*.file-list` | `serve` (or `xray index`) | `xray_fast` |
| `*.word-search` | `serve` (or `xray content-index`) | `xray_grep` |
| `*.code-structure` | `serve --definitions` (or `xray def-index`) | `xray_definitions`, `xray_callers` |
| `*.git-history` | background, on `serve` start | `xray_git_*`, `xray_branch_status` |

All files are LZ4-compressed. Safe to delete the whole folder — indexes will rebuild on next `serve` start.

### How long the first build takes

| Project size | Cold first-build time (rough) |
| --- | --- |
| Small (≤ a few thousand files) | a few seconds |
| Medium (~10–20K files) | ~10–20 sec |
| Large (~50K+ files, e.g. ~48K C# files) | **~25–50 sec** combined (content + AST definitions), depending on CPU thread count (see [benchmarks.md](benchmarks.md#build-times-across-machines)) |

Subsequent `serve` starts load the cached indexes from disk in **0.7–1.6 sec**. Incremental updates (with `--watch`) are **< 1 sec per changed file**.

### Optional: pre-warm the indexes via CLI

If you really want the very first MCP query to hit a warm index (e.g. you're scripting CI / first-impression demo), you can build the indexes ahead of time with the CLI — they'll be loaded by `serve` instead of rebuilt:

```powershell
xray content-index -d C:\Projects\MyApp -e cs,sql,csproj,xml --respect-git-exclude
xray def-index     -d C:\Projects\MyApp -e cs,sql                --respect-git-exclude
```

`--respect-git-exclude` honours `.gitignore` / `.git/info/exclude` so build artefacts (`bin/`, `obj/`, `node_modules/`, etc.) are skipped. Recommended for any git-tracked project. Add the same flag to your `xray serve` args (Section 3) for consistency.

For normal interactive use this is unnecessary — just go to step 3 and let `serve` do it.

---

## 3. Configure your AI agent

`xray serve` speaks MCP over **stdio**, so any MCP-compatible client works. Below are the three configurations the project author actively uses.

In all examples (workspace-scoped configs):

- `command` is `xray` if the binary is on `PATH`, otherwise the full absolute path (e.g. `C:\\Users\\you\\.cargo\\bin\\xray.exe` for `cargo install`-based installs, or `%LOCALAPPDATA%\\Programs\\xray\\xray.exe` for the pre-built binary).
- `--dir C:\\Repos\\MyApp` — **workspace root**. Point this at the folder you want xray to index. For workspace-scoped configs (`.vscode/mcp.json`, `.roo/mcp.json`) this is just the absolute path of the repo. **You can omit `--dir`** for a *global* config (single MCP entry shared across many projects) — `xray serve` then auto-detects the workspace from the MCP client's working directory / `roots`. This is what the Cline section below uses.
- `--ext rs md ps1` (or `--ext rs,md,ps1`) — **file extensions to index**. List every extension you want searchable: source code (`cs`, `ts`, `rs`, `sql`, …) plus configuration / docs you want the agent to find (`csproj`, `xml`, `config`, `json`, `yml`, `md`, `txt`, `ps1`). Both space-separated and comma-separated forms work.
- `--definitions` — **important.** Enables AST-based definition + caller indexes. Without this, `xray_definitions`, `xray_callers`, `xray_reindex_definitions` are unavailable.
- `--watch` — **important.** Enables filesystem watcher for incremental updates. Without it, indexes go stale after every edit and you have to call `xray_reindex` manually.
- `--respect-git-exclude` — **recommended for git-tracked projects.** Skips files ignored by `.gitignore` / `.git/info/exclude` (build artefacts, `node_modules/`, etc.) so they don't bloat the index or pollute search results.
- (optional) `--metrics`, `--debug-log` — extra diagnostics; safe to leave off for normal use.

### 3a. VS Code — GitHub Copilot Chat (agent mode)

Copilot Chat reads MCP configuration from a workspace-scoped `.vscode/mcp.json`. The schema uses `servers` (not `mcpServers`).

Create `.vscode/mcp.json` in your repository root:

```json
{
  "servers": {
    "xray": {
      "type": "stdio",
      "command": "xray",
      "args": [
        "serve",
        "--dir",
        "C:\\Projects\\MyApp",
        "--ext",
        "cs,sql,csproj,xml,config,json,md",
        "--watch",
        "--definitions"
      ]
    }
  },
  "inputs": []
}
```

Then:

1. Reload VS Code (or run **MCP: List Servers → xray → Restart**).
2. Open Copilot Chat in **Agent** mode.
3. Verify: ask _"Use xray_grep to find files containing HttpClient"_.

> **Note on the Copilot CLI agent:** MCP configuration for the standalone `copilot-cli` agent is a separate flow and not covered here yet.

### 3b. Roo Code (VS Code extension) — per-project config

Roo supports both global and project-scoped MCP. Project-scoped lives at `.roo/mcp.json` in the workspace root and uses the `mcpServers` schema with `alwaysAllow`.

Create `.roo/mcp.json`:

```json
{
  "mcpServers": {
    "xray": {
      "command": "xray",
      "args": [
        "serve",
        "--dir",
        "C:\\Projects\\MyApp",
        "--ext",
        "cs,sql,csproj,xml,config,json,md",
        "--definitions",
        "--watch"
      ],
      "alwaysAllow": [
        "xray_grep",
        "xray_fast",
        "xray_definitions",
        "xray_callers",
        "xray_help",
        "xray_info",
        "xray_reindex",
        "xray_reindex_definitions",
        "xray_git_history",
        "xray_git_diff",
        "xray_git_authors",
        "xray_git_activity",
        "xray_git_blame",
        "xray_branch_status"
      ],
      "disabled": false
    }
  }
}
```

Roo Code panel → **MCP Servers → Edit Project MCP** opens this file. After saving, restart the server from the same panel.

> **Note on `xray_edit`:** the example above intentionally **omits** `xray_edit` from `alwaysAllow` so the agent has to ask before each file edit. This matches the safer default used by `setup-xray.ps1`. Add `"xray_edit"` to the list only if you want unattended edits.

### 3c. Cline (VS Code extension) — global config with workspace auto-detection

Cline does not currently expose per-workspace MCP config — there is only a single global file:

```
%APPDATA%\Code\User\globalStorage\saoudrizwan.claude-dev\settings\cline_mcp_settings.json
```

To make one entry work across all your projects, **omit `--dir`** and let `xray serve` auto-detect the workspace from the MCP client's working directory / roots. The agent will issue one or two extra calls on first use to resolve and bind the workspace, then cache it.

Open the file via Cline panel → **MCP Servers → Configure MCP Servers**, and add:

```json
{
  "mcpServers": {
    "xray": {
      "type": "stdio",
      "command": "xray",
      "args": [
        "serve",
        "--definitions",
        "--watch"
      ],
      "autoApprove": [
        "xray_grep",
        "xray_fast",
        "xray_definitions",
        "xray_callers",
        "xray_help",
        "xray_info",
        "xray_reindex",
        "xray_reindex_definitions",
        "xray_git_history",
        "xray_git_diff",
        "xray_git_authors",
        "xray_git_activity",
        "xray_git_blame",
        "xray_branch_status"
      ],
      "disabled": false,
      "timeout": 60
    }
  }
}
```

> Schema differences between Roo and Cline: Roo uses `alwaysAllow`, Cline uses `autoApprove`. Otherwise the server block is identical. As with the Roo example, `xray_edit` is intentionally omitted — add it only if you want unattended edits.

---

## 4. Verify the MCP server is working

Three quick checks — do them in order, stop at the first one that fails:

1. **Server registered & alive.** In VS Code: open Command Palette → **MCP: List Servers** → you should see `xray` listed with a green dot. In Roo / Cline: open the **MCP Servers** panel; `xray` should be listed with no error badge. If it's red, click into it and read the stderr — most failures are a wrong `command` path or a missing `--dir`.
2. **Tools are exposed.** Ask the agent in plain English:

   > _"List the MCP tools available from the xray server."_

   You should see `xray_grep`, `xray_fast`, `xray_definitions`, `xray_callers`, `xray_edit`, `xray_info`, `xray_help`, plus the `xray_git_*` family. If only some appear, you likely forgot `--definitions`.
3. **Indexes are built and queryable.** Ask:

   > _"Call xray_info and show me the indexes."_

   Expect a JSON summary listing file-list, content, and (with `--definitions`) definition indexes — with sizes, timestamps, and a `workspaceStatus: "resolved"` field. If you instead see _"Index is being built, please retry"_, that's expected on first run for a large repo (see _"How long the first build takes"_ above) — wait ~30 sec and ask again.

Then do one real query, e.g.:

> _"Use xray_grep to find files containing HttpClient."_

If it returns ranked file paths with line numbers and scores in < 1 sec, you're done.

---

## 5. Updating to a new version

The MCP server can [check for new stable releases in the background](mcp-guide.md#software-update-checks)
and suggest a trusted manual update-script link once per session. Check
`xray_info.softwareUpdate` for the result and `updateScriptUrl` for the script.
The MCP server does not download updates, execute scripts, or replace binaries.
Review and download the script yourself, then run it with `-UpdateOnly` and
`-GithubRepo owner/repo`. For custom installations, also supply `-InstallDir`
pointing to the directory containing the Xray executable used by MCP.
Updating may stop Xray MCP connections; reconnect afterward. Copilot chats are
not stopped. To disable checks, add
`"XRAY_CHECK_UPDATES": "0"` to the Xray MCP registration's `env` object and
reconnect the MCP server.

Set `"XRAY_UPDATE_REPOSITORY": "owner/repo"` in the same `env` object to change
the GitHub release source used by MCP checks and links. This setting is
independent of the installer's `-GithubRepo`, which selects its download source
and does not set the MCP update source. When changing repositories, set the MCP
environment value and pass the same repository to the manual update script.
`-UpdateOnly` does not rewrite MCP registrations. Manual execution remains subject to your
organization's Defender/ASR policy; the link is not a security-policy bypass.

Use `-UpdateOnly` to replace only the executable without prompts. To change
workspace settings as well, repeat setup in the mode you already use, or
explicitly migrate from workspace mode to personal mode:

| Situation | Action |
|---|---|
| Fresh personal installation | Run setup with `-RepoPath <repo> -UserMcp` |
| Existing personal installation | Repeat the same command, using the same `-InstallDir` and client selection |
| First migration from workspace setup | Add `-UserMcp -MigrateLegacy` |
| Keep legacy workspace mode | Omit `-UserMcp`; setup refuses if a relevant personal Xray registration exists |
| Replace only the executable | Run `setup-xray.ps1 -UpdateOnly`; configs and profiles are not changed |

### Fresh personal install or ordinary personal update

Use the current script from [Quick Setup](#quick-setup-recommended), or a local clone:

```powershell
.\scripts\setup-xray.ps1 -RepoPath C:\Repos\MyProject -UserMcp
```

Without `-SkipDownload`, setup downloads the latest release executable and applies
the selected workspace's settings. `-SkipDownload` does the opposite: it reuses the
installed executable and does not upgrade it. Personal mode needs a binary with
`serve-workspace` support; a newer script with an older executable is not enough.

Repeat setup once for each new workspace, using the same installation directory.
Updating the shared executable does not require re-registering every existing
workspace. Other workspace profiles remain in place. Re-running setup does
rebuild the selected workspace's profile from the current options and extension
selection; pass `-Extensions` explicitly to keep a particular extension list.

### First migration from workspace setup

```powershell
.\scripts\setup-xray.ps1 -RepoPath C:\Repos\MyProject -UserMcp -MigrateLegacy
```

Migration is a one-time, explicit cleanup, not part of every update. It removes
eligible owned workspace entries and recognized legacy filter metadata while
preserving other servers. Genuine tracked Xray entries require a repository-owner
change. `-Force` neither approves migration nor bypasses the mixed-scope guard.
See [migration safety rules](#migrating-and-removing-personal-setup).

### Binary-only update and restart

The default installed path is `%LOCALAPPDATA%\xray\xray.exe`. If you used
`-InstallDir`, update that installation instead. Check the `command` in your active
MCP registration rather than assuming another copy of Xray on `PATH` is the one
your client runs.

For an unattended binary-only update, use a local clone:

```powershell
.\scripts\setup-xray.ps1 -UpdateOnly

# If Xray is installed elsewhere:
.\scripts\setup-xray.ps1 -UpdateOnly -InstallDir C:\Tools\xray
```

Or download and run the current installer inline:

```powershell
& ([scriptblock]::Create((Invoke-WebRequest 'https://raw.githubusercontent.com/pustynsky/xray/main/scripts/setup-xray.ps1' -UseBasicParsing).Content)) -UpdateOnly
```

This mode always downloads the latest release, validates the executable, and
automatically terminates only Xray processes whose executable path matches the
installation being replaced. The download is validated before any process is
stopped. No `-RepoPath`, `-Force`, Git, or MCP configuration access is required.
It also works for a first binary-only install. `-GithubRepo` selects another
release repository. Do not combine it with `-SkipDownload`, `-Restore`,
`-Uninstall`, `-DryRun`, `-PlanOnly`, or `-PreserveSettings`.

Restart affected MCP connections after updating; stopped servers are not
restarted automatically. Workspace profiles, client registrations, trust, and
Git settings remain untouched.

For a manual update instead:

1. Stop the affected MCP connections through their clients and exit CLI sessions
   using that executable. It is shared across registered workspaces, and active
   proxies or backends can keep it locked. If a process remains, verify its full
   executable path and terminate only that specific PID. Do not stop every process
   named `xray` on the machine.
2. Download `xray.exe` from the intended [release](https://github.com/pustynsky/xray/releases/latest)
   and verify its SHA256 against the release notes or asset digest.
3. Replace the installed executable. For the default path:

   ```powershell
   Copy-Item -LiteralPath .\xray.exe -Destination "$env:LOCALAPPDATA\xray\xray.exe" -Force
   & "$env:LOCALAPPDATA\xray\xray.exe" --version
   ```

4. Restart the affected MCP connections or open a fresh chat. Verify that a real
   `xray_info` call reports the intended workspace, then read a known definition.

Use the same stop/restart procedure if ordinary setup reports that the binary is
in use. Replacing the executable alone preserves configs and profiles, but does
not remove legacy registrations or resolve personal/workspace duplicates.

---

## 6. Troubleshooting

| Symptom | Likely cause | Fix |
|---|---|---|
| Agent says "tool not available" / `xray_*` missing | MCP server didn't start, or config not reloaded | Restart the MCP server in the IDE; check the server's stderr in the MCP output panel |
| `xray.exe` not found | Bare `command: "xray"` but binary not on `PATH` | Either add to `PATH` and reopen the IDE, or use the full absolute path in `command` |
| `--dir` errors / "directory not found" | Path with single backslashes in JSON | Escape backslashes: `"C:\\Projects\\MyApp"` |
| Tools work but return stale results | Index out of date (e.g. branch switch without `--watch`) | Ask agent to call `xray_reindex` and `xray_reindex_definitions` |
| "Index is being built, please retry" persists | Very large repo on cold start | Pre-build with `xray content-index -d ... -e ...` once |
| Upgrade copy fails with "file in use" | MCP server still holds the binary | See step 5 — kill all `xray` processes first |
| SmartScreen blocks `xray.exe` on first run | Unsigned binary | Right-click the file → **Properties → Unblock**, or **More info → Run anyway** at the prompt |

---

## See also

- [Releases](https://github.com/pustynsky/xray/releases) — always the latest `xray.exe` at the top
- [MCP Server Guide](mcp-guide.md) — full tools API, response schemas, policy / hint fields
- [CLI Reference](cli-reference.md) — all commands and flags
- [Architecture](architecture.md) — index types, watcher, git cache
