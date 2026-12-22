---
description: Rebuild, install, commit, and push Lumen after changes
---

# Lumen Build Rule

After making any code changes to Lumen (`crates/` or `assets/`), always rebuild and install the release binary before finishing so the installed `lumen` binary and staged `dist/linux/lumen` stay up to date:

```sh
./scripts/build-linux.sh --install
```

If a build or test fails, fix the issue and re-run `./scripts/build-linux.sh --install` before reporting completion.

# Git Commit & Push Rule

After completing each change (and verifying tests and build pass for code changes), always stage the changes, commit them with a clear and accurate commit message describing the change, and push to the remote repository before finishing.

# Disk Housekeeping Rule

Keep Cargo build artifacts small to prevent `target/debug` from ballooning:

- Before finishing a session or after heavy test/build work, check `du -sh target/debug` if debug builds were run.
- If `target/debug` exceeds `10G` (or when cleaning up after finishing a task), remove stale debug artifacts while preserving `target/release` for fast rebuilds:
  ```sh
  cargo clean --profile dev
  ```
- Avoid running unnecessary full debug builds when only verifying with `--release`, and never leave stale temporary scratch files or duplicate build outputs in the repo.
