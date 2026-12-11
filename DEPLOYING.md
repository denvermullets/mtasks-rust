# Deploying

This repo ships two separate things: the **desktop app** (JAIT.app, which includes the Terminal Host), and the **shared core** that the Android app builds against. Each has its own version. The Rails server lives in its own repo.

## Desktop app

**One-time setup on the release Mac:** run `mise install`, put the Developer ID Application identity in the keychain, add the `notarytool` keychain profile `BrokenColony`, and give `gh` a Keychain token (see `scripts/lib/publish-steps.sh`). Details are in [docs/desktop-run-notes.md](docs/desktop-run-notes.md).

1. Bump the version in `Cargo.toml`, in **both** `[package]` and `[package.metadata.bundle]`.
2. Add a `## X.Y.Z · <date>` section to `CHANGELOG.md` (`/changelog`). Its notes become the release notes.
3. Commit. The release script refuses to run on a dirty tree.
4. Run `mise exec -- ./scripts/release.sh`.

`release.sh` runs the tests, then builds, signs, notarizes and staples the app. It then publishes the release to `denvermullets/jait-releases` and pushes the `vX.Y.Z` tag. Installed apps pick it up through their own update check (`latest.json`). If the publish step fails, the build is kept and the script prints a retry command, so there's no need to rebuild.

There is no `--force`. To fix a bad release, **bump the version**; never overwrite a published one.

## Shared core (`core-v*` tags)

The Android app pins `jait-ffi` and `jait-term-ffi` to a git tag (ADRs 0013, 0017). Cut a new tag only when the phone needs a core change.

1. Commit the change, with its tests passing (`cargo test -p jait-term-ffi`, `cargo test -p jait-ffi`).
2. Pick the version. Core tags are semver and independent of the desktop version. On 0.x, a breaking FFI change (removed or renamed call, changed signature) bumps the minor; anything else bumps the patch.
3. Tag and push the tag:
   ```sh
   git tag -a core-vX.Y.Z -m "core-vX.Y.Z: <what changed> (<issue>)"
   git push origin core-vX.Y.Z
   ```
4. Bump the tag in mtasks-android. See its `DEPLOYING.md`.

## Order when both sides change

A Host serves phones on its own protocol major or one major older. So if a change touches the Host protocol (`jait-proto`):

1. Release the **desktop** first.
2. Then release the phone.

A phone that's newer than its Host shows "update JAIT on the Mac" instead of working.
