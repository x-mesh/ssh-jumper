---
name: release
description: Release workflow for ssh-jumper — bump the version in every manifest with `make bump`, verify locally, tag, push, watch the GitHub Actions release workflow, and confirm the x-mesh/homebrew-tap cask works. Use when the user says "release", "릴리스", "cut a release", "ship vX.Y.Z", or "/release".
model: sonnet
---

# Release workflow for ssh-jumper

The goal is a GitHub Release with two zips (`ssh-jumper-macos-X.Y.Z-arm64.zip`, `ssh-jumper-macos-X.Y.Z-x86_64.zip`) **and** an updated `x-mesh/homebrew-tap/Casks/ssh-jumper.rb` that `brew install --cask x-mesh/tap/ssh-jumper` can fetch.

The pipeline is a Makefile plus four scripts, triggered by `.github/workflows/release.yml` on a `v*` tag push:

| Piece | Role |
|---|---|
| `scripts/version.sh` (`make version`) | Prints the version; fails if `package.json`, `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`, `crates/*/Cargo.toml` disagree |
| `scripts/bump-version.sh` (`make bump VERSION=X.Y.Z`) | Rewrites all six manifests plus `package-lock.json` and `Cargo.lock` |
| `scripts/package-app.sh` (`make package`) | Native-arch release build → checks helper, arch, bundle version, signature → `target/package/*.zip` |
| `scripts/update-homebrew-cask.sh` | Writes the cask from the two zips (CI runs it; the workflow pushes it to the tap) |

This skill is the deterministic sequence around that trigger. Do not reimplement what the workflow does (no manual zip upload, no manual tap commit).

## Arguments

| Input | Effect |
|---|---|
| (none) | Ask which bump (patch / minor / major) |
| `patch` / `minor` / `major` / `X.Y.Z` | Use that version |
| `--dry-run` | Phases 0–2 only, then show what would be tagged |

## Phase 0 — FIRST-RELEASE GATE (check every time, it's cheap)

```bash
gh repo view x-mesh/ssh-jumper --json visibility --jq .visibility
gh secret list --repo x-mesh/ssh-jumper | grep HOMEBREW_TAP_GITHUB_TOKEN
```

- `PRIVATE` → **stop**. A tag push would publish a cask to the public tap whose download 404s. Changing visibility is the user's call; never do it yourself.
- Secret missing → **stop**. The `publish` job fails at `test -n "$TAP_TOKEN"` after the GitHub release is already public. GitHub secrets are write-only, so the value cannot be copied from `x-mesh/space-mesh`. The user runs `gh secret set HOMEBREW_TAP_GITHUB_TOKEN --repo x-mesh/ssh-jumper` themselves (never paste the token into chat).

## Phase 1 — PLAN

```bash
GK_AGENT=1 git-kit context --include=diff,log,precheck,remotes
make version
git tag --sort=-v:refname | head -3
```

Pick the next version (ask if ambiguous). If the tree is dirty, commit the real work first as its own logical commits (`git-kit commit --plan-template` → edit → `git-kit commit --plan - --dry-run` → apply). Never bundle unrelated work into the release commit; never `git add -A`.

## Phase 2 — LOCAL VERIFY (before bumping)

```bash
make check     # cargo test + clippy -D warnings + tsc/vite build + jstyle check
make package   # release build for this Mac's arch, verified and zipped
```

`make check` needs the `jstyle` CLI, which CI doesn't have — so CI only runs `make test`. That makes the local `make check` the only lint gate; never skip it.

Local `make package` covers one arch only. The other arch is first built in CI — treat a green local package as a fast gate, not proof.

## Phase 3 — BUMP + COMMIT + PUSH

```bash
make bump VERSION=X.Y.Z
make version            # must print X.Y.Z
```

Commit exactly these files as `chore(release): bump version to X.Y.Z`, via `git-kit commit --plan -` with an explicit file list:

`package.json`, `package-lock.json`, `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`, `crates/core/Cargo.toml`, `crates/engine/Cargo.toml`, `crates/helper/Cargo.toml`, `Cargo.lock`

Then `GK_AGENT=1 git-kit push` and branch on `state`.

## Phase 4 — CONFIRM, THEN TAG

The tag is the point of no return (it triggers a public release). Show `previous tag → vX.Y.Z` and the commits in range, then one AskUserQuestion: **진행 (Recommended)** / **취소**. With `--dry-run`, stop here.

```bash
git tag -a vX.Y.Z -m "ssh-jumper X.Y.Z"
git push origin vX.Y.Z
```

The tag must equal `v` + `make version`; the workflow's first step hard-fails otherwise.

## Phase 5 — WATCH

