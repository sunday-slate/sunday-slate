# Releasing

Sunday Slate has one version for the whole workspace. It lives in
`[workspace.package]` in the root `Cargo.toml`; every crate, the Nix package
and the version shown at the bottom of the admin page read it from there.

## Prepare the release

In one pull request:

1. Set the new `version` in `[workspace.package]` in `Cargo.toml`, then run
   `cargo check` so `Cargo.lock` picks it up.
2. Add a section for it at the top of `CHANGELOG.md`, headed
   `## <version> - <date>`, for example `## 0.3.0 - 2027-01-08`. Write one
   line per change, grouped under `### Added`, `### Changed`, `### Fixed`,
   `### Security` and `### Upgrading`, and leave out any group with nothing
   in it. Say what changed, not how to use it; `### Upgrading` lists the steps
   a server needs before it runs the new version.
3. Run `just release-notes v<version>`. It fails if the tag would not match
   the workspace version or the changelog section is missing, and otherwise
   prints the notes the release will use.

## Tag the release

After the pull request is merged, tag the merged commit on `main` in the
GitHub repository, where the release workflow runs, and push only the tag:

```sh
git fetch https://github.com/sunday-slate/sunday-slate.git main
git tag v0.3.0 FETCH_HEAD
git push https://github.com/sunday-slate/sunday-slate.git v0.3.0
```

The release workflow runs the same check and, if it passes, creates the GitHub
release with that changelog section as its notes. If the check fails, delete
the tag, fix `main` in a new pull request, and tag again.
