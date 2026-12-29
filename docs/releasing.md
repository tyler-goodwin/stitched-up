# Releasing

The editor updates itself from this repository's GitHub Releases. At startup (unless
**Help > Check for updates at startup** is off) and from **Help > Check for updates**, it lists the
releases, ignores pre-releases and tags that aren't `vX.Y.Z`, and offers the newest one whose
version is above its own `Cargo.toml` version. Installing downloads the zip, checks its signature
against the public key built into the exe, and replaces the exe where it is; a restart runs
the new one. The commit hash in the menu bar is not part of the check.

## The signing key

Release zips are signed with [zipsign](https://github.com/Kijewski/zipsign) (ed25519). The
public half is `crates/app/assets/release-signing.pub` (32 raw bytes, compiled into the app).
The private half is **not** in the repository. It lives at
`%USERPROFILE%\.stitched-up-release\signing.key`.

- Keep a copy somewhere safe and offline (a password manager's file attachment, or a USB stick).
  If it is lost, installed copies can't be updated automatically any more: you'd ship a new key
  in a build that everyone installs by hand.
- Never commit it, paste it anywhere, or put it in CI without a secret store.
- If it leaks, anyone could sign an update the app would accept. Make a new pair
  (`zipsign gen-key new.key crates/app/assets/release-signing.pub`) and release a build with the
  new public key, signed with **both** keys (`zipsign sign zip <zip> old.key new.key`), so
  existing installs accept it. Later releases need only the new key.

Install the tool once with `cargo install zipsign --locked`.

## Cutting a release

1. Bump `version` in the workspace `Cargo.toml` (for example `0.2.0`), run
   `cargo test --workspace`, and commit.
2. Run `powershell -File tools/release.ps1`. It refuses to run with uncommitted changes, then
   builds `stitched-up-app` in release mode, zips the exe as
   `dist/stitched-up-app-v0.2.0-x86_64-pc-windows-msvc.zip`, signs the zip and checks the
   signature with the public key.
3. Tag and publish:

   ```
   git tag v0.2.0
   git push origin main v0.2.0
   gh release create v0.2.0 dist/stitched-up-app-v0.2.0-x86_64-pc-windows-msvc.zip --title v0.2.0 --notes "..."
   ```

   Or create the release on the website and attach the zip there.

Two things the updater depends on:

- **Keep the zip's file name.** The signature is salted with the file name, so a renamed zip
  fails verification. The name must also contain `x86_64-pc-windows-msvc`, which is how the
  updater picks its download.
- **The exe sits at the top of the zip** and is named `stitched-up-app.exe`.

Don't mark a release as a pre-release or give it a tag like `v0.3.0-beta`: the updater skips
those.

## When an update can't be installed

The exe replaces itself in place, with no installer and no admin prompt. If the folder it runs
from can't be written by the current account (`C:\Program Files`, for example), the update is
not installed and the app says why. Running it from a folder you own avoids this.