```bash
gh run list --repo x-mesh/ssh-jumper --workflow release --limit 1
gh run view <run-id> --repo x-mesh/ssh-jumper --json status,conclusion,jobs \
  --jq '.jobs[] | "\(.name): \(.status)/\(.conclusion // "-")"'
```

Wait with the Monitor tool (an until-loop on the run's `status`), not repeated sleeps. Expect `package (macos-15, arm64)` and `package (macos-15-intel, x86_64)`, then `publish`. `publish` has `needs: package`: if either arch fails, nothing public changed.

## Phase 6 — VERIFY

```bash
gh release view vX.Y.Z --repo x-mesh/ssh-jumper --json assets --jq '.assets[].name'
gh api repos/x-mesh/homebrew-tap/contents/Casks/ssh-jumper.rb --jq .content | base64 -d | grep -E 'version|sha256'
curl -fsSIL -o /dev/null -w '%{http_code}\n' \
  https://github.com/x-mesh/ssh-jumper/releases/download/vX.Y.Z/ssh-jumper-macos-X.Y.Z-arm64.zip
```

The cask's `version` must be X.Y.Z, and the anonymous download must return `200`.

Installing on the user's machine changes their system — ask first. If they agree:

```bash
brew update
brew upgrade --cask x-mesh/tap/ssh-jumper || brew install --cask x-mesh/tap/ssh-jumper
codesign --verify --deep --strict /Applications/ssh-jumper.app
/usr/libexec/PlistBuddy -c "Print :CFBundleShortVersionString" /Applications/ssh-jumper.app/Contents/Info.plist
```

If a `make install` copy already sits in `/Applications`, the cask's preflight quits it and brew replaces it. If you ever `brew uninstall` during testing, set `HOMEBREW_NO_AUTOREMOVE=1` — otherwise brew also removes the user's unrelated "unused" formulae.

## Phase 7 — REPORT

```
✅ Released vX.Y.Z

  brew install --cask x-mesh/tap/ssh-jumper    # new
  brew upgrade --cask x-mesh/tap/ssh-jumper    # existing

Release: https://github.com/x-mesh/ssh-jumper/releases/tag/vX.Y.Z
Cask:    https://github.com/x-mesh/homebrew-tap/blob/main/Casks/ssh-jumper.rb
```

## Failure diagnosis

| Failure | Fix |
|---|---|
| `Verify tag version` fails | Tag ≠ manifest version, or manifests disagree (`make version` shows which). Delete the tag, fix, retag — publish never ran |
| `Build frontend` / `Test Rust workspace` fails in CI only | Toolchain differs from local (CI uses latest stable Rust, Node 24). Fix the code; don't assume flakiness |
| `package` fails with `built for 'X', expected 'Y'` | The helper or app binary has the wrong arch — someone added a `--target` cross build. Builds must stay native per runner |
| `package` fails with `bundle is missing .../ssh-jumper-helper` | `scripts/tauri.mjs` didn't copy the helper or `src-tauri/tauri.bundle.conf.json` lost `externalBin` |
| `publish`: `test -n "$TAP_TOKEN"` fails | Secret missing/expired (see Phase 0). The release is already public: after the user sets the secret, `gh run rerun <id> --failed` — do not retag |
| `publish`: `401`/`403` on tap push | PAT expired or lacks `contents: write` on `x-mesh/homebrew-tap`. User regenerates it, then rerun failed jobs |
| `publish`: `422 already_exists` | Stale partial release: `gh release delete vX.Y.Z --repo x-mesh/ssh-jumper --yes`, then `gh run rerun <id> --failed`. Keep the tag |
| One arch fails, `publish` skipped | Nothing public changed (confirm with `gh release list` and the tap log). Fix, delete and recreate the same tag on the fix commit |
| Download returns `404` | Repo went private. Ask the user; never change visibility yourself |

## Rollback (explicit user request only)

Only when `publish` never succeeded for that tag:

```bash
gh release delete vX.Y.Z --repo x-mesh/ssh-jumper --yes   # if a partial release exists
git tag -d vX.Y.Z && git push origin :refs/tags/vX.Y.Z
```

If the cask already landed in the tap, reverting it is a manual change in `x-mesh/homebrew-tap` that the user approves.

## Hard boundaries

- Never re-tag a version whose `publish` succeeded — cut the next version.
- Never skip `make check` / `make package`, never force-push `main`.
- Never commit to `x-mesh/homebrew-tap` directly; the workflow owns `Casks/ssh-jumper.rb`.
- Never change repo visibility, set secrets, or run `brew install`/`upgrade`/`uninstall` without asking.
- Every commit goes through `git-kit commit --plan -` with explicit files.
