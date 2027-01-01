# Prepare changelog declarations

Add a versionless declaration in `changes/` when a pull request changes the client. CI checks changed paths, including app code, bundled assets, localization and client dependency files. Documentation, tests and developer tooling alone need no declaration. Dependabot PRs from this repository need no declaration if they change only supported npm or Cargo manifests and lockfiles. CI checks each PR separately in the merge queue and validates any declaration a PR adds.

A declaration contains reviewed public entries in every language from `client/packages/localization/locales.json`, or an empty entry list with an internal reason. An empty changelog does not mean that the application needs no release.

Use the repository's [Volta toolchain](README.md#install-volta).

## Author and review a declaration

For a client change with no user-facing effect:

```sh
node tools/change-fragments.mjs author --id improve-build-inputs --reason "Build-input validation only; no user-facing changes."
```

Omit `--id` to generate a unique identifier before the PR exists. Do not reuse an identifier already present on the base branch. Keep reasons non-sensitive: the declaration itself is committed, although its reason is excluded from public release assets and app history.

For public entries, supply a JSON file containing one locale object per supported language:

```sh
node tools/change-fragments.mjs author --id keep-drafts --stdin < /PATH/TO/localized-draft.json
node tools/change-fragments.mjs validate --id keep-drafts
```

Each locale object uses this structure; the input file wraps those objects under locale keys such as `en` and `de`:

```json
{
  "title": "Changes",
  "entries": [
    {
      "id": "keep-drafts",
      "type": "fixed",
      "platforms": ["macos"],
      "title": "Keep drafts",
      "paragraphs": ["Drafts remain available after switching views."]
    }
  ]
}
```

