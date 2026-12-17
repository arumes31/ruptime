# Contributing to ruptime

Thanks for helping. Bug reports, monitor types, notification providers, translations and docs are all welcome.

1. Open an issue or a draft pull request describing the change. Small fixes can go straight to a pull request.
2. Branch from `main` and keep the change focused. Add a test for new logic (a parser, a state change, anything security related).
3. Run the checks from the [Testing](docs/deployment-reference.md#testing) section before pushing.
4. Follow existing code: a new monitor type looks like the ones in [`crates/monitors-net`](crates/monitors-net) or [`crates/monitors-svc`](crates/monitors-svc), a new provider like those in [`crates/notify-b`](crates/notify-b). Register it in the crate's `all()`.
5. Every UI string goes through `t()` with English and German translations in [`crates/web/assets/lang`](crates/web/assets/lang).
6. Update the README and [`CHANGELOG.md`](CHANGELOG.md) when users see a change.

Pull requests are squash-merged once CI is green and review findings are fixed. The [coding standards](docs/deployment-reference.md#coding-standards) apply.

Looking for a start? See issues labelled [good first issue](https://github.com/arumes31/ruptime/labels/good%20first%20issue).

By taking part you agree to the [Code of Conduct](CODE_OF_CONDUCT.md).
