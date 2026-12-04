# Contributing to EasyHub

EasyHub is a one-person project, and outside pull requests are welcome. Bug
reports, reproductions, and root-cause analysis are as valuable as code.
Everyone taking part follows the [Code of Conduct](CODE_OF_CONDUCT.md).

## Issues and pull requests

- Search [open and closed issues](https://github.com/AquilaXk/easyhub/issues?q=is%3Aissue)
  and [pull requests](https://github.com/AquilaXk/easyhub/pulls?q=is%3Apr) first.
  If one already covers your problem, add what you know there.
- For a larger feature, open an issue first so the direction is agreed before
  you write code.
- Mention the issue in the pull request description (`Fixes #123`) when there
  is one. Nothing checks this automatically.

## What gets merged

- **One problem per pull request.** Unrelated fixes, refactors, and formatting
  go in separate pull requests.
- **A test that fails before your change and passes after it.** If a test is
  genuinely impossible, explain how you verified the change.
- **The smallest change that fixes the problem.** Extra abstraction, defensive
  branches for cases nobody hits, and broad rewrites are not merged.

## AI-assisted work

Using AI tools is fine, but you are responsible for the final code:
understand the direction and logic of your change well enough to explain it,
and run it yourself before opening the pull request. Write the issue and the
pull request description briefly, in your own words.

## Before you open a pull request

While you work, `npm test -- --changed` (and the same after
`npm test --prefix apps/desktop`) runs only the tests your edits reach. Run the
full commands below once, at the end:

```sh
npm test
npm test --prefix apps/desktop
npm run typecheck --prefix apps/desktop
```

For visible changes, attach before/after screenshots or a short recording.

## Security

Do not report vulnerabilities in public issues. Follow the
[security policy](SECURITY.md).
