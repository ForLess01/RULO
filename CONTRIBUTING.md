# Contributing to RULO

Thanks for your interest in RULO! Bug reports, ideas and pull requests are all welcome.

## Reporting bugs

Open an [issue](https://github.com/ForLess01/RULO/issues) with:

- your OS and version, and how you installed RULO (release archive or built from source);
- what you did, what you expected and what happened instead;
- for agent-detection or notification problems, which agent and version you were running.

The background daemon writes its log to `~/.local/state/rulo/daemon.log`; relevant lines help a
lot. Please remove anything private (paths, account names) before pasting.

## Development setup

You need a recent stable [Rust toolchain](https://rustup.rs). On Linux, install the desktop
packages listed in the [README](README.md#linux-from-source).

```sh
cargo build --workspace
cargo test --workspace
cargo run -p rulo-app
```

On macOS, `scripts/bundle-macos.sh debug` produces a runnable `dist/RULO.app`, which you need
for notifications and the Dock integration.

RULO keeps PTYs in a background `rulo --daemon`. After changing anything in `rulo-core` (PTYs,
daemon, IPC), quit RULO and run `pkill -f 'rulo --daemon'` so the new daemon code is used.
That closes every open session.

## Pull requests

1. Fork the repository and create a branch from `main`.
2. Keep each pull request focused on one change, with tests for new behaviour and bug fixes.
3. Make sure these pass before you push:

   ```sh
   cargo test --workspace
   cargo clippy --workspace --all-targets
   cargo fmt --all
   ```

4. Use [Conventional Commits](https://www.conventionalcommits.org) for commit messages, for
   example `fix(core): ...` or `feat(app): ...`.
5. If you change a config key, keybinding or user-visible behaviour, update `README.md` and
   `CONTEXT.md`.

CI builds and tests on macOS, Linux and Windows. A pull request needs a green CI run before it
is merged.

## Releasing

1. Set the version in `Cargo.toml` and add its section to `CHANGELOG.md`. Merge both to `main`.
2. Tag that commit and push the tag: `git tag v1.2.3 && git push origin v1.2.3`. The Release workflow
   builds the three platforms and publishes them with that section as notes.
3. The [Homebrew tap](https://github.com/ForLess01/homebrew-tap) picks up a new release within the
   hour. To do it at once: `gh workflow run update-rulo.yml -R ForLess01/homebrew-tap`.

The README screenshots are the `readme-*` images of the UI gallery. Set `USER`, because the command
bar shows it:

```sh
USER=dev RULO_GALLERY_DIR=/tmp/rulo-gallery \
  cargo test -p rulo-app --bins render_ui_gallery -- --ignored
```

## Project layout

See the [Architecture](README.md#architecture) section of the README and
[`CONTEXT.md`](CONTEXT.md) for the design notes.

## License

By contributing, you agree that your contributions are licensed under the [MIT License](LICENSE).