Types are `new`, `changed`, `fixed` and `important`. Entry IDs are lowercase kebab-case strings, at most 80 characters long. The declaration validator currently accepts only `["macos"]` for new entries. This restriction applies to changelog metadata, not to the [Windows installers](../../infrastructure/releases/README.md#windows-direct-releases) included in the same release. Historical catalogs retain their original platform metadata. Use plain text without HTML. Describe implemented effects, required actions and limitations, not plans or commit lists.

In the PR review, check that the English text describes the implemented behavior and that each translation preserves the facts, limitations and warnings. CI checks the structure, required languages, entry order, IDs, types and platforms; it does not check what the text means.

Commit the completed declaration with the change. To validate the range locally, use full commit SHAs, with an ancestral base such as the PR merge base:

```sh
node tools/change-fragments.mjs validate --base BASE_SHA --head PR_HEAD_SHA
```

Use a new declaration to correct an existing one. Finalized release catalogs stay unchanged.

## Generated release inputs

[Release creation](../../client/README.md#build-and-verify) assigns the public CalVer version and Apple build number after merge. Do not bump tracked versions, create a release-note commit or run a note-writing agent during a release.

Assembly selects committed declarations since the preceding completed GitHub Release. Drafts, reservations and failed candidates do not assign declarations. Later releases retain completed GitHub Release history even if the host never promoted that version. Legacy committed catalogs remain readable without retroactive imports or rewritten prose.

The creator writes `release-inputs.json` and `situate-release-history.json` outside tracked source. The input manifest binds source, baseline, version, build, tag, fragment identities and catalog hashes. Its catalog file SHA-256 includes the final newline; the existing signed `releaseContent` digest hashes the canonical catalog without that newline. Both frontend and native packaging consume the same generated catalog bytes before signing. Newly assembled candidates omit the optional display date; historical dates are preserved.

The app bundles the current candidate and finalized earlier versions. **What’s new** lists only releases with public entries at or below the installed version, newest first. It works offline and never opens automatically.

GitHub release notes group the current release’s English entries under Important, Features, Changes, and Fixes, in that order. A release without public entries gets a generic technical-changes note. You can edit the visible notes after publication. Leave the hidden release identity comment and all assets unchanged. Publication copies the exact sealed assets; it does not regenerate history.

After successful macOS publication, the Slack release notification includes reasons from the declarations assigned to that release. The notifier reads those declarations from the release’s source revision and checks them against the sealed inputs. If the reasons cannot be verified, it sends the release notification without them. Slack’s text limit may truncate long lists of reasons. The reasons are not copied into public release notes or assets.

### Release-assigned workspace requirements

Migration 3 took its minimum app version (`2026.11.27`) from its first completed release. Keep its ID in `client/crates/situate-migrations/release-minimum-versions.json` and carry the published assignment forward in `release-inputs.json`. Drafts and failed candidates do not change it.

Migration 4 declares a fixed minimum of `2026.12.42` in Rust. Do not assign it a version from the release manifest. Check that the release supports [reader epoch 4](../architecture/08-cross-cutting-concepts/workspace-migrations.adoc) and that earlier releases refuse a migrated workspace without writing to it.

Migration 5 declares a fixed minimum of `2026.12.73`. The release must include reader epoch 5. Verify the upgrade from an epoch 4 workspace with plugins, including drafts and configuration, and verify that an epoch 4 reader refuses the upgraded folder without writing. Do not assign this migration a version in the release manifest.

## iOS beta archive

Every [release creation run](../../.github/workflows/release-macos.yml) that creates a GitHub Release also builds and uploads the internal iOS beta. The shared `xcode-27` ARM64 job uses Xcode 27.2 for both builds. The iOS beta reuses the reserved source, version and build number, and still requires iOS 26 or later. Configure these secrets in the protected `macos-release` environment before merging changes to the release workflow:

| Secret                                                                        | Value                                                                                                                                                           |
| ----------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `APPLE_TEAM_ID`                                                               | Apple developer team for the app and shell worker.                                                                                                              |
| `APPLE_IOS_DISTRIBUTION_P12_BASE64` and `APPLE_IOS_DISTRIBUTION_P12_PASSWORD` | An Apple Distribution certificate with its private key, as a Base64-encoded password-protected `.p12`. A Developer ID certificate for macOS does not work here. |
| `APPLE_IOS_APP_PROFILE_BASE64` and `APPLE_IOS_WORKER_PROFILE_BASE64`          | Base64-encoded App Store provisioning profiles for `com.getsituate.app` and `com.getsituate.app.shell-worker`. Both must include the distribution certificate.  |
| `APPLE_API_KEY`, `APPLE_API_ISSUER`, `APPLE_API_PRIVATE_KEY`                  | An App Store Connect API key with upload access to Situate.                                                                                                     |

The archive uses the same `SITUATE_SYNC_SERVICE_NAMESPACE` variable in `macos-release` as the [macOS sync pilot](../../client/README.md#sync-pilot). A missing or malformed namespace stops the build before signing.

The release job signs and checks the IPA before uploading it to App Store Connect. It does not publish the IPA as a GitHub Release asset or workflow artifact. An iOS failure fails the release job, but the desktop publication can still proceed if the job already created the GitHub Release. If delivery is uncertain, check the exact build in App Store Connect before running another upload. A successful upload is not yet a processed TestFlight build.

### Configure internal TestFlight distribution

1. Complete [Apple's export compliance determination](https://developer.apple.com/help/app-store-connect/manage-app-information/determine-and-upload-app-encryption-documentation/) for the signed app and intended distribution. Include the app's linked cryptographic libraries, including `rustls` for HTTPS, `ring` for local AES-256-GCM storage and the end-to-end encryption used for workspace synchronization. Neither the use of AES nor the absence of a proprietary cipher establishes an exemption.
2. The internal iOS beta archive sets `ITSAppUsesNonExemptEncryption` to `NO`. Recheck the determination for end-to-end synchronization before uploading the first sync-enabled build and whenever cryptography or distribution changes. If Apple requires documentation for a later build, set the value to `YES` and include the approved `ITSEncryptionExportComplianceCode`.
3. Enable [automatic distribution](https://developer.apple.com/help/app-store-connect/test-a-beta-version/add-internal-testers/) for the intended internal TestFlight group. Apple distributes eligible builds after processing. External testing has a separate review process.

## Published migration checkpoint

Content assignment, compatibility and host availability have different baselines. Completed public GitHub Releases count as published app versions for compatibility, even without host promotion. The host inventory remains authoritative for website/update availability and the installed predecessor used in updater qualification.

Direct macOS qualification reads `releases/migration-checkpoint.json` from the tool checkout's committed `HEAD`. This pins a publication version, source revision and stored-manifest SHA-256, not migration correctness. The verified-SSH history response projects qualification fields from those exact immutable manifest bytes. Every attested predecessor must remain present with its exact version, revision and manifest digest; only covered predecessors may omit local Git objects. The checkpoint source and uncovered publications still require local ancestry, unchanged migration implementation bytes and preserved registry/module prefixes. The only byte-change exception is the [exact one-way `m0002_conversation_history` validation correction](testing.md#workspace-migration-checks).

Missing history, checkpoint proof or required Git objects blocks qualification. The complete host inventory remains the race/reconciliation baseline. These checks do not replace released-data fixtures, mixed-version tests or native upgrade qualification; see [release compatibility verification](testing.md#release-compatibility-verification).

## Retained historical preparation state

Older releases used `releases/VERSION/release.json`, locale files under `client/packages/localization/src/catalogs/releases/VERSION/` and private `.release-preparation/VERSION/` drafts. Preserve their hash-bound bytes and existing readers. New releases use declarations and generated inputs instead.

If an old preparation session or completion was interrupted, retain its `local-session.json`, `completion.json`, recorded pane, drafts and Git locks. Inspect the recorded process, commit and files before removing a stale lock or restoring anything. Do not discard drafts, reset user edits, or start another agent merely because the previous outcome is uncertain. See the [publication recovery runbook](../../infrastructure/releases/README.md#interrupted-legacy-local-publication) for external operations.
