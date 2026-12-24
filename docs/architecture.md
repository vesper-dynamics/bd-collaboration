# How a discussion survives an edit

The journal records who contributed, what they said and which message was reviewed. The application maps the opaque target number to a document identity, revision and one or more bd-editor anchors. Synweft currently maps one example target in memory. A journal snapshot alone cannot restore a workspace.

When a collaborator edits text, the editor can resolve a location again. Location and approval have different lifetimes. A previously reviewed replacement needs a fresh decision when the exact replica changes. A review remains a historical event even after undo.

## Proposed storage and service

Keep the embedded contract independent of the storage engine. Measure transaction recovery, query cost, disk growth and erasure on representative activities. A durable host must publish journal and document checkpoints together, preserve their mapping and detect interrupted writes. Persisted IDs must survive restart and distinguish forks.

An optional service could own a store for several processes. Require authenticated participants, activity-specific grants, versioned requests, bounded subscriptions and explicit gaps after retention. Presence can expire separately from a decision. Collection requires opt-in sources and retention policies. Deletion must include derived projections and snapshots. No passive desktop observer or service runs here.

## Attention

A future reader could supply authorized, fresh observations to bd-context with provenance and missing coverage. bd-context ranks evidence under its request budget. bd-praxis retains objectives and verification. bd-agent orchestrates model work. A relationship indicates what the author asserted. Time alone cannot establish cause, and relevance grants no authority to act.
