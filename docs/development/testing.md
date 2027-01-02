# Repository test suite

For local development, run new or modified tests, nearby regression tests, and the lint, type or build checks relevant to the change. Broader PR verification runs in the [Verify CI workflow](../../.github/workflows/verify.yml); no local full-suite or all-affected-suite run is required before opening a PR. Include committed branch changes when choosing local checks, and report checks actually run and any gaps.

Use profiles, explicit suites (`--suite <id>`, repeatable), or focused project commands to limit local work. `--changed` selects whole suites, not individual tests; inspect its plan with `--changed --base origin/main --list` against an up-to-date base before choosing checks when useful.

To run the full supported host suite explicitly, use the repository root with [Volta](README.md#install-volta) selecting the root `package.json` Node.js and npm pins:

```sh
node tools/test.mjs
```

Without options, this runs supported suites available on the current host. Portable checks run in the digest-pinned Linux tool container locally and in CI. macOS adds native filesystem, terminal, Swift/host and application journeys. Windows runs separate [native checks](#ci-gates) for x64 and ARM64. Linux results cannot qualify either desktop release. The internal iOS TestFlight beta has a [separate native Simulator journey](#native-ios-application-journey) that the default host plan does not run. Android and Linux desktop remain deferred.

Quick checks, help and selection previews do not start Docker. Docker-steering integration tests run on the host; ordinary test containers have no Docker socket or privileged nested daemon.

Workshop/design sweeps, screenshots, coverage and paid live-provider journeys are optional diagnostics. Use `--extended` or their dedicated commands when changing the behavior they cover. Ordinary supported verification does not claim that coverage or qualify deferred devices.

A failing selected suite does not prevent later suites from running. Missing dependencies and unavailable services are failures, not reasons to silently omit a selected suite.

The entry point, project selection, categories, commands, and execution policy live in [`tools/test.mjs`](../../tools/test.mjs). Individual test implementations remain with their projects. The [Pi extension](../../.pi/extensions/test-suite/index.ts) invokes this runner for automatic fast feedback; neither component installs a Git hook.

Secret scanning excludes the Git-ignored repository-root `.env`, installed dependencies and generated output. Application source, `.env.example`, `.env.local` and nested `.env` files remain scanned. Keep the root `.env` untracked.

## Choosing a test level

Start with the failure you need to detect. Keep shared cases in one suite, even when CI runs that suite on several hosts. Add a native check only for behavior that can differ on the target platform. See [ADR-0029](../architecture/09-architecture-decisions/ADR-0029-test-platform-differences-natively.adoc).

- **Shared logic:** Exercise parser edge cases, slow streams and retry decisions with fixtures or local peers.
- **Native library:** Use the real OS interface for temporary files, available space or certificate trust. These checks do not need an app window.
- **Native application:** For a WebView, IPC or lifecycle risk, add a focused assertion to an existing journey. Start another app only if the behavior requires it, such as reopening persisted state.
- **Release qualification:** Verify the actual installer, signed build, device or provider when the claim depends on it. For example, check the desktop OAuth browser callback on Windows before qualifying sign-in, and check suspension during a transfer on a physical iOS device. Keep live accounts out of synthetic plugin checks.

These choices guide test design. They do not waive required CI or release checks.

## Profiles and change selection

```sh
# Unit and contract tests only
node tools/test.mjs --unit

# Dependency-free feedback with a five-second total budget
node tools/test.mjs --quick --changed

# Unit tests plus cached lint/format, frontend checks and Rust formatting
node tools/test.mjs --feedback --changed

# Static/build checks only
node tools/test.mjs --checks

# Opt-in source coverage
node tools/test.mjs --coverage

# Supported suites for projects affected by local changes
node tools/test.mjs --changed

# Opt into the complete registered host inventory, including deferred sweeps
node tools/test.mjs --extended
node tools/test.mjs --extended --changed

# Fast tests for projects affected by local changes
node tools/test.mjs --unit --changed

# Include committed branch changes as well as local changes
node tools/test.mjs --changed --base origin/main
node tools/test.mjs --unit --changed --base origin/main

# Inspect the last commit, even in a clean worktree
node tools/test.mjs --changed --base HEAD~1

# Inspect selection without executing tests
node tools/test.mjs --unit --changed --list
node tools/test.mjs --list --json
```

The default scope policy is defined in [`tools/test-scope.mjs`](../../tools/test-scope.mjs). `--extended` opts into the complete current-host inventory and can be combined with profile and change selection. Plans and reports identify the scope and deferred suites; deferred checks are not reported as passed.

The `--unit`, `--quick`, `--feedback`, `--checks`, and `--coverage` profiles are mutually exclusive. `--unit` retains its test-only meaning. `--feedback` runs unit suites plus root lint/format, application typechecking, frontend dependency checks, and Rust formatting; these checks may take minutes. With `--changed`, every profile uses the suite input rules in [`tools/test-inputs.mjs`](../../tools/test-inputs.mjs). Ordinary documentation and documents under `concepts/` select formatting and documentation contracts, plus secret scanning in the full profile—not frontend, Rust, browser or native tests. Requirement records under `requirements/data/` retain catalog validation and catalog unit tests, not viewer builds or journeys. Markdown in fixtures, source, templates and Pi resources retains its consuming checks. Unknown inputs and shared configuration changes retain conservative coverage. A clean changed selection remains empty.

Direct host quality commands can use content caches under `node_modules/.cache/situate-quality/`. Portable batches use disposable Linux dependencies and do not import host quality caches or local successful-suite caches. Supplying `--success-cache` reports this limitation; portable checks still execute. Full verification never reuses successful test results.

Quick checks have a **five-second total budget**, including planning and cleanup, regardless of `--timeout`. They run only the explicit dependency-free allowlist in `tools/test.mjs`: runner input contracts and source sanity checks. Source checks detect conflict markers, invalid JSON, and JavaScript syntax errors in changed files; an unfiltered quick run omits JavaScript subprocess checks. They do not replace lint, formatting, Vue/TypeScript checks, Rust tests, or pre-merge verification. Quick checks never install dependencies, acquire build slots, or wait for the artifact-writing worktree queue. They are read-only. An execution deadline reserves cleanup time; a budget overrun is a failure, never a pass. Any check that cannot fit this budget belongs in `--feedback` or another longer-running suite. `tools/test-budget.test.mjs` verifies the allowlist, deadline, and termination behavior. Pi also bounds automatic feedback and does not start a repair turn for a budget overrun. Under operating-system stalls, safe process teardown can outlast a deadline; this remains a failed check.

Feedback runs execute up to two independent suites concurrently. Use `--feedback --jobs 1` for serial execution or `--jobs <1-8>` with `--feedback`, `--quick` or `--unit` to set the limit. Unit runs default to one worker; full, integration, build, and coverage runs remain serial. Runner and client-script suites create temporary source fixtures, so they run exclusively, as do suites not explicitly registered for parallel execution. JSON results retain plan order even when suites finish out of order.

`--changed` combines staged changes, unstaged changes, and untracked non-ignored files. Deletions count; renames include both old and new paths. A clean worktree selects no suites unless `--base` adds committed changes. Git errors or unresolved references fail the command rather than being treated as an empty selection.

`--base` requires `--changed`. It compares `HEAD` with the merge base of `HEAD` and the supplied revision, then includes local changes too. The runner does not fetch remote references. Fetch the desired reference yourself when an up-to-date comparison is required.

All commands test the **current working tree**, not a temporary copy of the Git index or the base commit. Staging a file does not hide its unstaged edits from test execution. Do not edit source while a run is in progress. Outside the read-only quick profile, the runner, client dependency preparation, and `node tools/npm-ci.mjs` share a worktree-local command queue. Commands started in subdirectories use the same Git-worktree lease as commands started at its root. A second command waits, then checks the current files itself; it does not reuse another session's report. Separate worktrees can run browser suites concurrently without reserving ports. Full verification never reuses test results. The host-side cache executor can reuse unchanged successes for explicitly supported Vue, typecheck and Rust-core suites. Portable batches do not use `--success-cache`; their results come from execution. Cache snapshots inspect dependency metadata and source content; unfamiliar executable configuration, unbounded native flags, or an exceeded snapshot budget forces execution. Suite results expose cache status, rejection reason, and inspection time. Cache records contain only digests and require a private existing directory.

Supported registry dependency versions/features and literal TypeScript/Vitest options invalidate prior results automatically. Configuration eligibility follows the bounded structural policy in [`tools/suite-cache-config.mjs`](../../tools/suite-cache-config.mjs), alongside Cargo's resolved dependency graph. Workspace member manifests and Vitest setup files must be inventoried, selected inputs contained within the repository. Unsupported configurations still execute their selected suites normally.

The executable `uiBoundary` hook must match the [known-source policy](../../tools/suite-cache-policy/ui-boundary.mjs); line indentation and trailing spaces/tabs may differ. Review changes to the hook's behavior before updating that policy. Do not automatically copy an altered hook into the policy to enable reuse. Failed, cancelled, or uncertain results are not reused; changed inputs or incomplete cleanup prevent recording a reusable success.

The queue requires Python 3 on macOS and Linux. Its detached supervisor holds an operating-system file lock while the command and its observed descendants run. Closing the caller, including a hard caller kill, requests descendant termination before releasing the lease. Do not kill the supervisor directly or delete its lock file: unlinking an active file lock can create independent owners. Interrupt a queued command to cancel it without stopping the current owner. The runner's `--timeout` applies to each suite after it starts, not to time spent waiting in the queue.

Across worktrees, the runner admits at most two heavy compilation, dependency-installation, Vue/typecheck, or browser jobs at once. Tool containers request those same host slots for individual heavy phases rather than reserving a slot for their complete batch. A live container can release its slot between suites so a native build can proceed. Native smoke and agent builds acquire a slot only for compilation, not while waiting for the desktop. Default Vitest, Cargo, Rust-test and product Playwright worker counts are capped at four (and reduced on small hosts); explicit environment overrides for Vitest/Cargo/Rust remain available. Cargo commands resolve the installed worktree-pinned toolchain through rustup instead of accidentally selecting a Homebrew compiler.

JSON reports separate `worktreeQueueWaitMs` from runner execution and expose total `elapsedMs`. Suite results include dependency `preparationDurationMs`, `resourceQueueWaitMs`, and `executionDurationMs`. Resource timing measures the runner's outer heavy-job lease; native scripts' internal build/desktop waits remain part of their suite execution time. Host admission for a portable container batch is included in batch elapsed time, not attributed to individual suites. Cache inspection has its own timing. Queue timings contain no command arguments or environment values.

In GitHub Actions, downloaded job logs prefix each line with a UTC timestamp. Pipeline lanes also log a JSON `suite` event at start and finish, with the available timing fields on the finish event. These events identify suites even when their output is interleaved.

Use `node tools/run-coordinated.mjs -- command arguments...` for other test/build commands that write this checkout's artifacts. A separate build command needs both the worktree lease and the shared build lease: `node tools/run-coordinated.mjs -- node tools/run-coordinated.mjs --resource build -- command arguments...`. Direct `npm ci`, `cargo`, and test-framework invocations do not automatically join the queue. Avoid short outer timeouts for broad verification; use the runner's suite timeout or interrupt the caller and allow teardown to complete.

`node tools/test.mjs --suite client-architecture` checks for circular runtime imports across the Vue app, shared UI, and localization sources. It reports the import chains, including statically resolvable dynamic imports. Pure type imports and test sources do not participate.

## Plugin performance

The regular core, host and frontend tests check the work done during plugin discovery, idle ticks, view refreshes and file operations. They count source history opens, native requests and durable receipt revisions rather than asserting elapsed time.

To compare two revisions, run this command on each revision on the same machine with other builds stopped. Repeat in reverse order if the difference is small.

```sh
node tools/run-coordinated.mjs -- cargo test --release --locked --manifest-path client/Cargo.toml -p situate-core --lib -- plugin_runtime_profile --ignored --nocapture --test-threads=1
```

The profile creates temporary workspaces and device profiles with 1, 8, 16, 32 and 64 enabled plugins. Each number is the median of 21 samples after one warm-up. Cold capture uses a new in-memory catalog, not a cold filesystem. Admission includes one action and 0, 2, 3 or 4 host requests. The receipt measurement covers a read, a write and another read, including the initial intent and final result. These are separate core operations, not end-to-end timings: they exclude file contents, worker communication and rendering.

## Release compatibility verification

Changes to published synchronizable storage formats or public plugin interfaces require mixed-version verification against supported published versions under [REQ-0069](../../requirements/data/requirements/REQ-0069-preserve-workspace-version-compatibility.md) and [REQ-0070](../../requirements/data/requirements/REQ-0070-preserve-plugin-api-compatibility.md). Include the first public release while it is supported. Pre-release exceptions apply only to formats verified never to have shipped publicly; establish release provenance before excluding an older format.

Device-local formats, including `layout.json`, settings and provider connections, require data-preserving upgrade and recovery checks, not older/newer write round trips or downgrade support. Layout state is excluded from synchronization and workspace transfer. Its classification is independent of where an existing implementation stores the bytes.

- Inventory the affected persisted records, readers and writers, including unopened conversations, drafts, queues, references, history, layout, plugin state and device-local settings or provider connections. Classify each as synchronizable or device-local. Identify the published source versions covered by the upgrade and any required conversion.
- Use synthetic fixtures created by a supported released version, or verified against its actual serializer. Record the source app version and fixture format. Keep fixtures free of personal workspaces, real credentials and provider tokens; do not rewrite old fixtures through the current writer before testing the upgrade.
- Open the old-format fixture with the new app, exercise the affected behavior, close and reopen it. Verify retained content, metadata, history, references, conversations and plugin state. Test direct upgrades that skip intermediate releases within the compatibility window.
- For synchronizable workspace formats, test supported older/newer reading and writing, even when synchronization is not currently enabled, including preservation of unknown fields and newer information. A one-way migration requires a format-specific exception under [REQ-0069](../../requirements/data/requirements/REQ-0069-preserve-workspace-version-compatibility.md). For reader epochs 4 and 5, verify that earlier readers request an update without changing the migrated workspace. For epoch 5, also check that the workspace repository retains all selected plugin revisions and that installed packages no longer contain Git repositories. Check the original file and plugin revisions after migration, rollback and reopening.
- Where migration is needed, inject write failure and process interruption at durable boundaries. Verify recoverable retained data, accurate errors and safe repeated opening without duplicate conversion, lost later edits or replay of completed or uncertain effects. Unknown, corrupt or unsupported records must not be overwritten with empty state.
- For public plugin interfaces, run unchanged plugins using the supported SDK and shared-component contracts. A newer plugin's minimum app version must not disable other compatible workspace functionality.
- Add focused storage tests and native upgrade/restart journeys on the affected active platforms. Browser checks do not qualify native storage, Keychain access or signed-installation upgrades. Use isolated application identities and synthetic provider records, never production user data.

The macOS release upgrade starts the verified predecessor with a fresh copy of the [0.1.6 workspace baseline](../../client/scripts/fixtures/upgrade-016/README.md). The predecessor saves a note through the editor and installs the signed candidate through its updater. The candidate must reopen the saved note, retained conversation and installed plugin before and after a restart. The separate fresh-workspace journey exercises current onboarding and plugin creation.

The macOS native suite registers the synthetic 0.1.6 workspace as a known local installation before opening it in a test build. That distinction matters: an upgrade can preserve plugin activation, but opening a copied folder must not grant it. It saves a note, restarts the app, and checks the conversation, enabled plugin and note through the same native UI actions used by release qualification. To run only this check, use `node client/scripts/test-native.mjs --legacy-workspace`. It does not exercise installation or the updater.

Fresh-workspace tests remain necessary but do not establish upgrade safety. These are verification requirements, not a claim that the current runner already covers every published format. Report missing release fixtures, unavailable old binaries, untested migration boundaries and unavailable native qualification explicitly; do not present them as passed checks.

### Workspace migration checks

`client-migrations` runs `cargo test -p situate-migrations --locked` independently of the desktop application. It is included in unit, feedback and supported release verification, assigned to the Linux Rust lane. See the [migration fixtures](../../client/crates/situate-migrations/tests/fixtures/README.md#workspace-history-and-portable-records) for the distinction between the development and final migration 4 headers. Native macOS durability checks remain separate. Package sources and fixtures select it; application-only changes do not. Its filesystem and recovery tests always execute rather than reuse successful-suite results; Cargo build caching remains available. For a focused run:

```sh
node tools/run-coordinated.mjs -- cargo test --manifest-path client/Cargo.toml -p situate-migrations --locked
```

The shared release creator qualifies compatibility against completed public GitHub Releases and the publication history on the state host over verified SSH. Public GitHub Releases remain compatibility baselines even if never promoted to the host. The Apple builder retains its direct-distribution history validation. The committed publication checkpoint pins a release tuple and its stored-manifest digest. Its hash-bound qualification projection covers only exact predecessor tuples still present on the server. The checkpoint source and all uncovered publications require local Git ancestry and unchanged registry/module prefixes. Published migration implementations must match byte for byte, except for the exact one-way `m0002_conversation_history` validation correction described below. Qualification retains the complete history for publication race checks. Missing proof, changed records, unavailable required Git objects or SSH failures fail closed; the check never fetches Git objects or uses an offline cache. An empty server history can bootstrap only when no checkpoint is committed.

Legacy external-distribution readers retain `SITUATE_MIGRATIONS_PUBLISHED_REVISION` for explicit historical comparisons. It is not an override for the direct macOS workflow. Baselines must come from trusted publication evidence, exist locally and be ancestral to the candidate; see [checkpoint qualification](release-preparation.md#published-migration-checkpoint).

For an explicit offline comparison of committed sources:

```sh
node tools/migration-history.mjs --published-revision FULL_PUBLISHED_COMMIT --revision HEAD
```

The check requires local commit objects and ancestry, byte-identical released implementation files, and unchanged typed registry and module-declaration prefixes. The sole exception accepts the exact original blob of `m0002_conversation_history.rs` changing to the exact validation-corrected blob at the same path, never the reverse. Appending entries is allowed; unsupported declaration syntax fails. Migration-bearing distribution builds fail without the baseline. Legacy/no-migration builds remain valid without it; after publishing migrations, always supply it, including when qualifying a candidate that removes all migrations. No release record or artifact schema changes are required.

History verification does not establish unchanged shared-helper behavior or replace compatibility fixtures, mixed-version checks, or native verification of affected macOS, Windows and iOS storage paths.

## Categories

| Category      | Included in `--unit` | Boundary                                                                                                                                                                                                         |
| ------------- | -------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `unit`        | Yes                  | Runner selection/orchestration, mocked release/Xcode commands, Vue with mocked IPC, independent Rust core, requirements catalog, deterministic design/asset contracts, mocked Pi lifecycle                       |
| `integration` | No                   | Real Vite HTTP/WebSocket servers and UI import-boundary builds, process cancellation, Rust host compilation/tests, Docker context filtering, Pi session lifecycle, automatic test feedback, and local MCP server |
| `browser`     | No                   | Independent product and workshop Chromium/WebKit suites, requirements viewer, brand/reference/motion tests                                                                                                       |
| `native`      | No                   | Frontend build, host desktop shell rendering, and WebView → Tauri → Rust → filesystem smoke test                                                                                                                 |
| `check`       | No                   | Root ESLint/Prettier, Kotlin lint, Swift checks on macOS, dependency/security checks, Vue typechecking, Rust formatting/Clippy, requirements production build                                                    |

“Unit” includes fast local contract checks and temporary-file fixtures, but excludes browser launches, listening servers, Docker, and native application builds. Cold compilation of the Rust core or first-time JavaScript transpilation can still take longer than a warm run.

Required browser verification runs the full product suite in Chromium (`client-browser-chromium`) and a WebKit smoke suite (`client-browser-webkit-smoke`). The smoke suite covers startup, keyboard focus, Markdown scrolling, onboarding in a short window, and the external sign-in return page. Linux WebKit can catch engine-specific regressions, but it does not replace the native macOS WKWebView checks. For broader engine diagnosis, run `node tools/test.mjs --suite client-browser-webkit`. The macOS verification lane also runs the external sign-in return tests in Microsoft Edge (`client-browser-msedge`). To run them locally, install Microsoft Edge and run `node tools/test.mjs --suite client-browser-msedge`.

`client-executor-integration` runs `src/plugins/executor-boundary.test.ts` with a separate Node-based Vitest configuration, real Chromium, Vite bundling and a development server. It runs in the Linux `browser` lane alongside Chromium product checks, not `--unit`, `--feedback` or Vue coverage. The shared runner downloads its pinned Chromium browser inside the tool container. Run it directly on a prepared host with `cd client && npm run test:executor`; this command acquires the worktree and shared build-resource leases and requires a host Chromium installation. Missing Chromium fails the suite; the command neither skips the tests nor installs a browser. Chromium checks do not qualify the native macOS/iOS executor boundary.

Mobile smoke instructions and release/installer compatibility checks remain in the [client guide](../../client/README.md). The runner executes the selected host test commands, with optional [macOS VM execution](#native-tests-in-a-macos-vm) for native journeys. It does not build a multi-platform release matrix, operate mobile devices, or replace manual installer testing. Existing test-level platform/history conditions remain visible in framework output; the runner itself does not skip selected suites based on tool availability.

On macOS, `client-dictation-swift` runs the Swift model-integrity and resumable-download tests. The optional recognition test reads `SITUATE_DICTATION_FIXTURE`: a directory containing `model/` with the pinned files from `client/app/src-tauri/dictation/Sources/SituateDictation/ModelManifest.swift`, plus purpose-made `english.aiff` and `german.aiff` speech containing “notebook” and “Notizbuch”, respectively. Run it with `SITUATE_DICTATION_FIXTURE=/path/to/fixtures swift test --package-path client/app/src-tauri/dictation --filter recognizesGermanAndEnglishWithoutLanguageHints`. Without that input, the recognition test is explicitly skipped. Run the recognition test on an Intel Mac to exercise the CPU path. Synthetic speech verifies model integration, not microphone permissions or recognition quality on real speakers.

On macOS, `client-workspace-access-swift` compiles and runs the native workspace directory and content helper tests with Apple Swift. It is an integration suite, not part of `--unit`. It exercises temporary filesystem data and Foundation coordination; simulated security-scope grants do not prove actual picker access. Android instrumentation and mobile provider lifecycle checks remain separate device tests.

## Projects and dependencies

The selection groups are `runner`, `client`, `requirements`, `design`, `pi`, and `dev-tui`.

- Client app, independent workshop, product UI library, core, native hosts, scripts, and Docker inputs select the client group. Product and workshop Vue/browser/typecheck suites run separately; the workshop's standalone Cargo crate has its own host tests and formatting/Clippy checks.
- Brand changes also select the client, which consumes brand assets and tokens. Changes to `design/brand/tokens.json` additionally select the development terminal.
- Client npm manifests, lockfile, and Node pin also select design tests, which use the client's Playwright installation.
- Requirements data and documentation changes select design validation as well, because brand documentation links to those files.
- Pi roles, skills, and extension changes select Pi tests.
- Changes under `tools/dev-tui/` select only `dev-tui`. On macOS, its independent Cargo workspace runs `cargo test --locked`, `cargo fmt --all -- --check`, and `cargo clippy --all-targets --locked -- -D warnings`. Formatting is included in feedback checks; Clippy is included in checks and full runs. The crate's tests include isolated pseudo-terminal sessions for keyboard controls, process shutdown, and terminal restoration.
- Known runner and delivery-tool paths select their explicit consumers; unrecognized paths retain visible conservative selection.

Changed selections operate on whole suites. For example, changing only an app Vitest test selects its test suite and the app type check, not a native build. In PR verification, a browser spec selects the browser and screenshot checks, type checking and localization contracts. A reference PNG selects the screenshot comparison. Repository policy checks still apply. If the same change also edits app code, the plan includes all checks for that code.

Shared UI changes select both frontends; localization changes also select Rust core tests because Rust embeds native catalogs. Ordinary documentation does not select code checks solely because it sits in a code project's directory. Formatting checks target changed existing files unless formatting configuration changes require a full scan. The `root-line-endings` policy check reads the Git index and rejects CRLF or mixed line endings in tracked text. Deletions and both sides of renames still participate in suite selection. Plans include the changed inputs responsible for each selected suite. Selection is intersected with the active scope and profile. `--extended` restores deferred registered suites without bypassing inventory validation.

The registry also checks the Git-visible JavaScript/TypeScript test-file inventory. An unclassified conventional `.test.*` or `.spec.*` file is an error, including under `--unit`; register its category and command rather than letting it disappear from coverage. Framework include/exclude rules still control discovery inside their registered commands and must stay consistent with the registry. Rust tests are collected by the registered Cargo package/workspace commands.

## Prerequisites

- Install and configure Volta first; `node` and `npm` must resolve through its shims. The shared runner needs Git, Python 3 and a running Linux Docker engine on the host. Portable suites install their project dependencies inside the tool container; host `node_modules` are not mounted.
- The image supplies the tools pinned in `tools/toolchain.quality.json`, including Swift source lint/format tools. Install those tools on the host only when using direct quality commands. `node tools/quality.mjs` reports the available checks; each rejects missing or mismatched tools. The locked Cargo-deny policy check covers licenses, bans and sources. It may download the locked project dependencies when the runtime cache is empty; it does not check changing advisories. Run `node tools/quality.mjs rust-audit` separately for current Rust advisories and `node tools/quality.mjs audit` for npm vulnerabilities; both need network access. The target graph in `client/deny.toml` checks macOS and iOS dependencies regardless of the CI host. This dependency-policy coverage does not qualify native iOS behavior or require the iOS SDK. Shared vulnerabilities are not suppressed. Before activating any deferred platform, review its audit targets and findings; `--extended` does not widen the dependency policy.
- Selected npm-dependent suites automatically run `npm ci --include=dev --no-audit --no-fund` in the repository root (runner/Pi and lint/format checks), `client/`, or `requirements/` when npm's installation receipt or required tool entry points are missing. This uses the existing lockfile and honors npm's lifecycle-script policy. Prepared installations are reused; after changing manifests or lockfiles, run `node tools/npm-ci.mjs`, `node tools/npm-ci.mjs client`, or `node tools/npm-ci.mjs requirements` from the repository root to synchronize versions. These commands wait for checks in the same worktree before reinstalling. Shared or dangling `node_modules` symlinks are rejected before installation.
- Portable suites download each selected workspace's pinned browsers inside the container. For direct host browser commands, install Chromium and WebKit with `npx playwright install chromium webkit` from `client/`; install Chromium from `requirements/` too if its Playwright version differs.
- The development terminal's portable suites use the image's Rust **1.98.1** toolchain, rustfmt and Clippy. Running the terminal itself or its macOS-only tests needs that toolchain on the host. Its suites run from `tools/dev-tui/` so rustup uses the crate's pin.
- Install the pinned Rust toolchain and [Apple host prerequisites](../../client/README.md#prerequisites). Kotlin and other deferred-target prerequisites are not required for current macOS work. `node tools/bootstrap.mjs` checks current host prerequisites; add `--extended` when opting into the comprehensive inventory.
- Start a Linux Docker engine with Buildx for Docker context validation. This test uses synthetic inputs, not a full release image or Microsoft SDK download.
- Portable Pi tests and automatic Pi checks use the repository's pinned runtime, installed inside the container. External host Pi installations cannot be passed to portable checks through `--pi-package-root`; global npm installations are never resolved implicitly.
- Install Python 3 and Bash for coordination and workflow contract tests. Synthetic contract tests do not qualify real devices.
- Browser test servers bind OS-assigned ports on `127.0.0.1` and keep their listeners open through teardown. Playwright receives each endpoint from its own server's startup output; HTTP and Vite WebSocket traffic use that same listener. Existing development servers are neither reused nor stopped. `SITUATE_TEST_PORT` and `SITUATE_WORKSHOP_TEST_PORT` are no longer used; interactive development ports are unchanged.

Native smoke, agent-journey, and native screenshot GUI phases use a separate per-user desktop queue across worktrees. Compilation stays outside that queue, and each smoke run retains its isolated app data. Local execution requires an unlocked host desktop; queuing cannot isolate unrelated interactive applications. Optional VM execution moves native smoke and fixture agent journeys to the guest desktop while retaining local builds and compiler caches.

Native Cargo build output remains worktree-local, but Cargo normally shares its download cache. Local portable batches retain separate, worktree-specific Linux Cargo downloads and targets; they never reuse host Cargo homes or output. CI batches keep disposable caches. See the [tool-container cache policy](../../client/docker/ci-README.md#shared-test-launcher) for locations and overrides. To avoid package-cache contention, set `SITUATE_ISOLATE_CARGO=1` when running the test runner. It uses `client/target/cargo-home` in that checkout and does not copy global credentials or configuration. An explicitly supplied `CARGO_HOME`, including an empty value, takes precedence. The isolated cache consumes additional disk space and does not automatically install missing Rust toolchains. Warm the selected cache deliberately with `SITUATE_ISOLATE_CARGO=1 node tools/cargo-cache.mjs warm`; this runs `cargo fetch --locked` for the client and development terminal and may download dependencies.

### Local compiler cache

When a stable `sccache` release version 0.19.0 or newer is installed on `PATH`, the test runner, desktop/workshop development (including through `./dev.sh`), native smoke tests, agent journeys, and `npm run ios:xcode` use it automatically. Set `SITUATE_SCCACHE=0` to disable this integration. If the executable is unavailable, its version cannot be determined, or it lacks client-side support, builds work without an added compiler wrapper. Local test/development scripts do not install sccache. The hosted release job provisions its separately pinned tool. Ordinary builds retain explicitly supplied Rust wrappers, including empty values; isolated agent builds never inherit personal wrappers.

The shared local cache defaults to `~/Library/Caches/situate/sccache` on macOS, with a `50G` limit. Set `SCCACHE_DIR` to an absolute path or `SCCACHE_CACHE_SIZE` to another positive size such as `75G` before starting the server. These scripts reserve local server port `4227` and ignore personal sccache configuration and remote-storage settings. Use one server for all worktrees. `SCCACHE_CLIENT_SIDE=1` keeps compilation and its temporary files in each build client; the daemon shares cache storage and statistics. Isolated test builds keep their own `TMPDIR`, home, and Cargo configuration; per-run cleanup never stops the shared daemon. Use matching sccache releases for clients and the daemon. Storage settings belong to the running server: before upgrading an older daemon or changing those settings, finish active builds and stop that server with `SCCACHE_SERVER_PORT=4227 sccache --stop-server`. After an enabled build has started the server, inspect its counters with `SCCACHE_SERVER_PORT=4227 sccache --show-stats`. The integration requests sccache's local fallback behavior, but daemon startup or client-side handshake failures can still fail a build.

Targets remain worktree-local. The compiler cache does not remove their artifacts, and its size limit does not bound total build storage. Incremental compilation remains unchanged; incrementally compiled crates and invocations of the system linker are not cacheable. Different worktree paths can reduce Rust cache hits. See [sccache Rust limitations](https://github.com/mozilla/sccache/blob/v0.19.0/docs/Rust.md). Runner coverage suites and local release builders do not enable this shared integration; direct Cargo/Tauri commands also require their own explicit wrapper setup. Hosted release builds use a separate 2G compiler cache plus selected public Cargo downloads, with per-run cache ownership and no signing material or final packages in cache storage. macOS verification reuses the exact Rust toolchain when all required components are already installed; cold runners still install Rust and fetch dependencies as needed.

Release creation also caches the Arm and Intel SwiftPM scratch directories for the dictation library, excluding SwiftPM’s Git repository copies. The cache requires a matching checkout path, Swift/Xcode/SDK and macOS build, and Swift package configuration. PR and Intel compatibility jobs do not use it. Compare cache restore time with the `release-swift-build` timings in the release log to assess the savings.

Native smoke debug builds default to `CARGO_PROFILE_DEV_DEBUG=line-tables-only`, retaining filename/line backtraces but not local-variable or type information. Set `CARGO_PROFILE_DEV_DEBUG=full` for a smoke build that needs full debugger information. This default does not change ordinary development, Rust unit-test, coverage, or release profiles. Agent journeys retain their fixed line-table setting and disabled incremental compilation.

The app, workshop, and requirements Playwright commands use the same isolated server lifecycle whether launched directly or through the root runner. Requirements fixtures are copied into a private temporary directory and removed on orderly shutdown. Forced termination can leave temporary files, but the OS releases the process's listeners. Workshop screenshot captures also use an OS-assigned port. Design browser checks load local files or inline content rather than starting HTTP servers; Rust and Pi HTTP fixtures already use retained ephemeral loopback listeners.

`cd client && npm run test:native -- --diagnostics` runs the focused native diagnostics journey. It verifies frontend/native causal records in local JSON Lines, checks that a synthetic script failure reaches the incident list without private content, and relaunches the desktop app to verify that the local notice setting and incident history are retained. It does not replace the default native layout, recovery and restart suite. On mobile, create an empty `smoke-diagnostics` file in the smoke application's `app_data_dir()` before launching with fresh test data. Remove the marker and reset the disposable test data before running the default journey; never use the production application container.

For diagnostic resource measurements, run `cd client && npm run test:native -- --diagnostics-profile healthy`, replacing `healthy` with `disabled`, `slow` or `blocked` for comparison. Add `--release` to measure optimized builds; the default remains debug. These isolated builds keep the same file journey, sample ten seconds of idle time and issue 1,000 sequential native file snapshots while observing animation-frame intervals. The smoke coordinator polls readiness once per second during profiling. The disabled baseline has no collector but retains instrumentation call sites; the slow destination adds 10 ms before each file write, and the blocked destination never returns. These controls are compiled only into the separate smoke application, not the product.

`SITUATE_DIAGNOSTICS_MEASUREMENT` lines contain diagnostic batch calls, observed collector initialization/writer entry and host-process CPU/peak RSS where supported. Slow and blocked runs fail unless their writer was entered. Compare phase deltas for CPU and batch traffic; peak RSS is a process-lifetime high-water mark, not an allocation delta. Only the final burst report contains `totals`: persisted record/byte counts and persisted loss summaries. Earlier reports use `null`, so no log parsing occurs between resource samples. The burst's `file_timings` separates diagnostic admission/completion, workspace authorization, blocking-pool queue time and native dispatch execution (including content-session locks). Each stage retains at most 2,048 observations and reports overflow and contention losses. These are unpaired distributions of stages completed during the burst, including background file calls from the app; do not subtract their percentiles to estimate IPC time. Resource observations still include the smoke harness and IPC coordination; they do not isolate the cost of logging alone. Separate WebView processes are not included. Pending records and unpersisted losses are not counted. UI timings include IPC and storage, not just the diagnostic producer. A phase whose `visible` field is false is recorded but fails the profiling run, even if the window became visible again before the phase ended. Run modes repeatedly in alternating order without concurrent builds or UI automation. This short storage workload is not an agent-heavy session, background/suspension test, long-term retention measurement or automatic performance pass threshold.

### Native tests in a macOS VM

Native smoke and fixture agent journeys can build on the host and execute in a dedicated [Tart](https://tart.run/) macOS guest. The guest needs its own unlocked, logged-in desktop. Tart can display that desktop in a host window so tests can be observed; the application windows and their focus remain inside the guest. Browser, Rust unit, and Swift tests remain on the host; this mode does not qualify iOS devices or simulators.

Install Tart on Apple Silicon and choose a macOS image compatible with the host and the locally built application. Review the macOS, Xcode, image, and Tart license terms before use. A prepared Xcode image avoids depending on a host Xcode share. Pin the image digest rather than relying on a changing `latest` tag.

With a local VM named `situate-tests`, configure its resources while stopped:

```sh
tart set situate-tests --cpu 4 --memory 16384 --display 1440x1000 --no-display-refit
```

Run the VM in a separate terminal with a visible guest desktop, without audio, clipboard sharing, USB accessories, or shared directories:

```sh
tart run --no-audio --no-clipboard --no-usb-accessories situate-tests
```

Keep this VM window open across test runs, or minimize it when not observing tests. Tests connect through SSH and do not reopen the window. Avoid typing or clicking inside the guest during a journey. The fixed guest resolution and disabled display refitting keep host window resizing from changing test layouts. Add `--no-graphics` to the command when no host window is wanted.

The guest must have Homebrew, the Tart Guest Agent, an automatically logged-in test account, and Remote Login enabled. Use a disposable account with synthetic data, not a personal Apple account. From the repository root, configure access and the guest runtime:

```sh
node tools/native-vm-setup.mjs
# For another existing, running guest:
node tools/native-vm-setup.mjs --vm test-macos
```

Setup installs Volta and the repository-pinned Node.js/npm in the guest, disables guest display sleep, and checks the unlocked guest desktop. It creates a dedicated host SSH key and pins the guest's Ed25519 host key obtained directly through the Tart Guest Agent. It does not copy personal SSH keys or forward an SSH agent. A changed host key or a different existing configuration requires review rather than silent replacement.

Setup writes `~/.config/situate/native-test-vm.json`, shared by this account's worktrees. With that file present, the ordinary commands select VM execution automatically:

```sh
cd client
npm run test:native
npm run test:agent
npm run test:agent -- --journey onboarding
```

`SITUATE_NATIVE_VM_CONFIG` selects another configuration file. Agents must set `SITUATE_NATIVE_EXECUTOR=vm` for native tests that open app windows unless the user explicitly authorizes a host run. This makes missing VM configuration an error. A busy guest queues the run; an unavailable guest fails it. Neither causes a fallback to the host.

`SITUATE_NATIVE_EXECUTOR=local` selects the host desktop. Without an executor setting or a VM configuration, the runner also uses the host desktop. Both paths require explicit user authorization for agents. A general request to run tests does not authorize host execution, even if the VM is unavailable or a VM run fails.

Paid agent-provider runs are not supported in VM mode and fail before credentials are read. The separate public-repository live qualification command also requires explicit local execution; it does not bypass VM selection to open a host window.

VM builds share the owned, worktree-local `client/target/agent-e2e-build/` build directory and use the [shared compiler cache](#local-compiler-cache). Native smoke retains its debug-profile and incremental-compilation overrides; agent journeys retain disabled incremental compilation and line-table debug information. Within a single test run, the workspace, onboarding and plugin journeys can reuse an unchanged frontend bundle. Each journey still builds a native executable with its own app identifier and data directory. The host transfers an immutable package containing the built executable, required test scripts, and synthetic fixtures. It does not transfer the checkout, installed dependencies, `.env`, credentials, or compiler caches. Checksums and file modes bind execution to the transferred package. The fixture provider, isolated application data and test keychain, restart checks, and cleanup run inside the guest.

Each guest executes one complete journey at a time across all worktrees, including restart and cleanup phases. Other worktrees can build locally while waiting. Host desktop checks are not required for VM builds; desktop checks occur in the guest before native launches. Cancellation and connection loss stop owned guest work through a lifetime supervisor. Failed or uncertain executions retain their run directory under the guest account's `.situate-test-runs` directory. Confirm that owned processes and test credentials have been cleaned up before removing retained runs; do not delete active queue locks or ownership evidence to unblock another test.

Re-run setup after changing the repository's Node/npm pins. Stop an idle guest with `tart stop situate-tests`. VM execution remains macOS host integration evidence, not a release, signing, or hardware qualification.

#### Native synchronization journeys

Run these opt-in journeys from the repository root with a running native test VM and local Docker Engine 28 or newer. Build the sync service image from the same revision as the client and supply its immutable image ID. The PostgreSQL and Mailpit images pinned in `services/backend/compose.yaml` must also be present. The command builds the debug client but does not build or pull container images.

```sh
bash services/backend/native-vm-workspace-smoke.sh --all "$LOCAL_SYNC_IMAGE_ID"
```

`--all` runs setup and restore, device approval and ongoing exchange, explicit reconnection, storage-limit rejection, account session checks, synchronization restart, copy deletion, and account deletion. Each journey starts with a fresh service store. Run setup and restore alone by omitting `--all`.

The setup journey registers a new account using a code delivered to Mailpit and confirms saving a recovery key. The runner stops the app after the service accepts the first upload unit, then reopens the same profile to continue setup. The original sealed revision must become the confirmed baseline, with one first publication in disposable PostgreSQL. It tests a sign-in that predates the saved-account list while another operation holds the account lease. The original profile replaces the recovery key without requesting another sign-in code. PostgreSQL must have the confirmed replacement. A separate profile signs in, checks that the previous key can no longer unlock the copy, and opens it in a new folder with the replacement key. Before relaunching the original profile with the same app data and test Keychain, the runner compares file bytes, the Git tip, workspace settings, and the records of 85 saved conversations. The source has more than 56 MiB of history, including a tool call, its displayed result, and a draft attachment. The runner also checks that a saved plug-in schedule and run history reopen without activating the plug-in, and that unrelated local files were not copied. Both profiles must be able to manage the online copy without another sign-in email. The receiver requests a code without waiting for a resend interval or retrying a refusal. It rejects a wrong code before using the delivered one. The runner also holds the receiver’s account lease after sign-in: the catalog must report that another sync action is in progress, then list the published copy on retry without another code. The receiver then switches to a second account whose session the runner revokes before its first catalog request. After signing in again, that account must have an empty catalog. Returning to the original saved sign-in must show the same copy without requesting another code for that account. The runner restarts the receiving app after it unlocks the copy but before it downloads anything. Selecting the same copy with the saved sign-in must go straight to the folder choice without a new email code, device request, or recovery key. The receiver starts with the proposed folder name and the isolated test location. Both its app data and that location sit under a synthetic Git working tree. The receiver’s relay interrupts the initial download after staging starts. No workspace may be registered, opened, or installed at that point. The receiver selects a new folder name and starts a fresh download. It must install the confirmed revision there without creating the original folder or changing the enclosing repository metadata.

After the returning publisher finishes checking sync, the runner takes both relays offline and changes the configured service namespace in that test profile. The app must report the previous connection as unavailable. Cancelling leaves the binding active; confirming _Keep working locally_ archives it without contacting the service. Restoring the original configuration and reopening must not resume that connection. The runner compares the archived binding, integration checkpoint and an unsynced file with their original bytes. This check simulates an unavailable service; it does not start a second store or publish a replacement copy.

For device approval and ongoing synchronization, use the same prerequisites and run:

```sh
bash services/backend/native-vm-workspace-smoke.sh --ongoing "$LOCAL_SYNC_IMAGE_ID"
```

This journey runs two app processes with separate app data and test Keychains. Before the receiver sends a request, the publisher opens the device requests list while the test holds its account lease. The client must report that another sync action is in progress. After the lease is released, reopening the list with the same sign-in must show that there are no requests. The receiver signs in while the publisher remains open, including retrying after an observed email send limit if necessary. The test holds the receiver’s account lease during the first send. The client reports the busy sign-in without showing a request name. After release, the receiver picks the workspace and computer by the names shown on the publisher, then sends using the same sign-in. The publisher locates the request by the names shown on the receiver. The test briefly holds the approver’s account lease during the first comparison check and the confirmation click. The check must resume on the same request. After a blocked confirmation, the test waits for the next check to ask for a decision, then verifies that the same code and request are still available for an explicit second click. The requester rejects one comparison and stays locked. The two devices then compare the codes for a fresh request and open the authorized copy. PostgreSQL must have the cancellation receipt for the rejected request and an admission only for the fresh one.

The receiver creates a note while offline, uses _Keep open_ and then _Close now_, and reopens the same workspace. The runner checks that the note was retained locally, was absent on the publisher while the receiver was closed, and arrives after reopening without a manual sync command. It also checks that an interrupted receive does not advance the last-sync time and that synchronization resumes without a manual retry. It verifies the bytes and Git reference of a new nested file and that an edit to an existing file reaches the other device without a manual sync command. Two further exchanges pair an offline note edit with a newly saved conversation on the other device. The devices publish in opposite orders, then verify the merged note, attachment, recorded tool result and completed run entry. The tool is not installed on either device. The original workspace already has a tool history; its visible result transfers and its provider-only data stays on the source. The publishing device checks that each received conversation appears in the sidebar. The devices then exchange an appearance change, a continuation of the existing tool conversation, and a disabled plugin with saved schedule history. Before the continuation is published, the receiving device opens the original conversation. It checks the stored attachment and waits for the new question and answer to appear in the same open view, without reopening it. It then checks a revision of the plugin's source and a change to its schedule without enabling the plugin or starting a run. One publication carries another continuation of the conversation, changes to appearance, regional formats and keyboard shortcuts, and a detached file-editor draft. The runner kills the receiving app after the conversation is installed but before its integration checkpoint advances. It checks the stored conversation, pending intent, and unchanged other records. The publisher then confirms a newer revision with an additional file. The runner reopens the same receiving profile and checks that it adopts the newer file and the remaining changes without repeating the installed conversation. After receiving a newer draft, the receiver saves it under a different name and checks that the original file and detached draft remain unchanged. Stopping synchronization keeps the downloaded files and conversations on that device. The final reopening after stopping synchronization uses the still-running app process.

To check explicit reconnection without running the ongoing exchange journey, run:

```sh
bash services/backend/native-vm-workspace-smoke.sh --reconnect "$LOCAL_SYNC_IMAGE_ID"
```

In both exchange journeys, the publisher opens with activation state from an older desktop format. Its plugin must stay enabled after the upgrade, while the same package remains inactive in the separate profile that restores the workspace. The receiver creates and edits a file offline. When the connection returns, the runner holds a single capture open across several polling intervals and reads keyboard shortcuts and installed plugins through native commands. That same capture must complete, publish automatically, and reach the publisher with the expected file bytes and Git reference. The devices must retain their different activation choices.

The receiver stops synchronization and edits a local file while the publisher adds a different file. After reopening the same folder, cancelling the first reconnect review must leave the receiver stopped and its checkpoint unchanged. Confirming a second review must preserve the folder, binding and keys, and bring both changes to both profiles without creating a new server copy. The receiver then edits offline and chooses _Keep waiting_. The window must stay open until the change is durably published, then close without another action. A separate close attempt with an unreadable test sync preference verifies that _Keep open_ and _Close now_ remain available and do not advance the checkpoint.

The local TLS fixtures cover two later interruption boundaries without opening an app window. After an unanswered pairing admission, a fresh client checks the original operation and retains the pending key reference until the exact receipt is verified. For a folder already renamed into place, a signed successor must not become the installed baseline. The test reopens the original receipt, verifies both checkpoints, and checks that opening preserves local edits and records only the installed revision. It refuses to open a folder that was swapped out or a receipt whose checkpoint the log cannot prove. These fixtures do not simulate power loss or a crash during native window registration.

To check service storage and local capture limits, run:

```sh
bash services/backend/native-vm-workspace-smoke.sh --quota "$LOCAL_SYNC_IMAGE_ID"
```

This journey publishes a small workspace, then adds a file that exceeds the disposable store’s limit. It checks that a background rejection does not open a dialog and that _Check again_ explains the service limit in the standard error dialog. The original workspace must retain the exact local file and its previous synchronization checkpoint. A separate profile restores that same confirmed revision without the new file. That profile then checks an injected `ENOSPC` at capture staging and a reduced byte limit in the capture stream. The client must report the two causes separately and resume checking the same revision after each failure clears. The runner compares both profiles’ checkpoints, mutation journals, Git tips and test file bytes before and after each probe. No disk is filled or resized.

To check global and targeted sign-out and resumption, run:

```sh
bash services/backend/native-vm-workspace-smoke.sh --authorization "$LOCAL_SYNC_IMAGE_ID"
```

Two profiles pair and confirm a shared revision. Signing out everywhere ends both sessions without changing their grants, files or checkpoints. Both profiles sign in again with separate codes. The owner then signs out just the peer from **Signed-in devices**. PostgreSQL must show the owner publishing while the peer has no session. The peer keeps a local edit, signs in again and exchanges changes with the owner using the original registration and binding, without a second approval or recovery key.

To compare a small workspace with five years of intensive editing, run the two opt-in variants separately from the repository root:

```sh
set -o pipefail
results="$(mktemp -d)"
bash services/backend/native-vm-workspace-smoke.sh --aging-small "$LOCAL_SYNC_IMAGE_ID" 2>&1 | tee "$results/small.log"
bash services/backend/native-vm-workspace-smoke.sh --aging-five-years "$LOCAL_SYNC_IMAGE_ID" 2>&1 | tee "$results/aged.log"
node client/scripts/native-smoke-sync-aging-report.mjs "$results/small.log" "$results/aged.log"
```

Both variants use an optimized development build and the authorization journey. The larger fixture adds 182,500 separate Git observations, 1,260 notes and 4,800 messages. It does not simulate 182,500 network publications. The restored device reads the middle revision before the offline edits. Catch-up includes merging changes made on both devices, not just downloading a new head.

Compare only successful runs on the same VM and service image. The report separates initial transfer, polling, editor interaction, local readback and convergence. Input handler time is not the time until a save is durable. A single pair of runs does not establish a latency guarantee.

To measure chat synchronization, run `bash services/backend/native-vm-workspace-smoke.sh --aging-chat "$LOCAL_SYNC_IMAGE_ID"`. Both clients first check a workspace with 120 existing conversations and 4,800 messages. The `aging-chat-peer-read-ms` and `aging-turn-peer-read-ms` events measure the time from the first device starting a new chat or adding a turn until the other device reads and verifies the messages and attachment. Only the warm-up requests an explicit check. Both measured changes use automatic exchange. The interval includes local storage, discovery on the other device, transfer, verification, installation and readback.

To check the notification path, look for `sync-returning-exchange-event` in the receiving client’s `SITUATE_SMOKE_PROGRESS` output before each peer read. That marker means a change in the stream woke a quiet exchange. Readiness or disconnection can also wake it, so the marker alone does not prove delivery of a particular publication. For a separate fallback check, repeat `--aging-chat` with a compatible local backend image that lacks `/v1/sync/events`. Both changes must still arrive without a manual check. Record the image IDs and report the two runs separately.

For the two-client chat load test, start with the calibration profile. Both profiles use the same authorization, transfer, editing and reopening steps. Neither runs with `--all`.

```sh
bash services/backend/native-vm-workspace-smoke.sh --aging-calibration "$LOCAL_SYNC_IMAGE_ID"
# Only on a dedicated VM with sufficient disk space:
bash services/backend/native-vm-workspace-smoke.sh --aging-extreme "$LOCAL_SYNC_IMAGE_ID"
```

| Synthetic archive |  Chats |  Messages | Referenced GIFs |   Files | File bytes | Git commits |
| ----------------- | -----: | --------: | --------------: | ------: | ---------: | ----------: |
| Calibration       |     40 |       800 |              20 |      80 |      40 MB |         400 |
| Extreme           | 50,000 | 1,000,000 |          25,000 | 100,000 |      50 GB |     500,000 |

Counts exclude the ordinary journey data. The files contain compressible text, each GIF has a distinct color, and the Git chain records changes to one note over five years. The receiver checks the middle revision, the last archive file and a referenced image. The disposable service allows 128 MiB for calibration and 1 GB for the extreme run, measured on encrypted data. A quota rejection or timeout before measurement is a failed run, not latency evidence.

Calibration requires 2 GiB free in the guest. Extreme checks for 256 GiB free on the checkout, Tart home and guest volumes before seeding. Check the actual VM backing volume separately if it differs from Tart home. These checks do not reserve space. Allow for retained failed runs, staging and both working copies.

Each round starts a background check while the receiver edits a note and requests the chat list and an existing chat. After the editor saves, a second check covers the saved file. The publisher must read the exact edit before the receiver starts the timed chat creation. Reopening starts only after the publisher has read all 20 new drafts.

Read the `aging-load-ms` event for 20 samples per metric. It reports the nearest-rank p95 and maximum in milliseconds. Each p95 must be strictly below its limit. Fixture construction, initial upload and the download chooser are timed separately.

| Metric                   |            Limit | Measurement                                                                                                                                                                                                                                  |
| ------------------------ | ---------------: | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `inputFrame`             |            50 ms | Synthetic source edit through two animation frames with the expected text in the focused, visible editor. This approximates a paint opportunity, not hardware input or display latency.                                                      |
| `list`, `open`, `create` | 100, 200, 100 ms | Native IPC for the first active chat page, a different existing chat snapshot each round, and a new local chat with a draft. These exclude chat UI rendering. The page and history requests run alongside input and a background sync check. |
| `capture`                |           200 ms | First native capture hook after arming through validated snapshot, including retries. Excludes scheduling, sealing and transfer.                                                                                                             |
| `peerRead`               |         5,000 ms | Start of local creation through verified draft read in the other client, including explicit sync checks and coordination.                                                                                                                    |
| `reopen`                 |         2,000 ms | Open request in the running app through navigation availability, verified note read and two frames in the new workspace window.                                                                                                              |

For a local check without the service, run these macOS library tests separately from the native journey. The first builds the navigation index, queries 100 cursor positions and reopens the index. The second compares an incremental Git capture across 16,385 chats with the full portable stream. Neither test measures window readiness or peer latency.

```sh
node tools/run-coordinated.mjs -- cargo test --manifest-path client/Cargo.toml --locked -p situate-core --lib -- fifty_thousand_chat_keyset_pages wide_chat_tree_reuses_verified_records_after_a_single_addition --ignored --test-threads=1 --nocapture
```

To check restarting synchronization from an existing workspace, run:

```sh
bash services/backend/native-vm-workspace-smoke.sh --restart "$LOCAL_SYNC_IMAGE_ID"
```

This journey checks that the original copy stays selected through email verification, and that the same local workspace switches to the successor only after a separate confirmation. A second isolated profile opens the successor with the newly saved recovery key and compares its files and workspace metadata with the original folder.

To check deletion from the workspace chooser, run one of these journeys:

```sh
bash services/backend/native-vm-workspace-smoke.sh --copy-deletion "$LOCAL_SYNC_IMAGE_ID"
bash services/backend/native-vm-workspace-smoke.sh --account-deletion "$LOCAL_SYNC_IMAGE_ID"
```

Each journey publishes a synthetic workspace and signs in from a separate profile. In the copy-deletion journey, the separate profile opens the online copy controls without first unlocking or downloading the workspace. It then uses _Download a copy first_, opens and closes the selected workspace in a separate folder, and returns to the chooser using the saved sign-in. The test discards the successful native reply before the chooser receives it. The chooser must report an unknown outcome and, after restarting the same profile, show the result of the original request without sending another deletion. The downloaded revision and files must still match the original, and the deleted copy must remain inaccessible. Both journeys check that email verification alone does not delete anything and that a separate confirmation is required. The disposable database must no longer retain the deleted ciphertext. Copy deletion keeps the account; account deletion ends its sessions.

The service uses a fresh database, local CA, and Mailpit inbox. The pinned SSH connection carries traffic from guest loopback through private Unix sockets to host loopback. The run does not change the guest trust store, forward an SSH agent, or use a hosted account. The dedicated guest must allow SSH Unix-socket forwarding; if it does not, the journey fails without running on the host.

#### Private service upgrade with two VM profiles

Use a dedicated, authorized test inbox with no existing Garden copy. This run sends real sign-in emails and leaves the account, device registrations and encrypted test copy on the service. It does not save a recovery key. Do not use a personal account or workspace.

Start the native test VM and establish the private SSH forward on the host at `127.0.0.1:25443`. The HTTPS certificate must cover the IP address `127.0.0.1`. Obtain the CA certificate and store namespace independently. From the repository root in an interactive macOS terminal, run:

```sh
bash services/backend/hosted-vm-workspace-smoke.sh --ongoing /path/to/ca.crt
```

Enter the namespace (64 lowercase hexadecimal digits) and email address at the hidden prompts. Enter each six-digit code within two minutes when prompted, first for the publisher and then for the receiver. The receiver waits out the one-minute resend limit. The runner uses the supplied CA without changing system trust. It needs neither local containers nor database or administrator access.

After pairing, the runner disconnects both profiles and edits a note on the receiver. At the pause, upgrade the service separately, restore the forward if needed, and type `resume` within ten minutes. The runner checks HTTPS readiness again, reconnects the same profiles and verifies that the publisher receives the offline edit and the receiver gets the publisher’s reply automatically. The check verifies continuity, not which backend version is running. Treat retained VM runs as private.

### Windows installer preview

Build the unsigned, per-user NSIS installer in a dedicated Windows x64 checkout with the pinned Volta and Rust toolchains, Visual Studio C++ build tools, and the Windows SDK. Download the pinned [Sherpa-ONNX archive](https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.2/sherpa-onnx-v2.0.2-win-x64-shared-MT-Release.tar.bz2) and its matching [ONNX Runtime archive](https://github.com/csukuangfj/onnxruntime-libs/releases/download/v1.28.2/onnxruntime-win-x64-MT-Release-1.28.2.tar.bz2), then run:

```powershell
node client/scripts/windows-installer.mjs C:\Temp\swp C:\Temp\sherpa-onnx-v2.0.2-win-x64-shared-MT-Release.tar.bz2 C:\Temp\onnxruntime-win-x64-MT-Release-1.28.2.tar.bz2
```

Choose a short output path that does not exist yet. The script checks both archive hashes before extracting the runtime and notices. The installer appears under `target/x86_64-pc-windows-msvc/release/bundle/nsis/` in the output directory. It embeds Microsoft's WebView2 bootstrapper, which needs a network connection if the machine lacks WebView2. Situate downloads the dictation model separately. The preview installs as **Situate Preview**, with separate app data and no update artifacts. Use a disposable Windows test account and synthetic workspaces; the preview does not qualify the signed release installer.

#### Capture live web research for the guide

Use the owned macOS test VM with an unlocked disposable desktop account, a default login Keychain, Accessibility and Automation access to System Events, and Screen Recording access for window capture. Quit Situate in the guest before starting and leave the guest desktop idle. The runner temporarily moves the account’s Situate app profile aside, runs the signed app with the account’s normal home directory, then restores the original profile after the app exits. It does not change Keychain settings. If macOS asks for access while saving the connection, complete the prompt in the guest within 90 seconds.

From the repository root, download the pinned public archive and run the capture:

```sh
output=client/test-results/guide-captures
mkdir -p "$output"
gh release download v2026.12.3 --repo getsituate/situate \
  --pattern Situate-2026.12.3-macos-universal-direct.app.tar.gz --dir "$output"
node tools/run-coordinated.mjs -- node tools/guide-research-capture.mjs \
  "$output/Situate-2026.12.3-macos-universal-direct.app.tar.gz"
```

The runner verifies the published archive digest and bundle signature, then creates the English **Balcony research** workspace in the guest. The loopback Chat Completions provider does not advertise a model list; the runner enters its model ID in Situate and verifies access. The provider is deterministic. It asks Situate to create a note, perform a public web search, fetch the Royal Horticultural Society’s container guide, and update the note with a care plan supported by the fetched text. If the search omits the guide, the runner fetches its known public URL. The runner verifies the saved file before capturing it. No provider account is used. The app sends the synthetic search terms to its configured public search services; their results and access to manufacturer pages can change between runs.

Review `search-history.png`, `note.png`, and `evidence.json` in the printed `client/test-results/guide-captures/live-research.*` directory together. The evidence records the search provider, the page fetched, whether it appeared in the results, the supporting excerpts, and the saved note. Disclose the local answer provider when using a capture. If the run produces `diagnostic.json` instead, check the reported phase, app controls and loopback request counts. Do not substitute a staged result for a failed search or page request. If a run is retained with guest profile restoration pending, do not delete the run or start Situate in that account. Stop the capture app before recovery. `original-profile/` under the retained guest run holds any originals still to restore, with paths relative to the guest home. If `profile-staged` exists, any newly created capture profile paths must be moved aside before restoring the originals. Never overwrite an existing path during recovery. The guest run and its profile-restoration marker must remain until recovery is complete. Use a disposable guest or restore its snapshot after capture if you need to remove test Keychain state.

### Windows synchronization with an installed test client

Use a dedicated Windows machine or VM for each architecture. Sign in to an unlocked console without elevated rights, close Situate and leave the desktop free. Install WebView2, Git, PowerShell 7.4 or newer, Volta, the pinned native MSVC Rust toolchain, Visual Studio C++ build tools and the Windows SDK. The client must match the processor. Running an x64 app under emulation does not qualify ARM64 or x64.

Use a clean Windows checkout on a local NTFS drive. From WSL2, open that same checkout under `/mnt` with Windows interoperability enabled. Use Docker Desktop with WSL integration and the [local synchronization service prerequisites](../../services/backend/README.md). Build the backend image from the same commit and set `LOCAL_SYNC_IMAGE_ID` to its full local `sha256:` ID. Each command starts a fresh service, PostgreSQL and Mailpit on loopback.

```sh
bash services/backend/native-vm-workspace-smoke.sh --windows "$LOCAL_SYNC_IMAGE_ID"
bash services/backend/native-vm-workspace-smoke.sh --windows --ongoing "$LOCAL_SYNC_IMAGE_ID"
bash services/backend/native-vm-workspace-smoke.sh --windows --reconnect "$LOCAL_SYNC_IMAGE_ID"
```

The first command checks device opt-in, interrupted setup, key replacement, restore and reopening. The second pairs two profiles, exchanges offline edits and interrupts a receive. The third reconnects a stopped copy. The runner checks the installed executable against the build output and exercises the shared desktop journeys in WebView2. Each profile has separate app data and Credential Manager entries. The runner removes its test credentials and uninstalls the client. If cleanup fails, inspect the retained run directory (`%USERPROFILE%\.sync-<run prefix>`) before removing it.

These tests use an unsigned debug NSIS package with a disposable service configuration. They do not qualify the signed release installer or enable the hosted service.

### Windows startup smoke in UTM

Use UTM 5.0.9 or newer and a dedicated Windows test guest with the QEMU guest agent, WebView2, and an unlocked console. You can use the guest's existing account, including an administrator account, as long as the test runs without elevated rights. Connect UTM to a private virtual network. Run the host command from a single macOS account across your worktrees; its guest lock is shared by those worktrees.

On a Windows build host with the pinned Volta and Rust toolchains, MSVC, and the Windows SDK, run this command from a clean client checkout:

```powershell
node tools/build-windows-smoke.mjs C:\Temp\situate-smoke-artifact
```

Copy only `manifest.json` and `situate-client.exe` to the Mac. The executable uses a profile directory relative to itself. Ordinary Verify executables are not suitable for this test because they use the standard application data directories.

```sh
node tools/windows-vm-smoke.mjs "$VM_UUID" "$HOST_BRIDGE_IP" 'WINDOWS-VM\test-account' --artifact "$ARTIFACT_DIRECTORY"
```

Use the exact guest UUID from `utmctl list` and the Mac's address on the private UTM network. The runner checks the artifact checksum, starts it with a fresh app and WebView2 profile, and verifies that an on-screen window shows the enabled Create and Open workspace buttons. A run on a Windows ARM64 guest with an x64 executable exercises x64 emulation, not native x64 behavior.

Use `--workspace "$ARTIFACT_DIRECTORY"` instead of `--artifact ...` to run the workspace journey. It skips the welcome animation, creates a workspace with the native folder picker and verifies that required provider setup resumes after reopening. It then opens a separate legacy workspace, saves a Markdown file and verifies the saved text after restarting the app. Keep the guest desktop in the foreground and do not interact with it during the run.

Use `--fixture 15` instead of `--artifact ...` to exercise the queue with a synthetic process tree without launching Situate. Use `--fixture timeout` to exercise guest-side timeout and cleanup; it should return status 124. `Ctrl+C` requests cancellation; let the command finish cleaning up. If cleanup cannot be confirmed, the host retains the UUID-specific lease in `~/.config/situate/windows-vm-queue/`. Do not remove it until the matching guest task, its process tree, and its run directory are gone.

### Local process connection qualification

The default macOS native suite includes an offline process-backed connection and consumer. Run `node client/scripts/test-native-process.mjs` from the repository root to execute only that additional phase. It checks exact synthetic process fixtures without starting programs, then exercises direct execution without a command confirmation and cancellation through the production WebView and Rust host. The command writes only to the owned disposable workspace and returns fixed data. A second owned process verifies that cancelling workspace closure preserves running work, quit is blocked before file preparation, and explicit abort stops the worker and retains observed history before the workspace closes. No personal files, service accounts, network traffic or Notes automation are used.

### Public repository connection qualification

From the repository root, run `node client/scripts/test-native-live.mjs --live` with Volta shims first on `PATH`. This opt-in macOS journey reads public metadata from `api.github.com` without authentication. It creates a connection, two independently selected consumers, a workspace-file connection and an ordinary workspace edit in an owned disposable workspace. Synthetic checks cover denied/missing access, failed consumers and shared-interface changes before the active plugins make real GET requests. It also checks that removing temporary development data preserves the conversation, live stores and active revisions.

`--connection-only` runs just that additional journey; it does not replace `cd client && npm run test:native`. Without it, the controller also runs the standard native suite, including the offline process phase and reports either failure. Public network unavailability is a failure, not a fixture fallback. This command uses no personal account credentials, private repositories or external writes. Default plugin checks stay synthetic; neither this public-read example nor fixture account tests qualify authenticated account setup or Apple Notes automation.

Native smoke builds and loads bundled assets, not a Vite listener. Each invocation owns an isolated temporary application-data directory, and cleanup verifies its ownership. Native runs can still contend for desktop UI state and external tool resources such as Cargo's download cache; serialize native smoke instances. The iOS frontend integration tests already retain dynamic HTTP/WebSocket listeners; device/simulator runs are separate from browser verification.

Design browser tests use the client's installed Playwright module. Headless Linux runs default to its bundled Chromium headless shell; other runs use bundled full Chromium. The shell avoids full Chrome's Crashpad workers retaining browser pipes in isolated Linux runs. Explicit browser channel and executable overrides are preserved; the runner fixes only the Playwright module location. No Pi/model credentials or external MCP service are needed by the Pi tests: integration uses isolated temporary sessions, a local model stub, and a loopback MCP fixture.

Run `node tools/bootstrap.mjs` for a read-only prerequisite check. Use `--quick`, `--suite <id>`, `--coverage` or `--extended` to check the selected execution environments. It checks Docker and the pinned image for portable suites, and only the selected native tools on macOS. It does not install dependencies, download images or prove desktop permissions.

Dependency setup runs only for selected suites, never for `--list`, `--help`, or an empty selection. Installation output goes to stderr, including in JSON mode. A failed installation fails dependent suites without retrying within that run; unrelated suites still run. Setup has the same timeout and cancellation handling as test subprocesses.

Concurrent runners use an atomic lock directory in the system temporary directory, keyed by the canonical workspace path. Serial runs hold the lock through each dependent suite. Parallel runs acquire workspace locks in a fixed order before execution and retain them until all suites finish, so another runner cannot replace dependencies while any reader is active. Waiting is bounded by `--timeout` and can be cancelled. A forcibly killed runner may leave a lock behind; the timeout diagnostic gives its path. Remove it only after confirming the owning runner and installer have stopped. Manual npm commands do not participate in this lock: do not run them alongside tests in the same worktree.

The runner installs selected browsers inside the tool container, not on the host, and never accepts SDK licenses. Direct project commands can still require separately installed host browsers. Cargo and rustup retain their usual dependency/toolchain download behavior; offline execution requires a preinstalled toolchain and cached dependencies. `CARGO_NET_OFFLINE=true` prevents Cargo dependency downloads. The runner never commits or pushes this checkout or publishes release artifacts.

## Visual regression tests

Visual checkpoints reuse product browser tests in `client/app/tests/browser/` and compare the real Vue frontend against committed PNG baselines in `client/app/tests/visual/baselines/`. Tests tagged `@visual-desktop` or `@visual-mobile` run in the corresponding visual project. They retain their functional assertions and capture named intermediate states through the shared `visual` fixture. Functional browser runs do not compare screenshots.

The tagged flows cover workspace selection, creation and switching, the mobile navigation drawer, German settings, file reading and source editing, file menus, save conflicts and unsaved-change recovery, AI setup and provider search, chat model selection and saving errors, running responses, and long conversations. Tests select their own viewport sizes and mobile app behavior; there is no additional cross-product of every test and every device size. Synthetic IPC fixtures replace native storage and services, including Markdown rendering. These tests do not exercise Rust integration, real AI requests, or native WebViews. The independent design workshop is not part of this suite.

```sh
cd client
npm run test:visual
npm run test:visual -- --project mobile --grep 'provider selection'
npm run test:visual:report

# Regenerate every checkpoint after an intentional change:
npm run test:visual:update
npm run test:visual

# Or update only matching tests in one profile:
npm run test:visual:update -- --project mobile --grep 'provider selection'
```

Checks never create or update baselines. Missing references, pixel differences, empty selections, and passing tagged tests that never reach a checkpoint fail. `--grep` matches Playwright test titles, file names, and tags, not checkpoint names; it intersects the profile tag rather than selecting untagged tests. Updating without filters runs every tagged test and updates every checkpoint it reaches. Filtered updates change only the selected tests' checkpoints. Update mode is rejected in CI.

Review changed PNGs before committing them with the corresponding code change; do not use updates to hide unexplained failures. A failed update can leave modified images, so a successful full comparison is required afterward. The HTML report contains expected, actual, and difference images for mismatches and a checkpoint attachment for each test. Updating a baseline makes it the new reference, so also review baseline changes in the PR's image diff.

Both checking and updating use the Linux/amd64 image from `tools/ci-image.lock.json`, including on Apple Silicon. A running Docker engine and a non-root host user are required. The public GHCR image supports anonymous pulls; contributors do not need a GitHub account or registry token. An `unauthorized` response requires checking the pinned package's visibility and digest, not supplying credentials to untrusted code. No alternative image or host screenshot fallback is used. The wrapper validates the image lock and browser pins before launching.

The Docker command supports linked Git worktrees without mounting their external Git metadata. It installs Linux dependencies in a disposable container mount rather than replacing host `client/node_modules`. Downloads use a dedicated temporary cache by default; set `CI_CACHE_DIR` to an absolute, dedicated directory outside the checkout to retain them elsewhere. Do not run captures concurrently in the same checkout, because report directories are shared.

Rendering uses Chromium, real translations (English by default, German in the settings scenarios), UTC, a fixed starting date and time, light appearance, reduced motion, and device scale factor 1. Fonts are the system fonts supplied by the locked image; no font overrides or downloaded brand fonts are used. Assertions wait for the relevant UI and font readiness before capturing the viewport. The comparison permits no differing pixels beyond a default per-pixel color threshold of 0.01. This tolerates small color-rounding differences at antialiased borders, not a percentage of changed screen area. An individual capture can pass `{ threshold: 0.02 }` for verified SVG color-rounding differences. Keep overrides at affected checkpoints; they change color sensitivity, not the zero differing-pixel limit. Browser or image upgrades require reviewing new references; Linux screenshots do not establish macOS, Windows, or mobile-device font and WebView behavior.

The `client-visual` suite is required in the PR browser job when app frontend code, shared UI, translations, or visual test inputs change. The job compares against the committed references in the locked Linux/amd64 image and never rewrites them. On failure, download the `app-visual-report` artifact from the browser job to see the reference, actual screenshot, and difference image.

Default local verification and release source verification exclude these comparisons. Use `node tools/test.mjs --extended` or the dedicated visual command to run them locally. The separate `client-visual-fixture` suite tests fixture failure modes with disposable references. The [website checks](../../website/README.md#checks-and-static-output) use their own screenshot references. To open a downloaded or local report from `client/`:

```sh
npx playwright show-report /path/to/visual-report
```

### Add checkpoints to an existing test

Import the shared `test` from `./test`, use `test.use({ localizationMode: "real" })`, and tag the test with the intended visual profile. Request the `visual` fixture alongside `page`. Assert the relevant heading, dialog, form value, error, or focus state before capturing it:

```ts
await expect(menu).toBeVisible();
await visual.capture("files.document.actions");
await page.keyboard.press("Escape");
await expect(trigger).toBeFocused();
await visual.capture("files.document.actions-closed");
```

The existing `files-layout.spec.ts` and `workspaces-layout.spec.ts` show complete examples. The fixture waits for fonts, applies the visual run's clock and network isolation, and delegates stable screenshot capture to Playwright. It requires real translations. Do not silently switch key-based localization tests to real text; add checkpoints to real-language flows or explicitly adapt their assertions.

A reference key consists of the semantic state name, actual viewport dimensions, locale, and project profile, not the test title. Use distinct names for different synthetic content or focus states, even when they share a screen. Multiple tests can compare against the same reference, but an update rejects a second writer for the same reference rather than accepting whichever test runs last. Keep a single capture owner per state/viewport for full updates; remove redundant capture calls, not the functional tests. No image-similarity deduplication is performed.

When removing or renaming a checkpoint, review and delete its obsolete PNGs explicitly. Checkpoint attachments describe the states captured by that run; they do not prove that every product state has a test. Keep behavior and accessibility assertions alongside the captures; screenshot approval is not a substitute for those checks.

## Native agent journeys

On macOS, supported verification includes `client-agent-e2e` for ordinary chat/files, `client-onboarding-e2e` for working methods and imports, and `client-plugins-e2e` for checked plugin activation and request-local tools: built production Vue assets in the native WebView, Tauri commands, encrypted test credentials and persisted conversations across two launches. They use the existing agent runner. Their default provider is a deterministic loopback Responses fixture; they never call a paid API. Linux and Windows do not register these macOS-Keychain-dependent suites. Direct invocation there reports `blocked` with a nonzero exit code; shared Linux results cannot claim this coverage. The macOS native lane reports these fixture journeys individually. The plugin journey also performs one tool-initiated POST and one manual-export DELETE against an owned loopback fixture, without action-confirmation dialogs. It checks that neither is repeated after reopening.

Both `test:native` and `test:agent` require an unlocked macOS desktop throughout execution. In [VM mode](#native-tests-in-a-macos-vm), this is the guest desktop, not the host desktop. For local execution, keep the native test windows in the foreground; concurrent user interaction or UI automation can dismiss menus and suspend WebView rendering. A locked desktop cannot give the WebView focus and can suspend its JavaScript timers. The runners check before building and before each native launch; a locked or unreadable desktop state fails with `desktop-session-locked` or `desktop-session-unavailable`, not a passing skip. Unlock the desktop and rerun. These checks do not qualify behavior while the operating system is locked.

```sh
node tools/npm-ci.mjs client
cd client
npm run test:agent
npm run test:agent -- --journey onboarding
npm run test:agent -- --journey plugins --provider fixture --max-requests 25
# Explicit paid invocations; supply the dedicated TEST_OPENAI_API_KEY.
npm run test:agent:live
npm run test:agent:live -- --journey onboarding
```

The fixture journeys use fresh synthetic workspaces and Git-anchored Markdown references. Agent `write`, `edit` and `create_batch` allocate task IDs natively from explicit `situate-task-id: null` intent while preserving existing IDs and other source bytes. Managed `move` preserves task IDs; `copy` regenerates them and retargets recognized internal links. Imported Markdown is compared with the original source bytes, including existing metadata. Task conversion retains field meanings and assigns fresh task identities. Saved destination paths and revisions are checked against acknowledged publication results. Partial or uncertain batches must not be replayed as a whole.

`--journey workspace` is the default. `--journey onboarding` checks source conversion, task meanings, source preservation, working methods set in chat and saved drafts across restart. The journey opens a second conversation and imports the same named synthetic sources into new destinations. It verifies fresh task IDs, unchanged earlier copies and originals, and unchanged working instructions. Saved-reference registration does not advance setup or claim complete import scope; a registration failure preserves the acknowledged write without replay. These fixtures do not qualify arbitrary source technologies, reconciliation of changed sources, or native iOS behavior.

`--journey plugins` opens an existing local workspace on a new device profile. Once the provider picker appears, the runner installs a test connection. After the model check, the runner selects two older plugins and chooses _Check and enable_. The test verifies that a single development turn corrects the missing declarations, passes the checks and enables both plugins. Both must remain enabled after restart.

In a separate workspace, the journey uses a real Worker check and its native check ID to activate a new service version. It verifies the old response-batch identity, new tools in the next main request, unchanged admitted model settings and exactly four development requests. A separate ordinary conversation lists and reads a synthetic document source in three further requests, retaining source-qualified references, partial-list status and text provenance in model-visible tool content and the transcript. It also checks that the chat tools and a plugin view add their new chats to the sidebar without a reload, while a one-shot prompt returns text in the plugin view without saving a chat. Reopening retains the same conversations without redispatching any request. No auxiliary requests are made. This journey accepts only the fixture provider.

Selecting `--provider openai` (supplied by `npm run test:agent:live`) explicitly permits paid API calls and requires a nonempty `TEST_OPENAI_API_KEY`. When that environment property is absent, live runs outside CI may read it from the current worktree's repository-root `.env`. An existing environment value, including an empty value, takes precedence and never falls back to the file. `CI=true`, fixture runs, help, and unsupported hosts never read the file. Only `TEST_OPENAI_API_KEY` is consumed: other entries are not injected into the environment, and dotenv content is parsed by Node rather than sourced or evaluated. Ordinary `OPENAI_API_KEY` and personal Pi credentials are not accepted. Missing test credentials, unsafe files, unsupported hosts, missing dependencies, unavailable Keychain access, or failed cleanup produce a nonzero blocked result. Install the pinned Rust toolchain and macOS native build prerequisites first. No paid calls are made by the normal runner, fast feedback, or fixture tests.

The optional `.env` is ignored by Git and belongs to each worktree. It must be an ordinary, non-symlink, single-link file no larger than 2 MiB; on POSIX it must belong to the current user and have mode `0600` (`chmod 600 .env`). Keep it private and never include its contents in logs or artifacts. To opt into copying the main checkout's `.env` into new worktrees, run `node tools/install-worktree-env-hook.mjs`. The installer uses the shared Git hooks directory without overriding `core.hooksPath` or replacing an existing hook; copying occurs only when the destination is absent, with mode `0600`. Hook installation is optional, not a prerequisite for tests or CI. It duplicates plaintext credentials across worktrees; environment-only secret injection remains supported.

The model is fixed to the catalog's API-key-capable `gpt-4.1-mini`, with thinking disabled. Live limits apply across both application launches: 24 requests, 1,024 output tokens per response, 24,576 reserved output tokens, a conservative cumulative 262,144 input-token reservation bound (UTF-8 request bytes plus image reservations), and 180 seconds after build. Each request is bounded to 60 seconds. A multi-request live assistant turn may wait up to 120 seconds within the unchanged shared deadline; fixture turns retain their 45-second bound. The no-cost fixture permits 64 requests, 65,536 reserved output tokens, 32 MiB per-request input/body/response limits, 256 MiB cumulative input reservations, and 300 seconds for long-input scenarios. `--max-requests`, `--max-input-tokens`, `--max-total-input-tokens`, `--max-output-tokens`, `--max-total-output-tokens`, and `--timeout` can lower these caps, not raise them. `--build-timeout` defaults to 900 seconds and permits up to 1,800. There are no automatic retries or shell-execution opt-ins.

Every run owns a private temporary home, workspace, app identifier, and credential namespace. Builds reuse the ownership-marked `client/target/agent-e2e-build/` cache under an exclusive lock held through both launches; Cargo configuration and credential files are not inherited. A stale `client/target/agent-e2e-build.lock/` blocks the run rather than being reclaimed. Remove it only after confirming the owning runner and native app have stopped. Build and app child environments exclude inherited secrets and personal configuration; the installed Rust toolchain remains a read-only build input. The live key stays in the loopback broker. Only its synthetic per-run bearer token traverses the application's production encrypted credential storage path. The `native-smoke` E2E harness explicitly selects a private, file-based macOS OS keychain at `agent-e2e.keychain` (or `agent-e2e.keychain-db`) inside the owned temporary root. Its random password is stored in a mode-0600 sibling file, never passed through JavaScript or command-line arguments, and retained with the keychain across restart. It neither changes the login/default keychain or search list nor falls back to personal credentials. This covers the production encrypted Storage and credential KeyStore paths with an explicit test OS keychain, not the user's login-keychain ACL/authorization or storage of the actual upstream API key. The broker enforces request/output/deadline limits and remains alive across restarts. Shell execution remains disabled. Plugin checks and activation are enabled only for the fixture-only `plugins` journey; the live broker rejects those tools. Local workspace navigation, file operations and the bounded onboarding tools remain available. On exit the runner launches bounded credential cleanup and removes only its owned temporary tree. A credential-cleanup failure retains the private tree and manifest for recovery instead of discarding the account inventory. An owned supervisor keeps the process-group identity alive until descendants are terminated, including when the application exits first. Uncertain process teardown retains the temporary tree and build lock; confirm all owned processes have stopped before recovering them. Forced host termination can prevent cleanup; do not publish leftover files or logs.

Stdout contains one allowlisted JSON result: outcome (`passed`, `blocked`, `product`, `provider`, `budget`, or `cancel`), fixed model, selected journey, run ID, completed phase count, cleanup status, and safe provider counts/usage/request IDs. Known native bootstrap stages, finite snapshot step/reason codes, and signed 32-bit credential OS status codes remain readable. Unknown assertion stages are represented by a SHA-256 digest rather than raw text. Optional native observations contain only control-presence booleans, bounded conversation/message/tool/draft-character and import-task/metadata-issue counts, and enumerated run states. Cleanup failures preserve the preceding outcome and code in `beforeCleanup`. Only actual upstream transport/protocol failures classify a failed live journey as `provider`; local request-contract violations remain `product`. Host build failures may include `build.reason` (`sccache-tempdir-unavailable` or `command-failed`) and `build.exitCode` (a numeric exit status or `null`). Build stdout/stderr is scanned with bounded buffers; raw app/build output, requests, credentials, and workspace snapshots are not exported. Only synthetic fixtures are used; review any additional local diagnostics before sharing them.

The [Diagnostics workflow](../../.github/workflows/diagnostics.yml) offers the paid `provider` selection only through explicit trusted-main dispatch and a pinned checkout. Before dispatching, configure the `agent-live` environment with required reviewers, main-branch restrictions, its dedicated `TEST_OPENAI_API_KEY` secret and explicit `PAID_DIAGNOSTICS_AUTHORIZED=true` authorization. Protect and review the default branch; these protections require repository administration and are not created by the workflow. There is no schedule, pull-request trigger, retry, shared cache, or raw-log upload. Only the runner step receives the environment secret; the retained artifact is its structured JSON result. A workflow definition alone does not establish approval or authorize a live run.

## Native iOS application journey

For changes to shared app or iOS build inputs, [PR verification](../../.github/workflows/verify.yml) requires both simulator journeys. The shared `xcode-27` runner uses Xcode 27.2 and iOS 27.2 to test the shell worker on an iPad (A16) and the [fold cycle on an iPhone Duo](#iphone-duo-workspace). [Release creation](../../.github/workflows/release-macos.yml) checks that the `iOS Simulator smoke` step passed for each affected PR’s final commit. It does not rerun these tests on the signing Mac. Each journey builds its own debug app, not the signed TestFlight build. The Duo build can reuse the iPad frontend only if the checkout is clean and both the revision and the generated files still match.

The journey builds and runs the actual application, not a platform library harness. It requires macOS, Xcode, XcodeBuildMCP, XcodeGen, CocoaPods, an available iOS Simulator runtime and the `aarch64-apple-ios-sim` Rust target. Use the pinned Volta toolchain.

Register one dedicated simulator per macOS account. Choose a device without a Situate Smoke app or data container. Then run the same command from any worktree:

```sh
xcodebuildmcp simulator-management list --enabled --output json
node client/scripts/test-native-ios.mjs --register-simulator <simulator-uuid>
node client/scripts/test-native-ios.mjs
```

The runner queues by simulator UUID across worktrees. It claims the simulator before consuming a build slot. Do not install apps, run older test runners, or use Xcode manually on the registered simulator. Worktree build outputs stay separate; the registered simulator and [compiler cache](#local-compiler-cache) can be reused. For a one-off run on an unregistered device, including in CI, pass `--simulator-id <simulator-uuid>`. One-off runs still require a fresh smoke installation and never uninstall an app.

A registered run leaves its smoke installation for the next run to clean up. After acquiring the simulator, the next runner checks the private journal in `~/.situate-coordination/ios-simulator/`. If necessary, it uses the previous smoke app to delete and verify the exact test Keychain accounts, then uninstalls only that app and checks that its containers are gone. It never erases the simulator. If ownership or cleanup cannot be verified, it refuses to install. Leave the journal, app and data container intact for recovery; uninstalling the app first can remove the account inventory without removing its keys.

The full run defaults to 15 minutes. Use `--timeout <seconds>` if a cold build needs more time. Simulator builds use a valid ad-hoc signature without a developer account; unsigned simulator apps cannot exercise Keychain custody correctly.

Filter the log for `ios-smoke-timing` to compare frontend and Xcode builds, simulator boot, installation, and each app launch, report and stop. Each launch except cleanup prints the app checkpoints it reached, even if its report times out. Use their JSON `timestamp` rather than the time GitHub Actions printed the line to measure time between checkpoints. If the exercise stops while closing a workspace, the failure can include an `ipcTrace` showing which close requests were still pending.

The first launch starts with no workspaces. The test creates a workspace in **Documents — Situate** through WKWebView, saves a synthetic API key, checks the model, opens both examples and enters a description in **About you**. Subsequent launches check that setup resumes, both first-chat suggestions appear and the description survives reopening. A separate workspace with unfinished setup from an earlier beta must offer a new workspace or a return to the workspace list, without starting a conversation or changing saved progress. A local HTTP server supplies the model list and responses; the test does not contact a live provider.

The exercise phase checks native files and Workers in a separate workspace through four fixture requests. It verifies that a schedule set to skip missed runs records an occurrence missed in the background without running it. The final launch verifies unchanged conversation state and deletion of the run's exact credential accounts.

For each background check, the controller presses Home and waits for UIKit to confirm that the smoke app entered the background. If the simulator acknowledges Home twice without that confirmation, the controller brings Settings to the foreground on the same simulator. It does not read or change settings, other apps’ data or unrelated credentials. The check fails without a fresh notification from this launch or if the smoke app resumes in a different process.

The test drives WebView controls, not system dialogs or the software keyboard. A passing run qualifies that debug application/runtime only. Physical-device background expiration, surviving-process suspension, locked/protected storage, minimum supported OS versions and production signing/distribution still require separate evidence. Browser and macOS VM passes cannot supply it.

### iPhone Duo workspace

To try the layout yourself, [run the app from Xcode](../../client/README.md#develop-in-xcode) on an iPhone Duo simulator running iOS 27.1 or later. Do not use the registered smoke simulator. In [Device Hub](https://developer.apple.com/documentation/xcode/interacting-with-your-app-in-device-hub), click **Closed** below the device. Open a chat, choose **… → Pane layout → Add pane to the right**, then return to the chat and select part of a draft. Click **Open**, **Partially Open**, then **Closed**. The panes should appear together, move clear of the fold, then return to the selected chat. Hold Option and drag the slider to vary the angle.

For the automated fold cycle, CI downloads [duoctl 0.2.1](https://github.com/skarol/duoctl/tree/v0.2.1) and checks both source files against pinned SHA-256 digests. To run it locally, put `duoctl` on `PATH` and use a simulator without an existing smoke installation:

```sh
node client/scripts/test-native-ios.mjs --simulator-id <simulator-uuid> --duo
```

The runner closes the phone before installation. On the final launch, the app splits a tab, selects a chat draft and checks the same panes as the simulator opens flat, folds partway, closes and opens again. After reopening, it opens a new tab and checks that the tab, pane and workspace menus appear and their first available items are reachable. The `duo-verified` checkpoint follows these checks. The simulator stays open.

### iOS shell preview

On Apple Silicon, build a shell kit for the same unused simulator, then pass the kit directory to the journey:

```sh
simulator=<simulator-uuid>
kit=$(node tools/run-coordinated.mjs --resource build -- bash client/scripts/build-ios-shell-preview.sh "$simulator")
node client/scripts/test-native-ios.mjs --simulator-id "$simulator" --shell-kit "$kit"
```

This adds three agent shell calls to the workspace exercise: write and pipe output, time out a running command, then read the retained changes from a fresh command. Use synthetic workspaces only. By default, the shell shares the app process and changes its working directory during execution.

To test the separate shell worker, add `--shell-worker` and use an iOS 26 or newer simulator. The controller sends the app to the background while a pipeline is blocked and checks that the partial write is in history before reactivating the same app process. The journey also dismisses and then confirms the close dialog with another shell command running. It verifies the retained changes after reopening the workspace and relaunching the app. Neither variant enables direct plugin process execution or ships in device or release builds.

## Frontend bundles

Production frontend builds report initial and lazy JavaScript sizes using [`bundle-report.mjs`](../../client/scripts/bundle-report.mjs). Initial JavaScript above 1,000,000 uncompressed bytes fails the build as a coarse code-growth safeguard; above 140,000 gzip bytes it produces a warning without failing. The initial graph includes shared static dependencies but excludes dynamic imports, even if they are triggered during startup. Missing or invalid build output still fails the check. These sizes do not measure native startup or first-use latency.

## Coverage

Local coverage is opt-in. On macOS, `node tools/test.mjs --coverage` measures Vue with the pinned Vitest coverage provider and Rust with `cargo-llvm-cov`. Install the pinned Rust/LLVM tools before running native coverage. A shared-host measurement does not qualify macOS behavior.

Reports live under `client/target/coverage/`: HTML and LCOV for the desktop and mobile app in `vue/`, the same reports for the support portal in `admin/`, and Rust LCOV in `rust.lcov`. Coverage does not execute signed-installation/update journeys or impose a universal percentage threshold. Inspect uncovered behavior rather than treating aggregate percentages as acceptance evidence.

The [Diagnostics workflow](../../.github/workflows/diagnostics.yml) provides explicit `coverage`, `design`, `visual`, `provider`, `signing`, `qualification-route` and `launch-check` selections on trusted main. These do not feed required verification or release results. Paid provider diagnostics additionally require protected authorization and the dedicated test credential; ordinary fixtures make no paid calls. No coverage-commenting workflow is active.

The `signing` selection tests Developer ID signing access in a temporary Keychain on macOS, using the protected `macos-release` environment. It does not build, notarize or publish an application or reserve a version. Run `node tools/signing-check.mjs` locally with the [Apple signing inputs](../../client/README.md#apple-distribution) to perform the baseline check.

On the disposable GitHub-hosted runner, the workflow uses the same temporary Keychain registration as release builds. It removes only its owned entry afterward, preserving other entries and their order. Local and self-hosted defaults do not change the search list.

The optional `--probe-search-list` comparison is restricted to disposable GitHub-hosted execution: it retains the unregistered baseline, appends its own Keychain and repeats both attempts, then confirms cleanup. Baseline failures remain nonpassing even if registered signing succeeds.

The `qualification-route` selection uses the protected `macos-release` environment with only its configuration and SSH inputs. It stages a synthetic feed under a fresh diagnostic identity, exercises the production route guardian and credential-free routing inspector, and checks normal TLS, private identity/feed hashes, public isolation and unchanged public feed. Cleanup failures remain blocking. It does not read retained candidates, reserve versions, build, notarize, publish or qualify application installation/update behavior. Route errors report bounded startup/callback/cleanup facts and allowlisted failure codes; they do not print SSH arguments or raw child errors.

### Diagnose macOS first launch

In GitHub Actions, dispatch **Diagnostics** on `main` with `selection=launch-check`. It uses the release runner type and the same desktop preflight and first-launch baseline query. Each sample reports its duration and one of: clear, dialog present, query timeout, query failure, or cancellation. A blocked sample fails the check without starting an app. Enable `launch_published_dmg` to also install and launch the pinned public `v2026.11.14` DMG when all samples are clear. It verifies the DMG and app digests, then uses the release's Gatekeeper, notarization ticket and first-launch checks. It does not build, reserve, sign, notarize, publish, or qualify a release; it does not exercise production routing or updates.

To run the same check locally without using the host desktop, run from a checkout in an unlocked disposable macOS VM with the pinned Node.js version and Accessibility and System Events access for the test runner:

```sh
SITUATE_NATIVE_EXECUTOR=vm node tools/qualification-launch-check.mjs --samples 10
SITUATE_NATIVE_EXECUTOR=vm node tools/qualification-launch-check.mjs --published-dmg --disposable-account
```

The signed DMG check refuses accounts that already have Situate application data or a running instance. If launch or cleanup is uncertain, use a fresh guest before repeating. Keep OS version and runner image in any comparison. Logs contain fixed status codes and timings, not dialog contents or raw subprocess output.

## CI gates

GitHub requires `PR verification` and the SonarQube Cloud app’s `SonarCloud Code Analysis` check for merges into `main`. The separate `SonarCloud` code-scanning check is not the quality gate. Automatic analysis runs without coverage data. To report coverage for both Vue applications, add an analysis token as the `SONAR_TOKEN` Actions secret, turn off automatic analysis in SonarQube Cloud, and set the `SONAR_CI_ANALYSIS` Actions variable to `true`. Run the [SonarQube Cloud workflow](../../.github/workflows/sonarcloud.yml) on `main` and confirm the report appears. Then verify that a PR below 80% coverage on new code fails the gate for coverage.

CI analysis runs on `main` and same-repository PRs. For Dependabot PRs, also add a project-scoped analysis token named `SONAR_TOKEN` under the repository’s Dependabot secrets. GitHub does not supply Actions secrets to those runs. Fork PRs do not receive the required check in this mode; keep automatic analysis if fork PRs must merge without a separate CI analysis path. SonarQube Cloud checks for at least 80% coverage on new code. CI combines the Vitest reports for `client/app/src` and `client/admin/src`. Both reports must contain source paths. Files outside those reports can count as uncovered unless [`sonar-project.properties`](../../sonar-project.properties) excludes them from coverage. Coverage exclusions do not affect static analysis.

The [PR verification workflow](../../.github/workflows/verify.yml) and [macOS release workflow](../../.github/workflows/release-macos.yml) use the same script-owned plans as local execution:

```sh
node tools/pipeline.mjs plan verify --source SOURCE_SHA --base BASE_SHA --output /PATH/TO/verify-plan.json
node tools/pipeline.mjs run verify --plan /PATH/TO/verify-plan.json
```

Use full commit SHAs and retain complete Git history. Plans report changed paths, suite IDs, execution hosts, relevance reasons and application impact before work starts. The Linux tool-container lanes are `policy`, `tooling`, `frontend`, `rust`, `browser` and `browser-webkit`. The last two run in parallel in GitHub Actions on the pinned Linux/AMD64 image. `browser` runs Chromium product flows and selected executor and website checks; `browser-webkit` runs the WebKit smoke suite. `docker-integration` uses host Node/Docker orchestration without a nested daemon. Native macOS work belongs to `tooling-macos`, `macos-code`, `macos-native` and `macos-compatibility`. A local macOS invocation launches the same Linux tool image for portable lanes; it cannot substitute native-host results for those container results. A missing selected host, failed suite, cancellation, absent receipt or unexpected skip fails aggregation. Rust, product-browser and Apple Silicon client lanes allow 1800 seconds per suite for cold builds and single-worker runs. Intel compatibility allows 2700 seconds per suite. The five-second quick budget is unchanged.

For relevant client changes, Verify requires two Windows jobs. `windows-native` builds the unbundled Tauri executable and runs the locked Rust workspace tests on `windows-2025` x64. `windows-arm64-native` builds the frontend and runs the locked client, core and Windows host tests on `windows-11-arm` with a native ARM64 compiler and test binaries. Only the frontend toolchain uses x64 emulation. Both jobs test the exact checkout without signing credentials or an interactive desktop. The runner labels do not establish which Windows releases the app supports.

The short-lived `windows-ci-x64-…` artifact records the checkout SHA, target, runner and toolchain versions, and executable hash. Neither job exercises WebView2 rendering or qualifies a release installer. A local Verify invocation cannot substitute for the hosted jobs.

In Verify, `tooling-macos`, `macos-code` and `macos-native` share one Apple Silicon runner and report separate results. For app changes, Verify runs all macOS source checks required for release. The `macos-compatibility` job runs on macOS 15 Intel. It tests launch and workspace reopening, then downloads and verifies the pinned dictation model and runs a synthetic sample through the real recognizer. The default local plan runs the launch and reopen steps as part of `client-native` instead of repeating them on the same Mac. To run the compatibility checks separately on the current Mac, use `node tools/test.mjs --suite client-native-compatibility` or `node tools/test.mjs --suite client-dictation-recognition`.

Before publishing, use an isolated Intel Mac with macOS 14 Sonoma to install and launch the exact signed candidate DMG. On the same system, exercise the update from the released predecessor with an existing test workspace and check that it reopens intact. Check dictation with a real microphone. The hosted job does not establish this coverage: GitHub [retired its macOS 14 images](https://github.com/actions/runner-images/issues/13518).

CI requires a new [changelog declaration](release-preparation.md) only for PRs that change client inputs. CI checks each PR against its own merge base; integrated suites may test the synthetic merge source. Supply `--declaration-head PR_SHA` when those commits differ. For a merge group, use `--declaration-heads '["FIRST_PR_SHA","SECOND_PR_SHA"]'`; the GitHub adapter resolves and fetches the associated PR heads with read-only access. CI validates each branch's declarations and commit messages at its own head. The integrated declaration set must preserve the exact files added by those branches. Becoming ready must trigger the complete ready-PR selection. Developer-only changes run their concrete consumers without a client fan-out or version reservation merely because a declaration exists. Genuinely unknown inputs retain visible conservative selection.

Before reserving a version, the Ubuntu job `pr-status` matches each squash commit on `main` since the last completed GitHub Release to one merged PR from this repository. It checks the latest Verify run for the PR’s final head commit through the GitHub Actions API. The run, `PR verification` and the Mac jobs and steps required by that PR’s changes must have passed. A partial rerun can retain successful jobs from an earlier attempt of the same run.

A PR does not need another run just because a different PR merged first. Direct pushes, ambiguous matches and missing or unsuccessful checks stop the release. A later PR cannot replace an earlier PR’s checks.

Linux suites run on the integrated release commit. The native source tests cover the individual PRs, so they can miss interactions between changes merged in parallel. The single release Mac builds and qualifies the signed packages from the integrated commit and handles TestFlight. [Windows installer verification](../../infrastructure/releases/README.md#windows-direct-releases) remains separate. Standalone full verification still executes its suites.

GitHub Actions runs one `Release macOS` workflow at a time, from planning through publication. A newer push replaces the pending run without cancelling the active run. Each run keeps its push commit even if `main` advances. Source lanes can still run in parallel within a run. After native package verification, the creator attests the completed GitHub Release inventory. The Ubuntu publication job verifies that attestation and every downloaded asset for the exact release ID before activating the feeds. It reads its credentials from the protected `macos-publication` environment. [Manual publication](../../infrastructure/releases/README.md#when-a-hosted-release-fails) shares the release effects lock.

Pausing creation stops it before release-only planning and checks. Hosting readiness and compatibility checks still apply to the selected release. Hosted production builds cache compiler objects and public Cargo downloads, never packages or credentials. The universal release cache can carry across runner image updates when the compiler, SDK, macOS and Cargo inputs still match. Each architecture reports its Cargo wall time and, when the cache is active, compiler-cache counters.

Exact-package installation/update qualification always runs against the signed bytes. Its 30-minute worker budget includes desktop acquisition; native commands have separate category deadlines. Fixed-code stderr progress identifies desktop waiting/acquisition, qualification phase, command category and timing. Upgrade failures include the failed journey step, any available accessibility failure category, and the app’s bounded updater event codes since predecessor launch. Raw app logs, accessibility output and subprocess output are not published. Cleanup runs independently of cancellation and telemetry failures; uncertain ownership blocks successful qualification. See [creation configuration](../../client/README.md#build-and-verify), [failed release recovery](../../infrastructure/releases/README.md#when-a-hosted-release-fails) and [exact-release publication](../../infrastructure/releases/README.md#plan-and-run-publication).

The intended required aggregate is `PR verification`. Required checks, protected refs/tags, environments and credential scopes need separate repository administration. Unattended release creation/publication is not qualified or provisioned merely by installing the workflow files. Local execution always requires exact plan confirmation. Enable unattended operation only after those controls and real qualification have been verified.

### Independent dependency monitoring

Externally changing advisory checks run separately from PR and release prerequisites. Run them locally with:

```sh
python3 tools/pipeline-container.py monitoring --report-directory test-results/dependency-monitoring
```

The [monitoring workflow](../../.github/workflows/dependency-monitoring.yml) supports explicit dispatch. Its Monday 08:23 UTC schedule performs scans only when the repository variable `DEPENDENCY_MONITORING_WEEKLY=true` has been deliberately enabled; the schedule is not standing authorization to enable other automation. The local command and workflow use the same pinned tool image to check lockfile-based npm advisories and macOS Cargo advisory graphs. Reports remain independent of required source verification. A new upstream advisory must not turn an unrelated PR red. Source-bound license, dependency-source and secret policies remain verification requirements.

[Dependabot](../../.github/dependabot.yml) remains the security-fix PR mechanism. Its configuration alone does not enable dependency-graph access, alerts or security updates; verify those repository settings separately. Inspect advisories even when no fix PR is available. Monitoring and Dependabot do not replace secret scanning.

### History storage tests

The core suite covers history initialization, external content changes, object reuse, publication and flush failures, and reopening a workspace in a separate process. Native Windows tests also exercise filesystem sharing errors, retained identities under a restricted token, and recovery when a workspace is moved from a path too long for its Git history.

Tests with READONLY hardlink aliases retain their synthetic fixtures at the printed temporary paths, including on failure. Automatic cleanup could change attributes through an outside alias. The subprocess tests check readability after reopening, not persistence after power loss. Restricted-token execution does not establish equivalence to every account, security descriptor or filesystem configuration.

The opt-in Apple synchronization-batch check needs a second writable filesystem distinct from `TMPDIR`, such as a disposable APFS RAM volume. It creates temporary fixtures on both filesystems and verifies their separate final barriers. After provisioning the second filesystem, run from the repository root:

```sh
SITUATE_TEST_SECOND_FILESYSTEM=/Volumes/TestScratch node tools/run-coordinated.mjs -- cargo test --manifest-path client/Cargo.toml -p situate-core --locked durable_storage::sync_batch::tests::distinct_filesystems_receive_independent_barriers -- --exact --ignored
```

### Linux tool image and caches

Portable tooling, Rust, frontend and browser checks, advisory monitoring and locked visual checks use the digest-pinned `ghcr.io/getsituate/situate-ci-linux` image. It is a CI host, not a Linux product target. The [image guide](../../client/docker/ci-README.md) describes its inputs, cache policy and runtime contract. A version 2 `tools/ci-image.lock.json` binds a multi-architecture index, its AMD64/ARM64 platform set and the tool-input fingerprint. Ordinary checks use the host architecture; visual reference checks remain on AMD64. Version 1 locks retain their existing AMD64 selection until a verified index is pinned. Mismatched inputs fail rather than falling back to an unreviewed tag.

The image contains tools, libraries, retained license notices and corresponding-source archives, not application code or project credentials. Install worktree-local dependencies through the repository scripts. Caches are build/download optimizations, never evidence that a suite ran. Do not cache credentials, private fixtures, reports, host homes or `node_modules`. Untrusted PRs must not replace trusted shared caches.

Public image visibility and anonymous access to the exact pinned digest must be verified before activating consumers. Do not supply personal tokens to untrusted code or use privileged PR events to work around a private image. Preserve the [notices and corresponding-source obligations](../../client/docker/ci-NOTICES.md) when rebuilding or distributing it.

### Updating the image

When changing an image input, [build and publish the image locally](../../client/docker/ci-README.md#publishing-the-image) from the reviewed branch. Include the new public index digest and matching input fingerprint in the same PR as the input changes. The Verify workflow consumes the published image; it does not build or publish it.

<a id="mobile-ci-disabled"></a>

### iOS beta and deferred platforms

The [iOS Simulator journeys](#native-ios-application-journey) run in the shared ARM64 Verify job. Release creation also signs and uploads the [internal iOS beta](release-preparation.md#ios-beta-archive). Neither step establishes physical-device workflow qualification. Android and Linux desktop have no active native jobs or product packaging.

## Localization checks

Product translations live in `client/packages/localization/src/catalogs/`. Each language combines its base, UI and native catalogs. Keys must be unique within a language and present with nonempty values and matching interpolation parameters in every supported language. Use `@situate/localization` for translated text and workspace-dependent display formats; native user-facing errors carry message keys and parameters instead of English sentences.

```sh
cd client
npm run check:localization
```

The check also inspects product Vue, TypeScript and CSS sources for literal interface text and invalid translation-key use. It runs during product checks/builds and in the client script unit suite. This is a syntax and supported-source-flow check, not a proof of arbitrary cross-module data provenance. User documents and conversations are not translation catalogs, and the independent design workshop is not part of the product localization check.

Product Playwright tests import `test` and `expect` from `client/app/tests/browser/test.ts`. The shared automatic fixture defaults to key-only rendering and audits rendered text and accessibility attributes during each test. It retains detected violations even if a dialog closes or the page navigates. User content, formatted values and external identities require narrowly scoped content boundaries; these do not exempt unrelated controls or accessibility labels.

Use `test.use({ localizationMode: 'real' })` for tests whose assertions depend on actual language or text geometry. Keep layout checks in real-language mode: a key's length is not representative of its translation. The runtime audit covers states reached by a browser test; catalog and source checks remain necessary for other states.

## Automatic Pi feedback

The project extension loads when Pi trusts this checkout. Pi must run under Node 24 or newer. Run `/reload` in an existing session after adding or changing it. It runs the five-second, dependency-free quick profile at `agent_before_settle`, after ordinary agent work and queued continuations finish—not after each tool call or low-level `agent_end` event.

The extension delegates staged, unstaged, untracked non-ignored, and committed changes since the activity's starting commit to the central runner. This includes documentation, requirements, and Pi resources outside `client/`. An empty selection does not run tests or produce success feedback.

It runs the fast profile with the repository's Volta-selected Node and npm, independently of the Node version running Pi. To execute the selected checks explicitly without session result reuse:

```sh
volta run node tools/test.mjs --quick --changed --base <starting-commit> --json --pi-package-root <running-pi-package>
```

Volta must be available on `PATH`; there is no fallback to Pi's or the system's Node executable.

The starting commit is captured before the agent begins, so changes committed during that activity still select checks. Pre-existing local changes are included too. Selection and the quick deadline stay in the central runner. The extension also applies a deadline covering toolchain lookup and runner startup. It does not run Vue tests, typechecks, Rust tests, or dependency installation automatically. The current quick allowlist executes its checks each time; longer suites and optional result reuse belong to explicit feedback runs. A quick pass is not evidence that those longer suites passed.

Successful results appear only in the UI status and are stored as session metadata with report and log paths; they do not enter model context or request another response. Mixed reports identify reused successes separately from executed checks; an entirely reused successful selection is silent. Failures appear in the transcript and enter model context. A failure gives the agent **one automatic follow-up per user request** to fix its regressions or report existing failures and missing prerequisites, followed by a recheck. A failed recheck stays visible without another repair turn. A budget overrun is visible but does not request an automatic repair turn; move the slow check to a longer-running suite. Work continued by another extension can require another check, but cannot replenish this repair allowance.

Full reports and logs are saved in private temporary directories outside the checkout. Failure feedback includes their paths and a diagnostic excerpt of at most 24 log lines or 2,000 characters. Recognized error lines take precedence over trailing output from successful suites. Treat logs as local development data and review them before sharing. Checks are serialized within one extension instance, not across separate Pi processes or manual runner invocations; use separate worktrees for editing agents.

Use Pi's interrupt key (normally Escape) to cancel a running check in the TUI, or `/cancel-unit-tests` in any mode. Cancellation, session replacement, and reload do not start repair turns. For SDK/RPC callers, send `/cancel-unit-tests` as a **prompt**, not as steering or follow-up input. Pi currently exposes no operation signal during final settlement, so a generic SDK/RPC abort alone does not stop this boundary's test process; use the cancellation command before aborting the session.

Set `SITUATE_AUTO_TESTS=0` before starting Pi to disable automatic checks. Workers marked with `PI_SUBAGENT_WORKER=1` also leave testing to their caller. Neither setting disables explicit runner commands.

Before creating a pull request, run focused tests and checks for the changed behavior, as described in [`AGENTS.md`](../../AGENTS.md). The broader PR verification plan runs in CI, without a mandatory duplicate local run. The unfiltered command remains available for explicit full-host verification. A desktop release additionally requires the integrated macOS and Windows checks and qualification of the release artifacts. Deferred suites are run explicitly when relevant, not as an unconditional PR gate. There is no test commit hook or interception of Git commands.

## Results and automation

```sh
mkdir -p test-results
node tools/test.mjs --unit --changed --json > test-results/suite.json
node tools/test.mjs --changed --base origin/main --timeout 1200 --json > test-results/suite.json
```

With `--json`, stdout contains one JSON object; child output and progress go to stderr. `test-results/` is ignored by Git. Keep reports in an ignored directory or outside the checkout: shell redirection creates its output file before selection, so an untracked report in the source tree would itself count as a change. Plans contain the profile, changed files, selected projects, and suite commands. Execution reports add overall `status`, wall-clock `durationMs`, parallel dependency preparation `setupDurationMs`, and per-suite `results` with stable IDs, category, status, exit code, and duration. They do not embed test logs or environment variables. `--list --json` returns a plan without running tests; `--help --json` returns structured help.

When `--success-cache` is enabled, progress output explains why a suite ran instead of reusing a result. Each result's `cache` object provides the same reason as a stable `reason` code and, where relevant, a repository-relative `configuration` path. For executed suites, `recorded` indicates whether the new success was stored; `recordingReason` explains a refusal or storage failure. A cache miss or unsupported configuration does not change the suite's status or exit code. Cache records themselves contain only the input digest, not these diagnostics.

Exit codes:

- `0`: every selected suite passed, a local `no-tests` selection, help, or a listed plan.
- `1`: at least one suite failed or timed out, or an empty selection when `CI=true` or `--require-tests` is set.
- `2`: invalid options, Git/base resolution failure, or an unclassified test inventory.
- `130`, `143`, `129`: interrupted with SIGINT, SIGTERM, or SIGHUP respectively.

The default timeout is 600 seconds **per suite**. A timeout terminates that suite and continues with the next; interruption cancels the run and marks remaining suites `not-run`. Termination signals the suite process and discovered descendants before escalation, with process-identity checks and a bounded wait for output pipes to close. A cleanup diagnostic requires checking for remaining test processes before another run. The runner never stops unrelated development sessions or automatically reclaims application/build locks.
