<!-- Local checks and review guidance for public contributions. -->

# Contributing

Follow the [setup instructions](README.md) and [coding standard](docs/CODING_STANDARD.md). Run focused tests and `ci/check --quick` before committing. The required PR job runs the full `ci/check`. Include the behavior change, tests and any migration or compatibility impact. For cross-repository changes link both pull requests and land the compatible Strata change first.

Use synthetic data in fixtures. Remove credentials, personal information and private infrastructure details from logs and screenshots. Use GitHub private vulnerability reporting for sensitive issues.
