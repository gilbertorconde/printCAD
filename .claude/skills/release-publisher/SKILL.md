---
name: release-publisher
description: "Prepare, cut or check a printCAD release. Validate the version and notes, then carry an explicitly approved release through PR, merge, tag, publication and verification. Not for red CI (use ci-iterate) or kernel or sixdof releases, which live in their own repositories."
---

# Release publisher

A release is three things that must agree: the app's version in
`crates/app_shell/Cargo.toml`, a `## <version>` section in
`crates/app_shell/RELEASE_NOTES.md`, and a tag `vX.Y.Z`. The tag starts
`.github/workflows/release.yml`, which checks the first two, builds
Linux, Windows and macOS through `scripts/package-release.sh`, and
publishes them as a GitHub release whose text is the notes section.
Preparation and publication are different requests. A request to check or
prepare stops at the proposal. A request to cut or publish includes taking
the approved release through publication and verification. Follow
`git-publishing-rules` and the approval scope below.

## 1. Scope and evidence

1. Confirm the user asked for a release. Require a clean tree; fetch
   `master` and the tags and confirm the branch is current.
2. Find the previous release boundary: `git describe --tags --abbrev=0`
   and `gh release list --limit 5`.
3. Read every commit and full commit body from that tag to `HEAD`.
   Commits and diffs are the evidence; old notes are context only.
4. Note what the release depends on outside the repo: the kernel and
   `sixdof` versions `Cargo.lock` pins (an active `[patch.crates-io]` is
   a blocker: a release builds from the published crates), and whether
   package-facing types in `bench_api` or `sdk/` changed, since the
   example workbench repository builds the SDK from `master`.

## 2. Version

- Bump `version` in `crates/app_shell/Cargo.toml` only; a `cargo check
  -p app_shell` refreshes `Cargo.lock`. Patch for fixes, minor for new
  features or anything a user has to relearn; under `0.x` a breaking
  change is a minor bump.
- Generate this version's designs and check the release corpus with
  `PRINTCAD_WRITE_CORPUS=1 cargo test -p app_shell every_corpus`. Keep the
  saved measures of earlier releases unchanged.
- Check the tag does not already exist (`git tag -l`, `gh release
  view`); a collision is a blocker, never an overwrite.

## 3. Notes

The file's own rule: each release is a `## <version>` heading, its topics
`### <topic>`, one bullet per change. The start page's What's new shows
these, the running version first, and a test fails when the running
version has no entry.

- Group by user outcome, not by file or commit order. Lead with what
  users get, then the concrete behavior, in the voice of the existing
  sections.
- State removed or renamed behavior plainly (ids that changed names are
  read either way through `core_document::renamed`; say so when it
  matters to scripts).
- Say when a document saved by this version does not open in the last
  one.
- Plain language, short bullets, no em-dash character, no name of any
  tool or system the project draws on.
- No unreproducible claims about performance or compatibility. Windows
  and macOS builds are CI-verified only; do not claim more.

## 4. Validate and propose

Run the gates the release depends on, after the last edit:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
node scripts/lint-comment-rot.mjs --all
grep -n $'\u2014' crates/app_shell/RELEASE_NOTES.md
```

Then the workflow's own checks by hand: `v$(sed -n 's/^version = "\(.*\)"/\1/p' crates/app_shell/Cargo.toml | head -1)`
is the tag you will propose, and `grep -q "^## <version>$"
crates/app_shell/RELEASE_NOTES.md` finds the section. When
`scripts/package-release.sh` or an icon changed, `cargo build --release`
the workspace and run the script for `linux` to see the archive is
whole.

Present the exact version, notes, gate results and proposed actions. For
an end-to-end release, show the branch push, PR title and body, merge into
`master`, tag name, tag push and resulting workflow. Ask the user to approve
that full sequence once. A local commit approval alone does not authorize
remote writes. If the release commit already exists, propose only the
remaining actions. A changed version, content or destination needs fresh
approval.

## 5. After approval

1. Commit the version, lockfile, notes and new corpus as `release: X.Y.Z`
   without co-author lines. Stop here for local-only approval.
2. With end-to-end approval, push the release branch and open or reuse its
   PR against `master`. Respect branch protection. Verify required checks,
   reviews and unresolved objections on the current PR head. Merge only
   that head, using its SHA. If blocked, name what is missing; never bypass
   a review or push directly to `master`.
3. Fetch `origin/master` and the tags. Verify the PR's merged commit is on
   `origin/master`, contains the approved changes, version and notes, and
   the tag is still unused locally and remotely. Tag that exact commit,
   not the branch tip before the merge or an unrelated later commit:

   ```bash
   git tag -a vX.Y.Z <merged-sha> -m "printCAD X.Y.Z"
   git push origin refs/tags/vX.Y.Z
   ```

4. Follow `release.yml` for that tag and SHA with `gh run list` and
   `gh run view`. Verify `gh release view vX.Y.Z` shows a public release
   with the approved notes and Linux, Windows and macOS archives. Confirm
   the remote tag resolves to the merged commit before reporting success.
5. If interrupted, inspect the PR, remote tag, run and assets before
   retrying. A manual dispatch can overwrite assets: ask before doing it.
   Never move or delete a published tag. Supersede a bad release with a
   patch.

Verdict: `RELEASED` (verified), `READY` (prepared or awaiting approval),
`PARTIAL` (some remote state exists; name what remains), or `BLOCKED`.
