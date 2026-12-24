//! Demonstrates temporal decay, attention-weighted projection, multi-window
//! switching, and seamless CRDT merging into the active conversation context.
//!
//! Run with: `cargo run --locked --example revolving_attention`
use bd_collaboration::{
    Activity, AttentionFocus, ContextEngine, ContextWindow, EntityRef, Provenance,
};

fn main() -> Result<(), bd_collaboration::Error> {
    let t0 = 1_700_000_000_000u64;
    let minute = 60_000u64;

    // 1. Primary conversation window around `concept.md` (budget: 3 active items).
    let doc = EntityRef::Document {
        id: "concept.md".into(),
        revision: 4,
    };
    let mut main_win = ContextWindow::new(Activity(1), 1, "Synweft concept", 3);
    main_win.include_at(
        "banter:thread",
        EntityRef::External("chat:main".into()),
        "Current conversation banter",
        true,
        100,
        t0,
    );
    main_win.include_at("doc:concept", doc.clone(), "concept.md", false, 90, t0);
    main_win.include_at(
        "note:old-idea",
        EntityRef::External("note:1".into()),
        "Earlier scratch note",
        false,
        80,
        t0,
    );

    let mut engine = ContextEngine::new(main_win);
    engine.set_focus(AttentionFocus {
        primary: Some(doc.clone()),
        half_life_ms: 10 * minute,
    });

    // 2. Fork a side-investigation window (e.g. checking Git status 25 minutes later).
    let t1 = t0 + 25 * minute;
    let git_diff = EntityRef::External("git:diff:src/markdown.rs".into());
    {
        let side = engine.fork(Activity(2), 2, "Git check");
        side.include_at(
            "git:diff",
            git_diff.clone(),
            "Git diff (markdown.rs)",
            false,
            95,
            t1,
        );
        side.link(
            git_diff.clone(),
            doc.clone(),
            "updates",
            Provenance::Explicit,
            Some(t1),
        );
    }

    // 3. Switch to the side window, then back — current banter is never lost.
    engine.switch(Activity(2))?;
    engine.switch(Activity(1))?;

    // 4. Seamlessly CRDT-merge the side window into the active window.
    engine.merge_into_current(Activity(2))?;

    // 5. Project the bounded working window at t1:
    //    - Pinned banter stays #1
    //    - Active `concept.md` + fresh explicitly-linked `git:diff` revolve in
    //    - Stale `note:old-idea` (25 min old) revolves out of the 3-item budget
    let active = engine.project(t1);
    println!("Active revolving context ({} items):", active.len());
    for item in &active {
        println!(
            "  - [{}] {} (pinned={}, weight={})",
            item.key, item.label, item.pinned, item.weight
        );
    }

    let chain = engine.current().causal_chain(&git_diff, 4);
    println!("Explicit causal links from git diff: {}", chain.len());
    Ok(())
}
