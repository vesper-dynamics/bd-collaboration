//! Verify CRDT revolving context window convergence and crash-consistent store persistence.
use bd_collaboration::{
    Activity, ActivityRecord, AttentionFocus, ContextEngine, ContextWindow, Contribution::*,
    EntityRef, Error, Journal, Participant::*, Provenance, SavedPassage, Store,
};

#[test]
fn context_window_crdt_merge_is_commutative_associative_and_idempotent() -> Result<(), Error> {
    let act = Activity(1);
    let mut a = ContextWindow::new(act, 1, "Concept", 2);
    let mut b = ContextWindow::new(act, 2, "Concept", 2);
    let mut c = ContextWindow::new(act, 3, "Concept", 2);

    a.include(
        "doc:concept",
        EntityRef::Document {
            id: "concept.md".into(),
            revision: 1,
        },
        "concept.md",
        true,
        10,
    );
    b.include(
        "doc:design",
        EntityRef::Document {
            id: "design.md".into(),
            revision: 3,
        },
        "design.md",
        false,
        20,
    );
    c.include(
        "doc:notes",
        EntityRef::Document {
            id: "notes.md".into(),
            revision: 2,
        },
        "notes.md",
        false,
        5,
    );

    // Concurrent remove on b after syncing a, plus concurrent re-add on a (add-wins).
    let mut b_branch = b.clone();
    b_branch.merge(&a)?;
    assert!(b_branch.exclude("doc:concept"));
    a.include(
        "doc:concept",
        EntityRef::Document {
            id: "concept.md".into(),
            revision: 2,
        },
        "concept.md (updated)",
        true,
        15,
    );

    // Explicit vs inferred links survive merge distinctly.
    a.link(
        EntityRef::External("msg:1".into()),
        EntityRef::Document {
            id: "concept.md".into(),
            revision: 2,
        },
        "discusses",
        Provenance::Explicit,
        Some(1000),
    );
    c.link(
        EntityRef::External("msg:1".into()),
        EntityRef::Document {
            id: "notes.md".into(),
            revision: 2,
        },
        "related",
        Provenance::Inferred,
        Some(1001),
    );

    // Check (a ∪ b_branch) ∪ c == (c ∪ b_branch) ∪ a
    let mut left = a.clone();
    left.merge(&b_branch)?;
    left.merge(&c)?;

    let mut right = c.clone();
    right.merge(&b_branch)?;
    right.merge(&a)?;

    assert_eq!(left.active(), right.active());
    assert_eq!(left.explicit_links().count(), 1);
    assert_eq!(left.links().count(), 2);

    // Bounded active projection respects capacity = 2 and keeps pinned item first.
    let active = left.active();
    assert_eq!(active.len(), 2);
    assert_eq!(active[0].key, "doc:concept");
    assert!(active[0].pinned);
    assert_eq!(active[1].key, "doc:design");

    // Idempotence: merging `left` with itself changes nothing.
    let before = left.clone();
    left.merge(&before)?;
    assert_eq!(left, before);

    // Foreign activity is rejected by scoped merge.
    let foreign = ContextWindow::new(Activity(99), 4, "Other", 4);
    assert_eq!(left.merge(&foreign), Err(Error::Scope));
    Ok(())
}

#[test]
fn store_persists_lists_restores_and_erases_activities() -> Result<(), Error> {
    let dir = std::env::temp_dir().join(format!("bd-collab-store-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = Store::open(&dir)?;

    let act = store.allocate_activity()?;
    let mut journal = Journal::new(act);
    let msg = journal.append(
        Person(1),
        Some(1_700_000_000_000),
        Message {
            text: "Summarize concept.md".into(),
            target: Some(2),
        },
    )?;

    let mut window = ContextWindow::new(act, 1, "Synweft concept", 8);
    window.include(
        "doc:concept.md",
        EntityRef::Document {
            id: "concept.md".into(),
            revision: 1,
        },
        "concept.md",
        true,
        100,
    );
    window.link(
        EntityRef::Event(msg),
        EntityRef::Anchor {
            document: "concept.md".into(),
            target: 2,
        },
        "discusses",
        Provenance::Explicit,
        Some(1_700_000_000_000),
    );

    let record = ActivityRecord::from_live(
        act,
        "Synweft concept",
        Some("docs/concept.md".into()),
        1_700_000_000_123,
        &journal,
        window,
        vec![SavedPassage {
            target: 2,
            start: 0,
            end: 18,
            quote: "Attention and flow".into(),
        }],
    )?;
    store.save(&record)?;

    let list = store.list()?;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].title, "Synweft concept");
    assert_eq!(list[0].message_count, 1);

    let loaded = store.load(act)?.expect("saved activity exists");
    assert_eq!(loaded, record);
    let restored_journal = loaded.restore_journal()?;
    assert_eq!(restored_journal.head(), msg);

    store.delete(act)?;
    assert!(store.load(act)?.is_none());
    assert!(store.list()?.is_empty());

    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn temporal_decay_attention_affinity_causal_chains_and_engine_merge() -> Result<(), Error> {
    let t0 = 1_000_000u64;
    let half_life = 60_000u64;
    let doc = EntityRef::Document {
        id: "concept.md".into(),
        revision: 1,
    };
    let anchor = EntityRef::Anchor {
        document: "concept.md".into(),
        target: 2,
    };
    let stale = EntityRef::External("old-log".into());

    let mut primary = ContextWindow::new(Activity(1), 1, "Main", 3);
    primary.include_at(
        "banter",
        EntityRef::External("chat:1".into()),
        "Ongoing banter",
        true,
        50,
        t0,
    );
    primary.include_at("stale", stale.clone(), "Old build log", false, 120, t0);
    primary.include_at("doc", doc.clone(), "concept.md", false, 60, t0);

    let mut engine = ContextEngine::new(primary);
    engine.set_focus(AttentionFocus {
        primary: Some(doc.clone()),
        half_life_ms: half_life,
    });

    // Fork a side window 3 half-lives later with a fresh explicitly linked anchor.
    let t1 = t0 + 3 * half_life;
    {
        let side = engine.fork(Activity(2), 2, "Side check");
        side.include_at("anchor", anchor.clone(), "Quoted paragraph", false, 80, t1);
        // Create an explicit causal cycle to verify cycle-safe traversal.
        side.link(
            doc.clone(),
            anchor.clone(),
            "contains",
            Provenance::Explicit,
            Some(t1),
        );
        side.link(
            anchor.clone(),
            doc.clone(),
            "revises",
            Provenance::Explicit,
            Some(t1),
        );
    }

    // Switching windows preserves state; merging brings side context into current.
    engine.switch(Activity(2))?;
    assert_eq!(engine.active_activity(), Activity(2));
    engine.switch(Activity(1))?;
    engine.merge_into_current(Activity(2))?;

    let projected = engine.project(t1);
    let keys: Vec<&str> = projected.iter().map(|i| i.key.as_str()).collect();
    // Pinned banter is first, focused doc + fresh causally-linked anchor beat decayed stale log.
    assert_eq!(keys, vec!["banter", "doc", "anchor"]);

    // Touching the stale item refreshes its attention timestamp.
    assert!(engine.current_mut().touch("stale", t1));
    assert_eq!(engine.current().links_from(&doc).len(), 1);
    assert_eq!(engine.current().links_to(&doc).len(), 1);
    // Cycle-safe causal traversal terminates and returns both explicit edges.
    assert_eq!(engine.current().causal_chain(&doc, 5).len(), 2);
    Ok(())
}
