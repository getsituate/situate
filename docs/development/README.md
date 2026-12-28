# Developer setup

Clone [Situate](https://github.com/getsituate/situate), install the toolchains below, and use your preferred editor. Ordinary development and tests do not require an AI subscription, model credentials, Pi or Herdr.

```sh
git clone https://github.com/getsituate/situate.git
cd situate
```

Follow the [client setup guide](../../client/README.md) for native prerequisites and app commands, or the [requirements guide](../../requirements/README.md) for the catalog and viewer. [Agent-assisted development](#optional-agent-assisted-development) is optional.

## Prerequisites

- Git.
- [Volta](https://volta.sh/) for the repository-pinned Node.js and npm versions.
- Python 3 for coordinated test and dependency commands.
- [sccache](https://github.com/mozilla/sccache) is recommended for reusing Rust compilation results across local builds.

Both macOS and Windows ship publicly. Use Xcode for macOS and the [Windows build prerequisites](../../client/README.md#prerequisites) for Windows. iOS is supported through internal TestFlight; for changes that affect the beta, use the [native iOS journey](testing.md#native-ios-application-journey) and the [iOS development setup](../../client/README.md#develop-in-xcode). Linux desktop and Android remain deferred; Linux-hosted CI does not qualify the Linux client. See the [platform scope](../../requirements/data/foundations.md#mvp-platform-scope) and [test tiers](testing.md#profiles-and-change-selection).

## Install Volta

Install Volta using its [official installation instructions](https://docs.volta.sh/guide/getting-started). On macOS with Homebrew:

```sh
brew install volta
volta setup
```

Restart your terminal so Volta's shims precede other Node installations on `PATH`. From the repository root:

```sh
volta --version
node --version
npm --version
volta which node
volta which npm
node tools/npm-ci.mjs
node tools/npm-ci.mjs client
node tools/npm-ci.mjs requirements
```

The root `package.json` pins Node **24.21.0** and npm **11.19.1**. Nested packages inherit those pins through `volta.extends`; Volta downloads and selects them automatically. Use the ordinary `node`, `npm`, and `npx` commands through Volta, not a system Node installation or another version manager. Restart long-running terminals and agents after changing the toolchain.

For an intentional upgrade, run `volta pin node@<version> npm@<version>` at the repository root. Update `client/.node-version`, the quality-tool npm pin, and container pins together, then rebuild and verify the CI image as described in the [container guide](../../client/docker/ci-README.md).

## Install sccache

On macOS with Homebrew:

```sh
brew install sccache
sccache --version
```

Keep a stable `sccache` release version 0.19.0 or newer on `PATH`. The development and test scripts [listed in the compiler-cache guide](testing.md#local-compiler-cache) use it automatically when available, with a shared local cache limited to `50G`. No activation flag is needed. Set `SITUATE_SCCACHE=0` to disable the integration or `SCCACHE_CACHE_SIZE` to change the limit before the cache server starts. Builds still work without sccache; scripts do not install it automatically.

The cache does not remove worktree-local build artifacts. Incremental compilation settings remain unchanged, and linker invocations are not cached. See the [compiler-cache guide](testing.md#local-compiler-cache) for configuration and limitations.

## Optional agent-assisted development

Pi runs the coding agent with project roles for different kinds of work. Herdr manages agent terminals and isolated parallel work. Only this workflow requires access to a supported AI provider through a subscription or API key. Skip it for ordinary editing, development and tests.

### Install Pi

```sh
node tools/npm-ci.mjs
npx --no-install pi --version
```

Source: [Pi installation and usage](https://pi.dev).

### Install Herdr

Use the installer from [Herdr](https://herdr.dev), or choose another installation method from its website. Review the installer before running it:

```sh
installer="$(mktemp)"
curl -fsSL https://herdr.dev/install.sh -o "$installer"
less "$installer"
sh "$installer"
rm "$installer"
herdr --version
```

Follow any installer instructions to add Herdr to `PATH`, then restart your terminal if needed.

### Start Pi inside Herdr

From the repository root, start Herdr:

```sh
herdr
```

In a Herdr-managed shell pane, change to the repository root if necessary and run:

```sh
printf '%s\n' "$HERDR_ENV"  # Must print 1 before delegating tasks.
npx --no-install pi
```

Review the repository's `.pi/` files before approving Pi's project-trust prompt. Inside Pi:

- Run `/login` to configure your AI provider if needed.
- Run `/role ceo` for product direction, business priorities, and requirements, `/role cto` for architecture decisions, technical strategy, and operations, `/role developer` for scoped implementation, bug fixes, refactoring, and tests, or `/role product-designer` for app design, workshop prototypes, and usability evaluation. Use `/role off` to work without a role-specific prompt or skills.
- Run `/role website-designer` for public website design, use cases, example workspaces, and page copy.
- Run `/role user-guide-writer` to write or review end-user guides, tutorials, and troubleshooting articles.
- Developer provides clean-code, code-documentation, behavior-focused testing, risk-based test-design, and architectural-review skills. Load them for the relevant task; ordinary changes do not require a separate test plan or architecture decision.
- The CEO role replaces `requirements-engineer` and retains its requirements skills. Sessions using the removed role fall back to Off; select `/role ceo` to continue requirements work.
- Invoke `/skill:delegate-with-herdr` when you want to split work across agents. Editing delegates use separate Git worktrees; read-only reviewers use separate panes.

Keep provider credentials in Pi's user configuration, never in the repository. Do not grant project trust globally just to suppress the prompt.

## Local environment files in worktrees

Optional local secrets belong in the ignored `.env` at each repository root. [`.env.example`](../../.env.example) lists supported names without values. Create the primary checkout's `.env` privately before adding secrets:

```sh
(umask 077; set -C; : > .env)
```

This refuses to overwrite an existing file. Keep existing files owner-only with `chmod 600 .env`. Do not source the file as shell code; each consuming command parses its own supported variables. The [live agent test](testing.md#native-agent-journeys) reads only `TEST_OPENAI_API_KEY`, with existing environment variables taking precedence. CI uses environment secrets directly.

To opt into automatic copies for new worktrees on macOS or Linux, run from any checkout:

```sh
node tools/install-worktree-env-hook.mjs
```

The checked-in `tools/hooks/post-checkout` is installed as a standalone copy in the shared Git hooks directory. It discovers the primary checkout through Git, copies all of its `.env` into a linked worktree only when the destination is absent, and creates the copy with mode `0600`. It does not export variables or contact a secret manager. The source must be an owner-only regular file, without symlinks or hardlinks, no larger than 2 MiB. Both `.env` and `.env.*` must remain ignored, including on the destination branch, so interrupted temporary copies cannot enter ordinary staging.

Installation is optional and local; cloning the repository does not activate hooks. Existing hooks and `core.hooksPath` configurations are not replaced. Integrate the checked-in hook with your existing setup manually if either is already configured. An identical installed hook is left unchanged; later hook changes require reviewing and replacing the installed copy.

Git invokes `post-checkout` for normal `git worktree add`, but not with `--no-checkout`; worktree tools must invoke the Git hook for automatic copying. Existing worktrees are not backfilled by installation, and existing `.env` files are never synchronized or overwritten. To populate a missing file in an existing linked checkout, run `sh tools/hooks/post-checkout HEAD HEAD 1` there after configuring the primary checkout.

Every copy contains plaintext secrets readable by processes running as your user. Ignore rules do not protect against backups, compromised processes, or forced staging. Keep secrets out of commits and artifacts, remove obsolete copies, and update each copy when rotating a key. Maintainers can instead provide environment variables without installing the hook.

## Role-specific MCP servers

Both Product Designer and Website Designer connect to [UI Skills](https://www.ui-skills.com/) and [Inspo](https://inspomcp.dev/). Each role lists the servers in `.pi/role-mode/roles/<role>/role.json` under `mcpServers`, using Pi's standard MCP server configuration shape. No separate install or API key is required for these hosted endpoints.

The role switcher registers only the active role's servers. Switching from either design role to a non-design role or Off unregisters the design servers, closes their connections and makes their tools unavailable. Resume, reload and tree navigation restore the servers for the selected branch's role. Requests made before switching and content already returned to the conversation are not erased.

Use `/mcp` inside Pi to inspect the active connections. `pi mcp list` does not load extensions and therefore does not list role-registered servers. This requires a Pi version with `registerMcpServer` and `unregisterMcpServer` support and the built-in MCP extension enabled.

Do not also configure `ui-skills` or `inspo` in project or user `mcp.json`: those entries take precedence and load independently of the role. Other independently configured MCP servers are unaffected.

Design queries go to external hosted services. Use generic queries, keep private material out of them, and review licensing before reusing retrieved content.

## SonarQube Cloud in Pi

To use the SonarQube MCP tools, [create a personal access token](https://docs.sonarsource.com/sonarqube-cloud/managing-your-account/managing-tokens) and set `SONARQUBE_MCP_TOKEN` in the worktree root’s private `.env`. Pi reads only that key from the file. If you export the variable before starting Pi, it takes precedence, even when empty. In CI, Pi uses only the environment.

Start Pi and run `/mcp` to check the connection. Changing issue status requires the **Administer Issues** permission on the SonarQube Cloud project. Without a token, Pi does not register the server. You can still view the [public Situate analysis](https://sonarcloud.io/project/overview?id=getsituate_situate) without a token.

### Check the SonarCloud gate before opening a PR

Install [SonarScanner CLI](https://docs.sonarsource.com/sonarqube-cloud/analyzing-source-code/scanners/sonarscanner-cli) on `PATH`, and set `SONAR_TOKEN` in the environment or the worktree root’s private `.env`. Use a token with **Execute Analysis** permission on the Situate project. The scan requires a clean worktree on a feature branch that includes current `origin/main`.

- `/pr-check` generates the CI Vue coverage report and sends an analysis of the committed branch to the public SonarCloud project as `preflight/<branch>`. If there are uncommitted changes, Pi asks whether it should create a local commit first. It starts the scan only after that commit leaves a clean worktree. It does not push to GitHub or open a PR.
- `/pr-open` runs the same check. If the gate fails, Pi can ask the selected model to fix the branch findings, commit the fixes locally, and retry once without another confirmation. Only after the gate passes does Pi ask the model to run the remaining local PR checks, push the checked commit, and open a PR against `main`. If a local check exposes a branch defect and no repair has been attempted yet, the model can commit a fix and request a fresh preflight without another confirmation. Pi does not publish the fix unless that commit passes. It requires an authenticated GitHub CLI with permission to push and open the PR.

Pi shows live output while the preflight runs. Press **Esc** to stop the local command and return to the editor. SonarCloud may finish an analysis that was already submitted. If `/pr-check` returns a failed quality gate and a model is selected, Pi asks the model to explain the branch report without making changes.

The preflight uses SonarCloud’s project gate for a short-lived branch. SonarCloud can classify new code differently in a PR analysis; the required PR gate and GitHub verification still run independently. Only use these commands for code that can be public.

## Herdr operational skill

The repository's `delegate-with-herdr` skill uses your user-level Herdr skill at:

```text
~/.pi/agent/skills/herdr/SKILL.md
```

If `PI_CODING_AGENT_DIR` is set, use that directory instead of `~/.pi/agent`. Keep an existing Herdr skill; do not overwrite personal customizations. If you do not have one, the delegation skill can read the current operational instructions directly from:

```sh
herdr --skill
```

No personal home directory or copied user configuration is required in the repository.

After changing repository skills, roles, or extensions, run `/reload` inside Pi. Restart Pi if removed extension tools remain visible in the current session.

## Run the repository test suite

From the repository root:

```sh
node tools/test.mjs --quick --changed
node tools/test.mjs --feedback --changed
# Inspect affected suites, including committed branch changes, without running them
node tools/test.mjs --changed --base origin/main --list
# Run a selected suite from that plan
node tools/test.mjs --suite <id>
```

Run new or modified tests and the regression, lint, type or build checks relevant to the task. Profiles and `--changed` select whole suites; use narrower project commands when appropriate. CI runs the broader PR verification plan; a full local run is not required before a PR. The unfiltered `node tools/test.mjs` remains available for explicit full-host verification and runs supported suites available on the current host. Portable suites use the same pinned Linux tool image locally and in CI; start a Linux Docker engine first. Native suites require the toolchain for the platform under test. Quick checks and selection previews do not start Docker. Use `node tools/test.mjs --extended` for the complete current-host inventory, including deferred sweeps. The [test suite guide](testing.md) describes prerequisites, fast and long-running categories, affected-suite selection, and machine-readable results. Project-specific commands below remain available for targeted work.

## Development terminal

On macOS and Linux, run from the repository root:

```sh
./dev.sh
```

`npm run dev` starts the same console. The executable script also works when called by its path from another directory.

This launches `situate-dev`, the independent Rust workspace in `tools/dev-tui/`, with `cargo run --locked --manifest-path Cargo.toml` from that directory so its pinned **Rust 1.98.1** toolchain applies. Install rustup first. The launcher resolves the checkout from its own location, so `node /path/to/checkout/tools/dev.mjs` also works from subdirectories. The binary can locate the checkout from a working directory inside it.

- `C`: build and open a desktop client. Press it again to open another. `d`: [design workshop](design-workshop.md).
- `t`: tests menu (`1`: changed unit tests, `2`: quick checks, `3`: selected suites with confirmation).
- `a`: render and open architecture documentation.
- `w`: build the website, serve the generated files locally and open the browser.
- `r`: build the requirements viewer, serve the generated files locally and open the browser.
- `v`: [review screenshot changes](#review-screenshot-changes) in the browser.
- `S` (Shift+s): start the backend with this worktree’s database and open the admin portal.
- `D` (Shift+d): open this worktree’s PostgreSQL database in DbGate once the backend is ready.
- `M` (Shift+m): open the running backend’s Mailpit inbox in your browser.
- `B` (Shift+b): confirm deletion of that database, then build and start the backend with an empty replacement.
- `R` (Shift+r): workflow menu (`1`: create a macOS GitHub Release, `2`: publish an exact GitHub Release, `3`: verify source, `4`: read-only retained artifacts and drafts).
- `Tab`: switch focus; arrows or `j`/`k`: select or scroll.
- `s`: stop; `Ctrl+r`: rerun; `e`: open results or process logs; `End`: follow output.
- `i`: exit the console and inspect the viewed run with Pi in the same terminal.
- `o`: switch between process output and read-only application diagnostics. For desktop launches, `l` cycles the minimum level, `g` the category, `x` the trace, and `p` pauses file reading. Select a desktop run to view only its discovered session.
- `q`: quit; confirm when tasks are still running.

Click an action to run it, a run to inspect it, or the visible buttons to stop, rerun, switch results/logs, and confirm dialogs. The mouse wheel scrolls the pane under the pointer; scrolling logs pauses following until **Follow** is clicked. Process and application logs wrap to the pane width. Use the left and right arrow keys to scroll results horizontally. On narrow terminals, use **Actions** and **Output** to switch views. Dialog text scrolls with the wheel or Page Up/Down. On macOS, drag within the visible logs to select text, then click **Copy** to copy only the selection. The log view stays still during selection while tasks and log recording continue. **Esc**, a click, or scrolling clears the selection; changing views or resizing also clears it. **Cmd-C** copies if the terminal forwards it to the console. Most terminals also allow their native text selection with Shift held while dragging.

To test synchronization locally on macOS:

1. Start Docker with Compose, select a local Docker context and press `Shift+S`. The console starts PostgreSQL, the sync API and Mailpit, then opens the admin portal in your browser.
2. Press `C` twice in the same console. Both clients wait for the backend to be ready and use separate profiles. If startup fails, the console cancels the waiting launches.
3. In each workspace chooser, open **Application actions → Experimental Features → Enable on this device**. Sign in with the same test address (for example, `alex@example.test`) and press `Shift+M` to read the codes in Mailpit. Follow the [sync guide](../../client/app/src/user-guide/content/articles/synchronize-a-workspace.adoc) to sync a test workspace and open it on the second client.

You can start a client without Docker by pressing `C` without starting the backend. That client has no sync option. Restart clients after starting or restarting the backend: running clients never switch to a new endpoint. Development clients cannot connect to the hosted sync service. For automated checks, see [native synchronization tests](testing.md#native-synchronization-journeys).

To inspect reports and accounts, sign in to the portal as `admin@support.test` with the six-digit code from Mailpit. Use a trusted machine: anyone with access to the local inbox can read the code. Vite reloads changes to `client/admin/src/`. Stopping the backend also stops the portal. If you configured a real mail relay, the backend runs without the portal. Unset `SITUATE_SYNC_LOCAL_SMTP_FILE` and restart the console to use Mailpit again.

[DbGate Community](https://github.com/dbgate/dbgate/tree/v7.3.7) opens the running database in your browser. Double-click a table to see its rows. For the full schema, choose **Add New → ER Diagram → Add all tables**. To see one table and its neighbors, right-click it and choose **Show diagram**. The connection defaults to read-only. The browser interface is available without a login on a random loopback port, so use it only on a trusted machine. Stop the DbGate run with `s` to close access without stopping the backend. Stopping the backend also removes DbGate.

Select the backend run to see its live JSON logs, including debug events, in **Output**. Press `End` to follow the latest lines after scrolling back. See [listener events](../../services/backend/README.md#notification-stream) for notification stream diagnostics.

Press `s` on the selected backend run to stop it. Both start actions build from the current checkout using Docker's build cache. They share one PostgreSQL volume per worktree on the selected Docker engine.

- **Backend + admin UI** (`S`) keeps the database. If the schema is incompatible, startup stops without migrating or replacing it.
- **Reset backend DB** (`B`) asks for confirmation, including on rerun. After a successful build, it permanently deletes the database, including all test accounts and synced copies, and starts with an empty database. The next `S` uses that new database.

Stopping the backend or quitting the console removes its containers and network, not the database. Neither action deletes local workspace folders or desktop profiles. If shutdown was interrupted, the next start can remove stopped containers and their unused network from one verified run of this worktree. If startup still fails, [check the project in Docker](../../services/backend/README.md#local-development) before retrying. The stack uses Docker configuration from `HOME`; it does not load the checkout's `.env` or inherit shell credentials.

Press `f` in the development console to open **Fixtures**. **New workspace → Full Workspace** creates a real workspace with completed onboarding, nested notes and tasks, three conversations, and enabled sample plugins. Open the long **Spring open day** conversation to test scrolling, or open **Garden board** to try a plugin view that reads from a sample calendar connection and document source. The samples run offline and need no accounts. The console prints the new workspace path without building or starting the desktop client. Start the client separately and open that folder in Situate.

On macOS, use **Fixtures → New workspace in iOS Simulator** (`f`, then `3`) to create a workspace in the development app’s Documents folder. First [run this checkout in Xcode](../../client/README.md#develop-in-xcode), then stop the app with **⌘.** and leave the simulator running. The console uses the Homebrew installation of `xcodebuildmcp` in `/opt/homebrew/bin` or `/usr/local/bin` to list running iOS simulators with this checkout’s app installed, excluding the registered smoke simulator. Select a device, choose a template and enter a name. After creation, start the app with **⌘R** and select the new workspace from the list. The console adds it to the list without changing which workspaces reopen at startup.

To add a previously generated workspace without recreating it, stop the app and run these commands from the repository root. Use the simulator ID from the first command and the workspace folder name, not the companion Documents folder.

```sh
node client/scripts/ios-fixture.mjs list
node client/scripts/ios-fixture.mjs register <simulator-uuid> "My test workspace"
```

Full Workspace also creates a sibling folder named `<workspace name> Documents`. The **Garden archive** source reads that folder. Open **Documents**, search for `welcome`, and open **Volunteer welcome pack.pdf** to try the two-page preview. Clear the search to try **Garden bed map.png**. The archive reads PDF, PNG, and JPEG files in the top level of its configured folder. To point it at a different folder, set `folder` in `.situate/plugins/garden-archive/config/folder.json` in the workspace to the new absolute path.

**Existing workspace → Add chat draft** adds a new conversation with an unsent draft. Confirm the full path before writing. Close the workspace in every client first. If the workspace needs migration or has never been opened, open and close it normally before applying the fixture; the fixture runner does not migrate existing workspaces. Set `SITUATE_TEST_WORKSPACES_DIR` in the checkout’s private `.env` and restart the console to change the default from `~/Documents`. An exported value takes precedence; an empty value keeps the default. **Enter path** accepts a workspace outside that folder.

The console uses the lowest free client number for each launch. Each client has its own persistent app data and sign-in under `client/.desktop-sync-dev-data/` (`primary`, `secondary`, then `client-3`, and so on). Closing one client leaves the others running. On macOS, the title and Dock show `Situate - <branch> (<number>)`, and the bundles live under `client/target/desktop-dev/`. A direct `cd client && npm run dev:client` launch keeps using `client/.desktop-dev-data/`. Both launchers can reuse [dictation model files](#local-dictation-models) without copying workspaces, settings or recordings from the installed app. Neither accepts custom Tauri `-c`/`--config` overrides.

Application diagnostics come from the desktop client's existing JSONL files, discovered through a private per-launch manifest. Workshop runs have no native collector. Missing discovery does not confirm recording; unavailable storage/writer, malformed or unsupported records, and viewer-buffer evictions are shown separately. The viewer retains at most 3,000 records and 2 MiB of source record bytes, limits individual lines to 32 KiB, and never changes the diagnostic files. Pausing or filtering does not change native recording; files may rotate away while the view is paused.

The console uses the Situate brand colors. Run `NO_COLOR=1 ./dev.sh` for a monochrome interface; keyboard and mouse controls remain available.

Client actions use the [client setup prerequisites](../../client/README.md). If npm dependencies or the Tauri/Vite commands are missing, the console asks before running `npm ci --include=dev`, shows installation output, and starts the selected client only after successful setup. Setup cannot overlap a test run; SDKs and native toolchains still need to be installed separately. Tests use the [test suite prerequisites](testing.md#prerequisites). Documentation rendering requires Asciidoctor, plus `open` on macOS or `xdg-open` on Linux to open the result. Missing tools are reported in the selected run's output. Test profiles may install missing npm dependencies through the existing test runner.

### Stable macOS development signatures

To keep Keychain approvals across rebuilds, set `SITUATE_MACOS_DEV_SIGNING_IDENTITY` in the worktree’s private `.env` to the 40-character fingerprint of an installed **Apple Development** certificate. List the available identities with `security find-identity -v -p codesigning`. Both `C` and `npm run dev:client` use this setting at the next launch. An exported value overrides `.env`; an empty value keeps ad hoc signing. Do not use a distribution certificate for development builds.

This keeps each client’s existing bundle ID and profile. macOS may still ask for access to an existing Keychain entry when it first sees the new signing identity. An unavailable certificate or a failed signature check stops the launch. The setting does not affect release builds.

### Review screenshot changes

Press `v`, or run `node tools/review-screenshots.mjs` from the worktree. The review fetches `origin/main` and compares its latest commit with the app and website screenshot baselines on disk, including uncommitted changes. It does not run tests, regenerate images, or fall back to a stale base if the fetch fails. Use `--no-open` to print the local URL without opening the browser.

Press `j` / `k` to move between screenshots and `1` / `2` / `3` for side by side, swipe, or onion skin. In swipe mode, drag across the image to move the divider. In swipe and onion skin modes, use `←` / `→` to adjust the divider or opacity. To review a newer set of baselines, stop the run and start it again.

### Create, publish or verify

The console calls the same `tools/pipeline.mjs` plan/run workflows as the CLI. Prepare a [reviewed versionless declaration](release-preparation.md) with the source change. Release creation assigns the version and Apple build identity after merge; the console does not prompt for a product version, write notes or create a source commit.

Before opening a release workflow, configure the private release settings through `SITUATE_RELEASE_CONFIG_FILE` or the default `.release-operations/config.json`. See [configuration and signing prerequisites](../../client/README.md#release-workflow-configuration). Unattended operation remains unqualified until repository protections, credentials, controlled-host coordination, isolated native qualification and recovery have been provisioned and exercised. The console does not provision those controls.

Open `R`, then select:

| Key | Workflow                      | Explicit inputs                                                                                                |
| --- | ----------------------------- | -------------------------------------------------------------------------------------------------------------- |
| `1` | Create                        | Full source SHA, full comparison-base SHA, destination and operation ID. Source starts as the current `HEAD`.  |
| `2` | Publish                       | Exact numeric GitHub Release ID in `getsituate/situate`, destination and operation ID.                         |
| `3` | Verify                        | Full source and comparison-base SHAs.                                                                          |
| `4` | Retained artifacts and drafts | Read-only descriptions of historical local artifacts, journals and drafts; not publication inputs or approval. |

Use Tab/Down to select the next field, Shift+Tab/Up for the previous field, and Backspace to edit. Enter requests a plan. Review its identities, selected lanes, stages and authorization digest; `y` authorizes that exact plan, while Esc closes it without starting execution. Changes require a new plan. Mandatory verification and final-artifact qualification cannot be skipped or overridden in the console.

Local creation requires the exact clean source checkout and complete required history. It can build and qualify a universal direct macOS app and complete a GitHub Release, but never activates the host pointer. The protected release workflow also builds and qualifies [Windows installers](../../infrastructure/releases/README.md#windows-direct-releases). Publication downloads and verifies the exact completed GitHub Release; it does not accept an arbitrary local build, rebuild packages or re-sign them. See [creation](../../client/README.md#build-and-verify) and [publication](../../infrastructure/releases/README.md#plan-and-run-publication) for the corresponding CLI commands and evidence requirements.

The run list reports workflow events/results and retains logs for inspection. Failed, cancelled, missing or incomplete evidence does not count as a pass. Source-only verification is not signed-package or update qualification. Release runs cannot overlap client, test or other release work in the console.

### Inspect a run with Pi

Press `i` or click **Inspect with Pi** in the output pane. The console stops its owned tasks, finishes collecting their output, restores the terminal and replaces itself with the checkout's pinned Pi CLI. Pi starts at the checkout root with a prompt to inspect the selected run, not to edit code, rerun tests or retry external operations. Other runs are not included in the evidence. Stopping a release process does not prove that an upload or publication was cancelled remotely.

Pi receives the absolute path to a private temporary directory containing:

- `summary.json`: task, checkout, branch, planned command arguments and working directories, final status, exit code, suite results and capture limits.
- `report.json`: the original test-runner output, including incomplete or malformed JSON when a run failed to produce a valid report. Non-test tasks may have an empty report.
- `output.log`: merged process output with terminal control sequences removed.

Test and release runs capture process output from launch, independently of the 3,000-line display buffer, up to 64 MiB per run. The raw report retains the process reader's 8 MiB limit. Other tasks, or a failed full-log capture, provide only the retained output tail. Capture gaps, write failures and truncation are recorded in the summary; missing evidence is not a successful run. Application diagnostic JSONL files, credential files, environment snapshots and workspace content are not copied. Process output can still contain sensitive data; review the evidence before sharing it.

The directory has mode `0700`, its files have mode `0600`, and it remains available to Pi after the console exits. Its path is printed before Pi starts. Remove it when the investigation is complete; operating-system temporary-file cleanup can also remove it. Captures not handed to Pi are removed when their run expires or the console exits. Output from earlier console sessions cannot be recovered this way. If Pi is not installed locally, the console stays open and asks you to run `node tools/npm-ci.mjs`; it never downloads Pi automatically. If startup fails after handoff, the saved evidence remains at the printed path. Pi's normal account configuration and project-trust checks still apply.

### Inspect an interrupted workflow

Return to the workflow inputs for the original create or publish operation and enter its original operation ID. Press F3 to read its status, or F2 to inspect external state. Recovery uses that operation identity, not a newly chosen source, version or destination. Status and inspection do not resume a write.

After inspection, review the exact operation, remote observation and reconciliation digest. Press `y` only to authorize reconciliation of that inspected state. Unsupported or unresolved creation-stage outcomes remain blocked and require stage-specific investigation. The console never retries uncertain external operations automatically. Stopping its local process does not prove that Apple, GitHub or the host cancelled the request.

For workflow runs, Ctrl+r returns to the input/recovery view rather than replaying publication. Preserve journals, generated inputs, stages, transport archives and unresolved locks; follow the [recovery runbook](../../infrastructure/releases/README.md#interrupted-publication) before changing them. Historical artifacts and preparation drafts remain accessible through `R`, then `4`, without continuing the old workflow.

Website deployment is separate from app publication. Use the [production deployment CLI](../../infrastructure/production/README.md#production-services-and-traffic-activation) for website updates; **Build & open website** remains a local preview.

### Local previews

The website preview action needs Node.js and `open` on macOS or `xdg-open` on Linux. It offers to install missing client npm dependencies to compile the user guide; it does not need the native app toolchain. It builds `website/dist`, starts a loopback-only server on an available port, and opens the browser after the server starts. The URL appears in the output. The task remains running while the preview is available; stop it with `s`, or stop and rerun with `Ctrl+r` to rebuild after changes. A failed build does not open a browser; a failed browser launch stops the preview and reports failure. This action does not deploy the website.

The requirements preview (`r`) uses the same browser and process controls. Install its dependencies once with `cd requirements && npm ci`; it does not install client dependencies. It validates the catalog, builds `requirements/dist`, and opens a loopback-only preview on an available port only after the build succeeds. Stop and rerun to rebuild after changes. The same build-and-serve command is available as `node requirements/scripts/preview.js` from the repository root (without automatic browser opening).

The console keeps recent logs in memory, prevents conflicting client and test runs, and stops its owned processes on exit. Successfully opened browsers remain open. The terminal does not require a backend server.

### Local dictation models

On macOS, desktop development (`C` in the console or `cd client && npm run dev:client`) looks for the pinned model revision in `~/Library/Application Support/com.getsituate.app/dictation` when you start the launcher. If any required file is missing or has the wrong size, the launcher uses `~/Library/Caches/Situate/Dictation` instead. Each worktree copies only the model files into its own app data and verifies their size and SHA-256 hashes. Recordings remain worktree-local. Verified files remain usable even if the source becomes unavailable.

If the installed app does not have the model, you can populate the shared cache from a completed download in another checkout. Stop that checkout's client first, replace the example checkout path below, and copy only the revision directory, not recordings or other app data:

```sh
revision=7dd20fe6b1797d35f5e3307e8b1732d9a178edfe
source="/path/to/existing-checkout/client/.desktop-dev-data/dictation"
mkdir -p "$HOME/Library/Caches/Situate/Dictation"
cp -R "$source/$revision" "$HOME/Library/Caches/Situate/Dictation/"
```

The revision must match [`ModelManifest.swift`](../../client/app/src-tauri/dictation/Sources/SituateDictation/ModelManifest.swift). A new pinned revision needs its own complete source directory. A missing or corrupt local file makes dictation provisioning fail; it never falls back to an internet download. Typed chat remains available. After repairing files in the selected directory, use **Settings → Dictation → Retry download** to repeat the local copy. To switch sources, restart the development client from the console or rerun `npm run dev:client`.

To use another source directory, set the build-time variable `SITUATE_DICTATION_MODEL_SOURCE` to an absolute path before starting the console or `npm run dev:client`. Its layout is `<source>/<revision>/<model files>`. The variable is embedded at build time, not read from the running application's environment. Empty and relative values are rejected. Builds outside the desktop wrapper use Hugging Face when the variable is unset; release builds reject the local override and use the fixed Hugging Face source. Keep local paths out of release environments and do not distribute development binaries containing them.

On Windows x64, an unbundled build needs the [Sherpa-ONNX 2.0.2 CPU archive](https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.2/sherpa-onnx-v2.0.2-win-x64-shared-MT-Release.tar.bz2). Verify the archive's SHA-256 (`55ada3f155344355c4b07445a10f4d96708a96bc483d69641fafc4966b6578ef`). Copy `sherpa-onnx-c-api.dll`, `onnxruntime.dll` and `onnxruntime_providers_shared.dll` from its `lib/` directory into `dictation/sherpa-onnx-2.0.2/` beside the executable. The app verifies the DLLs before enabling dictation.

The app downloads the pinned [INT8 conversion](https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/tree/ed5d745623472f97cfc2e6c2916ee248798fc5a8) of [NVIDIA Parakeet TDT 0.6B v3](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3) (CC BY 4.0) separately into `dictation/parakeet-tdt-v3-int8-ed5d7456/` under its local app data directory. For an offline test, seed the four model files from the pinned revision in that directory before starting the app. The same size and hash checks apply to seeded files and downloads.

## Run the client

The client has its own npm and Cargo workspaces under `client/`. Follow the [client setup guide](../../client/README.md) for the pinned Node/Rust toolchains, native prerequisites, development commands, tests, and desktop/mobile builds. Client development does not require Pi, Herdr, a backend, or model credentials.

## Architecture and host APIs

The architecture's [conversation tool matrix](../architecture/05-building-block-view/level-3/application/agent-integration/conversation-tools.adoc) lists model-callable tools, their purposes and their availability in normal chat and plugin development, including platform and recovery conditions.

The [architecture documentation](../architecture/index.adoc) describes workspace ownership, file/history storage, conversation execution and UI coordination. The [workspace view API](workspace-views.md) covers registration, navigation lifetimes and file-reference capture for client integrations. The [Git-derived file-reference concept](../architecture/08-cross-cutting-concepts/git-derived-file-references.adoc) describes identity and interruption behavior. Changes to published formats require [release compatibility verification](testing.md#release-compatibility-verification).

For Gmail test access and plugin examples, see the [Gmail connection guide](gmail-connection.md).

## Run the requirements viewer

```sh
cd requirements
npm ci
npm run dev
```

Verification:

```sh
npm run validate
npm test
npm run build
npx playwright install chromium
npm run test:e2e
```

See [the requirements README](../../requirements/README.md) for catalog conventions and browser-test details.

For the role-switcher extension tests, run this from the repository root after `node tools/npm-ci.mjs`:

```sh
node --test .pi/extensions/role-switcher/*.test.mjs
```

Tests use the repository-local pinned Pi package. To deliberately test another installation, set `PI_PACKAGE_ROOT` to its package directory containing `package.json` and runtime dependencies.

## Mobile prototype toolchains on macOS

These commands are for the historical mobile prototypes. They are not prerequisites for routine macOS work or for the [iOS TestFlight client](../../client/README.md#develop-in-xcode). Install prototype tools only when working on a prototype.

Only for explicitly requested mobile work, install Xcode from Apple, complete its first-launch setup, and install an iOS simulator runtime. Keep the separate Command Line Tools current through Software Update as well; Homebrew may reject source builds when they are older than the installed OS.

```sh
brew install --cask flutter android-commandlinetools
brew install openjdk@21 rustup cocoapods

export JAVA_HOME="$(brew --prefix openjdk@21)/libexec/openjdk.jdk/Contents/Home"
export ANDROID_HOME="$(brew --prefix)/share/android-commandlinetools"
export ANDROID_SDK_ROOT="$ANDROID_HOME"
export PATH="$(brew --prefix rustup)/bin:$JAVA_HOME/bin:$ANDROID_HOME/platform-tools:$ANDROID_HOME/emulator:$PATH"

sdkmanager --licenses
sdkmanager 'platform-tools' 'emulator' 'platforms;android-36' \
  'build-tools;36.0.0' 'ndk;28.2.13676358' 'cmake;3.22.1' \
  'system-images;android-36;google_apis;arm64-v8a'

export NDK_HOME="$ANDROID_HOME/ndk/28.2.13676358"
export ANDROID_NDK_HOME="$NDK_HOME"
rustup toolchain install stable --profile minimal
rustup target add aarch64-apple-ios aarch64-apple-ios-sim \
  aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android

flutter config --android-sdk "$ANDROID_HOME" --jdk-dir "$JAVA_HOME"
flutter doctor -v
```

Review and accept SDK licenses interactively. The ARM64 emulator image above is for Apple Silicon; choose a matching image on an Intel host. The listed SDK/NDK versions support the initial comparison; follow each prototype's pinned build configuration if it needs additional versions. Rustup is keg-only when installed alongside Homebrew Rust, so its `bin` directory must precede Homebrew's normal `bin` directory for mobile targets.

Keep environment exports in a user-local shell file and source it in each worktree. Do not commit machine-specific paths, signing identities or credentials. No Android Studio installation is required for command-line builds and emulator execution.

Create separate Android virtual devices for concurrent prototypes:

```sh
avdmanager create avd -n situate_tauri_api36 \
  -k 'system-images;android-36;google_apis;arm64-v8a' -d pixel_7
avdmanager create avd -n situate_flutter_api36 \
  -k 'system-images;android-36;google_apis;arm64-v8a' -d pixel_7
emulator -accel-check
emulator -avd situate_tauri_api36 -port 5554
# In a separate terminal:
emulator -avd situate_flutter_api36 -port 5556
adb devices
```

Use distinct iOS simulator IDs and Android serials for concurrent agents. With XcodeBuildMCP installed, discover simulator commands through `xcodebuildmcp simulator-management --help`, then list and boot the selected devices. `flutter devices` should report both mobile platforms. Toolchain detection and simulator boot are prerequisites, not proof that either prototype builds or runs; verify those in each worktree.

## Working conventions

Read [AGENTS.md](../../AGENTS.md) before contributing. Repository content is English and intended for public distribution. Review diffs for sensitive information and redistribution rights. Delegation does not grant permission to publish code or change remote repository state.
