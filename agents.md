# Agent guide

## Git workflow

- **Squash merge only** (`gh pr merge --squash`): one commit per pull request on main, so that its history stays flat. Never a merge commit, never a rebase merge.
- Stacked pull requests are squashed one after the other onto main, never merged into each other's branch.
