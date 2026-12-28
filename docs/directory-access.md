# Agent-requested directory access

Outside Full auto, interactive parent sessions pause before accessing a grantable
external absolute path through native reads, edits, writes, searches, inspection,
data, document, language-server or debugger tools. This includes watch logs and
explicit Git, `bash` or `bg start` working directories. The popup names
the requested directory and the pending tool. **Yes** continues the original call;
**No** blocks it before it runs, including a multi-file write. No model retry or
`/add-dir` is needed. Ordinary action approvals remain separate from directory grants.

The agent can also ask in advance with `ask` (`action: "directory"`, `path`, `reason`).
Relative directory requests resolve against the primary workspace, not the shell's
current directory. Dial does not infer grants from command text or retry a sandboxed
process that has already started.
A refusal for a system temp path such as `/tmp/...` also suggests a workspace scratch path
(`.tmp/<name>`), which needs no approval.

## Normal access

The popup identifies the canonical directory, including the target of any symlink
used to name it. Approval adds exactly that directory to the workspace. Native
file tools can read and write there, and sandboxed commands receive the same
workspace-root access. Ordinary tool approvals, network rules, shell sandbox,
symlink confinement and protected Dial storage exclusions are unchanged. This is
not an approval to execute arbitrary tools. Roots are saved with the session in
the same way as `/add-dir` roots.

RPC and ACP session activation replaces the outgoing session's attached roots with
the incoming session's saved, still-existing directories; new sessions start with
no session-only roots. Checkpoints are rebound to that session and its restored
roots before execution resumes. A parked ACP session does not lend its grants to
another session. Explicit launch access remains distinct from session grants.
Terminal session changes retain directories explicitly supplied with `--add-dir` for the launch,
but replace additional roots granted only to the outgoing session. Sensitive grants are revoked
even when a normal launch root remains available.

**Full auto** grants ordinary directories without prompting, including in unattended
sessions. This applies both to explicit requests and to pending calls above. An external
read can therefore add a writable session root. Hermetic runs cannot grant access.
Other modes and sensitive requests require an interactive one-time decision.
Denial, cancellation or a directory changing during approval leaves the workspace unchanged.
The tool is discoverable through `tool_search` / `tool_load` when not offered.
`/add-dir`, `--add-dir`, `/remove-dir`, and `/dirs` remain available. `/dirs list` and Desktop's Extra folders
show the access and lifetime of each directory.

## Explicit read-only launch access

Desktop `/status` and `/dirs list` distinguish **Read and write · this chat** from **Read only · this run**. Restarting without the launch flag drops the read-only grant.

For unattended runs, pass `--read-only-dir DIR` once per external directory:

```sh
dial -p --read-only-dir /reference --read-only-dir /fixtures "Compare the workspace with /reference"
```

This grants native `read`, `glob`, `grep`, `find`, and `ast_search` access, without granting writes
or changing shell sandbox permissions. Name external targets with absolute paths; relative tool paths still start
at the primary workspace. Directories must exist; relative flag values resolve against the primary
workspace. No roots are added by default, and the filesystem root is refused.
These grants are process-local and are not saved as writable session directories. Launch grants
remain available when switching sessions in the same process; a later invocation must opt in again.
Private Dial storage exclusions, symlink confinement, and normal tool approvals remain in force.
Read-only roots do not unlock protected storage or authorize external language servers/MCP servers.
Existing workspace and `--add-dir` write authority is unchanged: adding a read-only grant does not
revoke a separate write grant for the same path. To grant read-only access, do not also add that
directory with `--add-dir`.

## Separate sensitive access

Adding a normal directory (even a home directory) does **not** unlock protected
Dial storage. For a protected native file target, or an explicit directory request with
`sensitive: true`, Dial first asks for normal directory access, then shows a
**second, separate** sensitive access popup for the exact canonical directory.
Both approvals must be Yes before any change is applied. A protected storage
ancestor such as home is not a valid sensitive request. Request the smallest
needed subdirectory, not the whole Dial user directory.

The sensitive popup explicitly grants **native file-tool read and write access
only**. It does not change shell permissions. With `sandbox.mode = "dev"` or
`"strict"`, protected-storage sandbox denies still apply; with `"off"`, the shell is unconfined.
The existing cross-platform sandbox policy cannot safely express a subtree
exception to a denied storage ancestor; removing that deny would expose sibling
storage. Dial does not do that. Full sensitive shell access is not implemented.
Native protected-path checks also cannot confine external language servers,
MCP servers, SSH tools, or explicitly unsandboxed commands; their existing separate
execution/approval boundaries still apply.

Credential-containing directories, including those holding Dial's `credentials.json`,
ChatGPT accounts, or Anthropic subscription credentials, cannot receive a sensitive grant.
Session subdirectories can receive grants; native grants do not remove credential exclusions
or scrubbed command environments.

Sensitive grants are process-local and session-bound, not restored from the session on resume.
The attached root may be restored, but its protected contents are locked again.
Removing the root, moving the workspace, or switching sessions revokes its sensitive grant.
A denied second popup does not leave behind a normal root. Filesystem path checking is not
atomic with later file operations; the existing symlink-swap/hard-link residual
limits described in `dial-tools` still apply.

## Regression check

After `cargo build --locked`, run
`python3 examples/benchmarks/directory_access_smoke.py --dial target/debug/dial`.
This uses an isolated temporary workspace, the real TUI, and a scripted local provider
to exercise normal denial/approval and both sensitive decisions, including file and shell
boundaries. `--hold` pauses at the first popup for manual visual inspection; terminal-text
captures alone are not pixel verification or evidence about live model quality.
