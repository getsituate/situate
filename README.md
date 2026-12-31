<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="design/brand/assets/wordmark-light.svg">
    <img src="design/brand/assets/wordmark.svg" alt="Situate" width="220" height="59">
  </picture>
</h1>

<p align="center">An open-source app for organizing your notes and tasks with AI.</p>

<p align="center">Work with your own context, carry out organizational tasks, and build tools for the way you work.</p>

<p align="center">
  <a href="https://getsituate.com/#download">Download for macOS or Windows</a> ·
  <a href="#documentation">Documentation</a> ·
  <a href="#contributing">Contributing</a>
</p>

![Birthday plans open in Situate beside a request to draft a reply to Maya and add the key handover to the calendar.](website/media/workspace.webp)

## What you can do

### Work with your notes

Develop ideas in conversation, find information in your workspace, and revise or combine notes. Save the result as text you can keep using, with file history available to review earlier changes.

### Move tasks forward

Capture commitments, update task files, and work through priorities using relevant notes and context. Situate supports your working method rather than requiring a particular organizational system.

### Create your own tools

Describe a tool or workflow you need and ask Situate to develop a plugin. Plugins can add callable tools, custom views, working-method guidance and connections to external services. Their capabilities depend on the service interfaces, permissions and local tools available.

The [Product Capability Catalog](docs/product-capability-catalog/README.md) records support, prerequisites, evidence and known gaps for individual workflows. Email and calendar workflows require separately configured, authenticated plugins; Situate does not bundle native email or calendar connectors.

## Status and direction

Situate is publicly available for **macOS** and **Windows 10 (22H2) or later**. [Download](https://getsituate.com/#download) the universal Mac disk image or the Windows installer for x64 or ARM64. Both desktop apps include an updater.

Internal testers can install the beta through **TestFlight** on **iOS 26 or later**. Linux desktop and Android remain deferred.

Notes and tasks live in local workspace files. AI features require configured access to a supported model provider; provider charges may apply, and workspace content used for AI requests can be sent to that provider. See [AI access and supported authentication](client/README.md#workspace-ai-access-and-chat).

Plugins are trusted code, not sandboxed extensions. They can access files, run local programs and perform external actions without per-action confirmation. Review generated code and results, and only enable plugins you trust.

The optional [sync pilot](client/README.md#sync-pilot) is available in macOS direct releases and the internal iOS beta, but not on Windows. Sync is off by default. Keep a separate backup: we may reset or delete online copies during the pilot.

Document management is not yet supported. The managed AI services described in the [product direction](docs/product-concept.md) are not yet available.

## Build from source

For a native Windows build, see the [Windows prerequisites](client/README.md#prerequisites) and [installer instructions](docs/development/testing.md#windows-installer-preview).

The following macOS setup requires Git, Python 3, [Volta](https://volta.sh/), Rust through rustup, and Xcode with its Command Line Tools. Volta selects the repository-pinned Node.js and npm versions; the client pins its Rust toolchain. Follow the [setup guide](docs/development/README.md) and [native prerequisites](client/README.md#prerequisites) before running:

```sh
git clone https://github.com/getsituate/situate.git
cd situate
node tools/npm-ci.mjs
node tools/npm-ci.mjs client
cd client
npm run dev:client
```

This starts the local development app. Pi, Herdr, an AI subscription and model credentials are not required to build or test it. Model access is needed to use AI features.

## Contributing

Bug reports, usability feedback, documentation fixes and code contributions are welcome. [Open an issue](https://github.com/getsituate/situate/issues) with the app version and build number, operating system version, steps to reproduce the problem, and what you expected to happen. Use synthetic examples and remove personal content, credentials and private paths from screenshots and logs.

For code changes, start with the [developer setup](docs/development/README.md), follow the [repository guidelines](AGENTS.md), and run focused checks for the behavior you change. The [test guide](docs/development/testing.md) explains test selection and prerequisites; the [Verify workflow](https://github.com/getsituate/situate/actions/workflows/verify.yml) runs the broader PR verification plan. Discuss substantial feature or architecture changes in an issue before implementation.

Report vulnerabilities confidentially through the [security policy](SECURITY.md), not in public issues.

[![SonarQube Cloud quality gate for main](https://sonarcloud.io/api/project_badges/measure?project=getsituate_situate&metric=alert_status)](https://sonarcloud.io/dashboard?id=getsituate_situate)

## Documentation

- [Product capabilities](docs/product-capability-catalog/README.md) — workflows, prerequisites and current limits.
- [Product direction](docs/product-concept.md) — intended scope and business model.
- [Development and testing](docs/development/README.md) — setup, app commands and optional agent tooling.
- [Architecture](https://getsituate.github.io/situate/) — system structure and technical decisions ([source and build instructions](docs/architecture/README.md)).
- [Goals and requirements](requirements/README.md) — product decisions, acceptance criteria and catalog viewer.
- [Brand handbook](design/brand/README.md) — visual identity, Bend artwork and voice.

## License

Original software and documentation use the [MIT License](LICENSE). Original illustrations, Bend, wordmarks and app-icon artwork by Situate contributors use [CC BY 4.0](LICENSES/CC-BY-4.0.txt). Third-party material retains its own licenses and notices.

See [Licensing and reuse](LICENSING.md) for scope and attribution requirements, and the [trademark policy](TRADEMARKS.md) for use of Situate's name and identity. The copyright licenses do not grant permission to impersonate the project or its official services.
