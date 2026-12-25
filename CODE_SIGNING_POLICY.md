# Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org).

> [!NOTE]
> Windows Authenticode signing through SignPath Foundation applies to Windows release builds produced after SignPath onboarding is enabled on this repository. Releases published before SignPath onboarding remain unsigned.

## Purpose

RAWmakase publishes Windows binaries signed with an Authenticode certificate provided by the SignPath Foundation so Windows users — including those on Windows 11 with Smart App Control enabled — can verify that official releases were built directly from this repository's source code without tampering.

## Team roles

RAWmakase is maintained by a solo maintainer, [`@pch`](https://github.com/pch):

- **Committers and authors:** [`@pch`](https://github.com/pch) (sole repository owner with push and merge access to `main`).
- **Reviewers:** [`@pch`](https://github.com/pch) reviews all pull requests submitted by external contributors before merging to `main`, including changes to build scripts, packaging recipes, and GitHub Actions workflows.
- **Approvers:** [`@pch`](https://github.com/pch) is the sole approver for SignPath signing requests. Every production release signing request requires manual approval in SignPath before a signature is issued.

Multi-factor authentication (2FA/MFA) is enforced on both GitHub and SignPath accounts.

## Build provenance and signing process

- Official Windows release binaries are built exclusively on GitHub-hosted runners in [`.github/workflows/release.yml`](.github/workflows/release.yml) from stable `vMAJOR.MINOR.PATCH` tags reachable from `main` whose tag version matches `Cargo.toml`.
- Full CI ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)) must pass on the exact tagged commit before any release is published.
- No developer workstation builds or self-hosted runners are submitted for signing. Unsigned build artifacts are uploaded via GitHub Actions (`actions/upload-artifact`) and submitted to SignPath through `signpath/github-action-submit-signing-request` with SignPath GitHub App origin verification enabled.
- The application (`rawmakase.exe`), bundled extension executables, and Inno Setup installers carry enforced PE version metadata (`ProductName = "RAWmakase"`, `ProductVersion = <release version>`), verified by the SignPath artifact configurations in [`packaging/windows/signpath/`](packaging/windows/signpath/). The Inno Setup uninstaller stub (`unins000.exe`) is signed unmodified because Inno Setup verifies it byte-for-byte when embedding it into the installer.
- Release checksums (`SHA256SUMS`), the Ed25519-signed update manifest (`checksums.txt` and `checksums.txt.sig`), and GitHub build provenance attestations are generated after signing completes, and every published GitHub Release asset is re-downloaded and hash-verified post-upload.

## Scope of signed binaries

The SignPath Foundation certificate is used exclusively to sign self-authored binaries built from this repository for Windows `x86_64` and `aarch64`:

- `rawmakase.exe` — main desktop and CLI executable.
- `rawmakase-mcp.exe` — bundled MCP server extension.
- `rawmakase-midi.exe` — bundled MIDI control surface extension.
- `rawmakase-ai-masks.exe` — bundled AI Masks extension.
- `rawmakase-s3-upload.exe` — bundled S3 Upload extension.
- `unins000.exe` — Inno Setup uninstaller generated from [`packaging/windows/rawmakase.iss`](packaging/windows/rawmakase.iss) and embedded as a signed uninstaller.
- `rawmakase-v<VERSION>-x86_64-pc-windows-msvc-setup.exe` and `rawmakase-v<VERSION>-aarch64-pc-windows-msvc-setup.exe` — Inno Setup installers.

The application and extension executables are signed before packaging, so the Inno Setup installers, the portable `.zip` archives (`rawmakase-v<VERSION>-<arch>-pc-windows-msvc.zip`), and the standalone Windows `.rmext` extension packages all carry signed executables.

### Third-party binaries

The Windows packages also bundle two upstream Microsoft libraries beside `rawmakase.exe`:

- `onnxruntime.dll` — Microsoft ONNX Runtime, downloaded from official Microsoft releases and verified against pinned SHA-256 digests in [`packaging/onnxruntime.py`](packaging/onnxruntime.py).
- `dxcompiler.dll` — Microsoft DirectX Shader Compiler, downloaded from official Microsoft releases and verified against pinned SHA-256 digests in [`packaging/dxc.py`](packaging/dxc.py).

These third-party DLLs are **never** re-signed with the SignPath Foundation certificate. They are distributed unmodified with Microsoft's original Authenticode signatures intact, and [`packaging/windows/verify.ps1`](packaging/windows/verify.ps1) verifies those Microsoft signatures during release packaging.

## Privacy policy

RAWmakase collects **no telemetry, analytics, usage tracking, or automatic crash reports**, and does not transmit user photos, catalogs, edits, or personal data to external servers. All photo development, cataloging, and local AI inference stay on the user's computer.

Network connections made by RAWmakase are limited to:

- **Update checks (enabled by default, opt-out in Preferences):** On launch and once an hour, RAWmakase queries GitHub Releases (`github.com/pch/rawmakase`) to check whether a newer release is available. This request transmits no personal or photo data and can be turned off in **Preferences**. Updates are downloaded and installed only when explicitly initiated by the user, and every download manifest is verified against RAWmakase's embedded Ed25519 public key.
- **On-demand local model downloads:** Optional local AI models (AI Denoise, AI Masks, AI Film Dust Removal, and People face detection) are downloaded only when explicitly requested by the user in Preferences or via `rawmakase install-model` / `rawmakase-cli install-model`.
- **On-demand built-in data and extensions:** Downloading the Lensfun lens database (`lensfun.github.io`), community camera profiles, or browsing/installing extensions from the community extensions directory (`pch.github.io/rawmakase-extensions` and GitHub Releases) occurs only when explicitly triggered by the user.
- **Map view tiles:** Opening Map view fetches map tiles from OpenStreetMap (`tile.openstreetmap.org`, or a user-configured tile URL) only while Map view is used, subject to OpenStreetMap's tile usage and privacy policies.
- **Optional user-configured remote features:** Features that talk to remote services — such as a user-configured remote inference worker, the S3 Upload extension (writing to user-configured S3-compatible buckets), or experimental AI Retouch (using a user-supplied API key with a user-selected third-party service) — transmit data only when explicitly configured and invoked by the user, and are subject to those services' respective privacy policies.

## Uninstallation

The Windows installer installs per-user under `%LOCALAPPDATA%\Programs\RAWmakase` without administrator privileges and registers a standard signed Windows uninstaller (`unins000.exe`) accessible from Windows Settings → Installed apps. Uninstalling removes the application files while leaving user photo libraries, catalogs, and settings intact.

## Reporting concerns

If you believe a binary signed with RAWmakase's SignPath Foundation certificate has been compromised or violates this policy, please open an issue at [github.com/pch/rawmakase/issues](https://github.com/pch/rawmakase/issues) or report it to [support@signpath.io](mailto:support@signpath.io).
