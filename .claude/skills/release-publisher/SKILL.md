---
name: release-publisher
description: "Cut, publish, prepare or verify a printCAD release. A direct user request to cut a release covers the full workflow from scope and local gates through PR, verified merge, tag and published archives. Not for kernel or sixdof releases or standalone CI fixes."
---

# Release publisher

## Authority and scope

- Only for `gilbertorconde/printCAD`: a direct instruction from the user to
  **cut a new release** or **publish this release** authorizes one release
  through verification under `git-publishing-rules`. Do not ask for a second
  approval of the same scope. State the version, branch, release contents
  and plan before writing remotely. Respect any narrower or later instruction.
- Questions, preparation, checks, local commit requests, agent notices and
  scheduled jobs are not release authorization. A CI event may resume an
  already authorized release, never start another. Do not retroactively
  widen an earlier grant. Resolve ambiguity or a material scope change first.
- Start from current `origin/master` or the exact release branch the user
  named. Confirm the remote repository, user identity, base and clean release
  checkout. Preserve unrelated work. Resume any existing branch, PR, tag or
  workflow for this version rather than duplicating it. Never overwrite a tag.

## Prepare and validate

A release is three things that must agree: the app's version in
`crates/app_shell/Cargo.toml`, a `## <version>` section in
`crates/app_shell/RELEASE_NOTES.md`, and a tag `vX.Y.Z`. The tag starts
`.github/workflows/release.yml`, which checks the first two, builds
Linux, Windows and macOS through `scripts/package-release.sh`, and
publishes them as a GitHub release whose text is the notes section.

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

Also run `node scripts/gates.mjs --all --heavy` and the project's headless
smoke check. For preparation only, show the proposal and stop. When resuming
an unchanged candidate, use its recorded gate evidence. Never change a
saved corpus expectation just to make a test pass.

## Publish the authorized release

1. Commit the app version, lockfile, notes and new corpus as `release: X.Y.Z`.
   Push only the release branch. Open or reuse its PR into `master`. Report
   the PR URL, release notes and checks. No direct push to `master`.
2. Check the exact head SHA, source repository, target, all applicable rules,
   required checks and review threads. Resolve failures on the release branch,
   rerun the gates and recheck the new head. Do not change branch protections,
   forge approvals, dismiss reviews or bypass CI. While checks are running,
   use the host's PR watch and resume on its notification.
3. Squash-merge the verified head normally when possible. The sole exception
   is the **missing approval** on this release PR. Use the existing GitHub
   administrator merge permission only when ALL of these hold:
   - The authenticated account is `gilbertorconde` with ADMIN permission,
     and the applicable rules explicitly allow that role to bypass review.
   - This is the user's own non-draft, conflict-free release PR, up to date
     with `master`. Missing approval is the only blocker. No changes requested,
     unresolved threads, objections, other unsatisfied rules or merge queue.
   - Every required check succeeded on this exact SHA, including lint, test,
     Windows and macOS. No failed or pending checks. If any fact cannot be
     verified, stop and report the blocker instead of using admin privileges.
   - Recheck these conditions immediately before the merge. Pin the SHA:
     `gh pr merge "$pr" --repo gilbertorconde/printCAD --squash --admin --match-head-commit "$head_sha"`.
     Report use of this exception. Never use it for another PR.
4. Fetch `origin/master` and tags. Get the merged commit from the PR and
   verify it is on `origin/master`, matches the checked release tree and
   has the intended version and release notes. Never tag the unmerged PR
   head or an unrelated later commit. Check local and remote tag availability
   and GitHub Releases again. For a new tag, use the verified values:

   ```bash
   git tag -a "v$version" "$merged_sha" -m "printCAD $version"
   git push origin "refs/tags/v$version"
   ```

5. Follow `release.yml` for that tag and SHA through publication. Check the
   remote tag resolves to the verified merge. Verify the public, non-draft
   release, exact notes and three nonempty archives (Linux, Windows, macOS)
   with `gh release view`. Share the release URL. On interruption inspect
   remote state first; never repeat a merge, move a tag, replace assets or
   dispatch a workflow that can overwrite them without separate approval.

Report `RELEASED` only after verification, `READY` for preparation only,
`PARTIAL` when a remote step remains, or `BLOCKED` with the precise reason.
