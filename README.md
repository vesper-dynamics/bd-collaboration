# bd-collaboration

Embedded activity journal, CRDT-backed revolving context windows, and crash-consistent local store for human–AI collaboration in Rust.

**Status:** `0.5.0-dev` · Pure Rust · `#![forbid(unsafe_code)]` · `#![deny(missing_docs)]`

## Overview

`bd-collaboration` provides four composable building blocks with zero C dependencies and no background daemon:

1. **Scoped activity journal (`Journal`)** — One authoritative writer per activity. Tracks attributed messages (`Participant::Person` / `Participant::Agent`), optional opaque document targets, and explicit review decisions (`Contribution::Review`) in monotonic ingestion order independent of wall-clock skew. Supports explicit `forget()` erasure with `Error::Gap` detection and versioned JSON checkpoints.
2. **Temporal, attention-aware CRDT context windows (`ContextWindow`)** — Observed-remove set (OR-Set) membership for active/pinned/revolving context items, temporal decay based on `touched_ms` and `AttentionFocus`, and a grow-only causal link log (`CausalLink`) that keeps `Provenance::Explicit` evidence strictly separate from `Provenance::Inferred` suggestions—plus cycle-safe `causal_chain()` traversal.
3. **Multi-window switching & seamless merging (`ContextEngine`)** — Holds multiple live revolving windows so focus can switch instantaneously without dropping ongoing conversation banter, fork side-investigations, and CRDT-merge relevant context into the active window on demand.
4. **Crash-consistent embedded store (`Store`)** — Pure-Rust directory store writing versioned `ActivityRecord` envelopes and indexes atomically via sibling temporary files, `sync_all`, and rename. Supports `allocate_activity`, `save`, `load`, `list`, and `delete`.

Run the end-to-end revolving attention demo:

```sh
cargo run --locked --example revolving_attention
```

## Quick start

```rust
use bd_collaboration::{
    Activity, ActivityRecord, ContextWindow, Contribution, EntityRef,
    Journal, Participant, Provenance, Store,
};

fn main() -> Result<(), bd_collaboration::Error> {
    let act = Activity(1);
    let mut journal = Journal::new(act);
    let msg = journal.append(
        Participant::Person(1),
        None,
        Contribution::Message {
            text: "Review the introduction".into(),
            target: Some(2),
        },
    )?;

    let mut window = ContextWindow::new(act, 1, "Design notes", 8);
    window.include(
        "doc:README.md",
        EntityRef::Document { id: "README.md".into(), revision: 1 },
        "README.md",
        true,
        100,
    );
    window.link(
        EntityRef::Event(msg),
        EntityRef::Anchor { document: "README.md".into(), target: 2 },
        "discusses",
        Provenance::Explicit,
        None,
    );

    let store = Store::open("/tmp/bd-collab-demo")?;
    let record = ActivityRecord::from_live(
        act, "Design notes", Some("README.md".into()), 0, &journal, window, vec![],
    )?;
    store.save(&record)?;
    assert!(store.load(act)?.is_some());
    Ok(())
}
```

## Boundaries & guarantees

- **No silent eviction:** `Journal` retains up to 256 events (4,096 UTF-8 bytes per message) and returns `Error::Capacity` rather than dropping history. Calling `forget()` advances `floor()` without reusing sequence IDs.
- **Explicit vs. inferred causality:** Proximity in time never upgrades an `Inferred` link to `Explicit`.
- **Safe local storage:** `Store` rejects symlink roots and validates embedded journal integrity on `load()`.

See [docs/architecture.md](docs/architecture.md) and [SECURITY.md](SECURITY.md).

## Verify

Run `./scripts/check` on Linux with Rust 1.100.1. This crate builds independently without sibling repositories.
