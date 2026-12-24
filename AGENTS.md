# Working on bd-collaboration

Keep a scoped journal of messages and review decisions.

Read [the checkpoint](HANDOFF.md) and check `git status -sb` and recent commits. Preserve unrelated work. Start at [the owner](src/lib.rs) and [the focused check](tests/journal.rs). Run `cargo test --locked --test journal`.

Consumers must detect erasure and reject foreign cursors. A target is a host reference. The editor owns its meaning.

Use a module ownership header, document public contracts and follow Rustfmt. Test synthetic inputs and the affected consumer. Run `./scripts/check`, review staged changes and use `Agent:` and `Requested-by:` trailers. Keep commits local unless publication is authorized.
