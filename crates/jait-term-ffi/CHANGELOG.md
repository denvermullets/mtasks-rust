# jait-term-ffi release notes

Core releases are git tags named `core-vX.Y.Z` (ADR 0017); the crate version matches the tag.

## Unreleased

- Skeleton (JRAN-150): `TermCore(dataDir, secretStore)` opens the Terminal core; `hosts()` returns `List<PairedHost>` (hostId, name, tailnetName, pairedAt, lastConnected), empty on a fresh dir. `SecretStore` (get / put / delete by Host id) is implemented in Kotlin over the Keystore. `setListener(TermListener?)`: `onChanges(List<TermChange>)` fires on the native thread `jait-term-events`. Errors are `TermException` (Storage, Setup, SecretStore).
- `parsePairCode(text)` (JRAN-154): reads a scanned Pair a phone QR into `PairTarget` (address, hostId nullable, token, name; a missing `name=` falls back to the first label of the tailnet name). Throws `TermException.WrongKindSignInCode` for a Sign in a phone code and `TermException.NotJaitCode` for anything else. Free function, no `TermCore` needed.
