# CI and releases

[← Back to README](../README.md)

Maestro follows [Semantic Versioning](https://semver.org/). Set the version
in `Cargo.toml` and commit the matching `Cargo.lock`; Git tags use the
`vMAJOR.MINOR.PATCH` convention (or a prerelease such as `v0.8.0-rc.1`).
The [GitHub Releases page](https://github.com/vm75/maestro/releases) offers
versioned AArch64 musl tarballs, static x86-64 Linux binaries with the
embedded Svelte UI and helper, and stable `aarch64-3.10` Entware IPKs.
Each artifact has a SHA-256 checksum file.

Pull requests targeting main run component-scoped, read-only CI. The required
`PR validation` check aggregates the selected suites. A manual CI dispatch runs
all suites. Pushes to feature branches do not automatically run CI.

## Automatic release tags

After a merge to main, a lightweight separate workflow checks the Cargo version
and lockfile. PR version checks reject regressions and reused tags. Before
creating a new stable tag, the workflow verifies the exact merged commit,
base and successful PR validation. Existing tags are left untouched. Prereleases and versions with
build metadata require manual tags. Main does not rerun PR regression suites.

The tagging job uses a short-lived GitHub App installation token scoped to this
repository with **Contents: write**. GitHub's built-in `GITHUB_TOKEN` cannot
trigger the tag-push release workflow; an App token can. PR checks have no
release credentials.

### One-time GitHub App setup

1. Create a GitHub App under your account's **Settings → Developer settings →
   GitHub Apps**. Use the repository URL as its homepage, disable webhooks, and
   restrict installation to your account. No App server or OAuth callback is needed.
2. Set **Repository permissions → Contents → Read and write** and install the App
   on **only Maestro**.
3. In the repository's **Settings → Secrets and variables → Actions → Variables**,
   create `RELEASE_APP_CLIENT_ID` with the App's **Client ID**.
4. Generate a PEM private key in the App's **Credentials → Key pairs** section
   (older layouts use **Private keys → Generate a private key**). Store the entire
   PEM, including its BEGIN/END lines, as the Actions secret
   `RELEASE_APP_PRIVATE_KEY`. Never commit the PEM or paste it into an issue.

See GitHub's [App authentication guide](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/making-authenticated-api-requests-with-a-github-app-in-a-github-actions-workflow).
Missing credentials fail the tagging job with a setup message only when a new tag
is needed; PR checks are independent of tagging.

## Release publication

Pushing a version tag starts a separate release: version and ancestry
validation, verified PR validation, AArch64 router and x86-64 Linux musl
builds, installer packaging, checksum verification, and GitHub
Release publication. Tags must match Cargo's version and point to commits
already merged into `main`. A prerelease tag publishes a GitHub prerelease.
IPKs are published only for strict stable `vMAJOR.MINOR.PATCH` tags. The
Linux installer and update timers track stable releases. The IPK builder uses the existing
static musl binary and gzip-tar IPK archives supported by Entware. `maestro upgrade` on a
live Asuswrt-Merlin router verifies the stable IPK checksum before invoking
`opkg install`, or prints the manual command if it cannot install.
No release workflow installs anything onto a router automatically.

PR integration tests install nginx.org stable packages from its signed Ubuntu
repository using the shared setup action. The bundled nginx configuration
requires nginx 1.25.1+ with the HTTP/2 module; the setup checks both before tests.

## External Entware builds

NGINX and other manually built Entware tools are maintained and published in
[vm75/toolbox](https://github.com/vm75/toolbox). Maestro no longer contains
the NGINX builder, build workflow or dedicated Entware toolchain image workflow.
On the router, `maestro toolbox list` shows the latest compatible version of
each tool; `maestro toolbox list --all` lists all distinct versions.
`maestro toolbox install TOOL` or `maestro toolbox install TOOL-VERSION`
verifies and installs the complete IPK bundle. Exact release tags also work.
See [installation](installation.md#router-only-toolbox-packages).
Maestro CI still installs upstream nginx for configuration/integration tests.

## Publish the next release

1. Update `Cargo.toml` using Semantic Versioning, refresh `Cargo.lock`,
   and update `CHANGELOG.md`. Run local checks and the release build.
2. Merge the validated version PR into `main`. With the App configured, the
   separate tagging workflow creates the stable tag and starts release publication.
3. For a manual release or prerelease, from the updated `main`, create and push
   an annotated tag after verifying CI:

```sh
git switch main
git pull --ff-only
git tag -a v0.8.1 -m "Maestro v0.8.1"
git push origin v0.8.1
```

Replace `v0.8.1` with the actual new version. Never reuse or move a published
tag; issue a new patch version for corrections. GitHub Actions performs the
release build when the tag is pushed.
