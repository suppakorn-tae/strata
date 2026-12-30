<!-- Local checks and review guidance for public contributions. -->

# Contributing

Follow the [setup instructions](README.md) and [coding standard](docs/CODING_STANDARD.md). Run focused tests and `ci/check --quick` before committing. The required PR job runs the full `ci/check`. Include the behavior change, tests and any migration or compatibility impact. For cross-repository changes link both pull requests and land the compatible Strata change first.

Use synthetic data in fixtures. Remove credentials, personal information and private infrastructure details from logs and screenshots. Use GitHub private vulnerability reporting for sensitive issues.

## Pull request lint

Use a scoped Conventional Commits title such as `fix(daemon): validate the listen address`.
Choose build, chore, ci, docs, feat, fix, perf, refactor, revert, style or test.
For breaking changes, add `!` before the colon and a `BREAKING CHANGE: ...` footer.
Fill in `## Summary` and `## Verification` with the change and check results.
Remove unused sections. HTML comments do not count. The metadata job checks
edits and new commits and skips Dependabot-generated PRs.
