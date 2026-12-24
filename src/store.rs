//! Pure-Rust crash-consistent embedded activity store.
//!
//! Each activity is stored as a versioned JSON envelope written atomically via
//! a sibling temporary file, `sync_all`, and rename. No background daemon or
//! external C library is required.
use crate::{Activity, ContextWindow, Error, Journal};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const STORE_VERSION: u8 = 1;
const MAX_RECORD_BYTES: u64 = 8 * 1024 * 1024;
static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Lightweight index entry for listing stored activities without loading full journals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivitySummary {
    /// Stable activity identifier.
    pub activity: Activity,
    /// Human-readable title (document name or conversation title).
    pub title: String,
    /// Optional associated document path.
    pub document_path: Option<String>,
    /// Last modification time in Unix milliseconds.
    pub updated_ms: u64,
    /// Number of retained journal events at last save.
    pub message_count: usize,
}

/// Anchored passage metadata stored alongside an activity's journal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPassage {
    /// Opaque target ID matching `Contribution::Message { target }`.
    pub target: u64,
    /// UTF-8 byte start offset at last save.
    pub start: usize,
    /// UTF-8 byte end offset at last save.
    pub end: usize,
    /// Quoted excerpt for display and recovery.
    pub quote: String,
}

/// Complete crash-consistent snapshot of one activity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityRecord {
    /// Format version (currently `1`).
    pub version: u8,
    /// Stable activity identifier.
    pub activity: Activity,
    /// Human-readable title.
    pub title: String,
    /// Optional associated document path.
    pub document_path: Option<String>,
    /// Last modification time in Unix milliseconds.
    pub updated_ms: u64,
    /// Versioned `Journal::checkpoint()` bytes.
    pub journal_checkpoint: Vec<u8>,
    /// CRDT-backed revolving context window for this activity.
    pub window: ContextWindow,
    /// Saved anchored passages for recovery.
    pub passages: Vec<SavedPassage>,
}

impl ActivityRecord {
    /// Build a record from a live [`Journal`] and [`ContextWindow`].
    pub fn from_live(
        activity: Activity,
        title: impl Into<String>,
        document_path: Option<String>,
        updated_ms: u64,
        journal: &Journal,
        window: ContextWindow,
        passages: Vec<SavedPassage>,
    ) -> Result<Self, Error> {
        if window.activity() != activity || journal.floor().activity != activity {
            return Err(Error::Scope);
        }
        Ok(Self {
            version: STORE_VERSION,
            activity,
            title: title.into(),
            document_path,
            updated_ms,
            journal_checkpoint: journal.checkpoint()?,
            window,
            passages,
        })
    }

    /// Restore the embedded [`Journal`] with full scope and reference validation.
    pub fn restore_journal(&self) -> Result<Journal, Error> {
        Journal::restore(self.activity, &self.journal_checkpoint)
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoreIndex {
    version: u8,
    next_activity: u64,
    activities: BTreeMap<u64, ActivitySummary>,
}

/// Directory-backed, crash-consistent store for Baby Dragon activities.
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    /// Open or initialize an activity store at `root`.
    /// Rejects symlink roots to avoid unintended redirects.
    pub fn open(root: impl AsRef<Path>) -> Result<Self, Error> {
        let root = root.as_ref().to_path_buf();
        if let Ok(meta) = fs::symlink_metadata(&root) {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(Error::Invalid);
            }
        } else {
            fs::create_dir_all(&root).map_err(|_| Error::Io)?;
        }
        let activities_dir = root.join("activities");
        if let Ok(meta) = fs::symlink_metadata(&activities_dir) {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(Error::Invalid);
            }
        } else {
            fs::create_dir_all(&activities_dir).map_err(|_| Error::Io)?;
        }
        Ok(Self { root })
    }

    /// Root directory of this store.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn index_path(&self) -> PathBuf {
        self.root.join("index.json")
    }

    fn activity_path(&self, activity: Activity) -> PathBuf {
        self.root
            .join("activities")
            .join(format!("activity-{}.json", activity.0))
    }

    fn read_index(&self) -> Result<StoreIndex, Error> {
        let path = self.index_path();
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(StoreIndex {
                version: STORE_VERSION,
                next_activity: 1,
                activities: BTreeMap::new(),
            }),
            Ok(meta) if meta.is_file() && meta.len() <= MAX_RECORD_BYTES => {
                let bytes = fs::read(&path).map_err(|_| Error::Io)?;
                let index: StoreIndex =
                    serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
                if index.version != STORE_VERSION {
                    return Err(Error::Invalid);
                }
                Ok(index)
            }
            _ => Err(Error::Invalid),
        }
    }

    fn atomic_write(&self, target: &Path, bytes: &[u8]) -> Result<(), Error> {
        let dir = target.parent().ok_or(Error::Invalid)?;
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_name = format!(".tmp-{}-{}.json", std::process::id(), seq);
        let tmp_path = dir.join(tmp_name);
        let write_result = (|| -> std::io::Result<()> {
            let mut file = File::create(&tmp_path)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            fs::rename(&tmp_path, target)?;
            Ok(())
        })();
        if write_result.is_err() {
            let _ = fs::remove_file(&tmp_path);
            return Err(Error::Io);
        }
        Ok(())
    }

    /// Allocate the next unused [`Activity`] ID and persist the counter.
    pub fn allocate_activity(&self) -> Result<Activity, Error> {
        let mut index = self.read_index()?;
        let id = index.next_activity.max(1);
        index.next_activity = id.checked_add(1).ok_or(Error::Capacity)?;
        let bytes = serde_json::to_vec_pretty(&index).map_err(|_| Error::Invalid)?;
        self.atomic_write(&self.index_path(), &bytes)?;
        Ok(Activity(id))
    }

    /// Atomically save an [`ActivityRecord`] and update the store index.
    pub fn save(&self, record: &ActivityRecord) -> Result<(), Error> {
        if record.version != STORE_VERSION {
            return Err(Error::Invalid);
        }
        let journal = record.restore_journal()?;
        let message_count = journal.since(journal.floor())?.len();
        let record_bytes = serde_json::to_vec_pretty(record).map_err(|_| Error::Invalid)?;
        if record_bytes.len() as u64 > MAX_RECORD_BYTES {
            return Err(Error::Capacity);
        }
        self.atomic_write(&self.activity_path(record.activity), &record_bytes)?;

        let mut index = self.read_index()?;
        index.next_activity = index.next_activity.max(record.activity.0.saturating_add(1));
        index.activities.insert(
            record.activity.0,
            ActivitySummary {
                activity: record.activity,
                title: record.title.clone(),
                document_path: record.document_path.clone(),
                updated_ms: record.updated_ms,
                message_count,
            },
        );
        let index_bytes = serde_json::to_vec_pretty(&index).map_err(|_| Error::Invalid)?;
        self.atomic_write(&self.index_path(), &index_bytes)?;
        Ok(())
    }

    /// Load and validate one [`ActivityRecord`] by ID. Returns `Ok(None)` if absent.
    pub fn load(&self, activity: Activity) -> Result<Option<ActivityRecord>, Error> {
        let path = self.activity_path(activity);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Ok(meta) if meta.is_file() && meta.len() <= MAX_RECORD_BYTES => {}
            _ => return Err(Error::Invalid),
        }
        let bytes = fs::read(&path).map_err(|_| Error::Io)?;
        let record: ActivityRecord = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
        if record.version != STORE_VERSION || record.activity != activity {
            return Err(Error::Invalid);
        }
        // Validate embedded journal integrity on load.
        let _ = record.restore_journal()?;
        Ok(Some(record))
    }

    /// List all stored activity summaries, most recently updated first.
    pub fn list(&self) -> Result<Vec<ActivitySummary>, Error> {
        let index = self.read_index()?;
        let mut list: Vec<ActivitySummary> = index.activities.into_values().collect();
        list.sort_by(|a, b| {
            b.updated_ms
                .cmp(&a.updated_ms)
                .then_with(|| b.activity.0.cmp(&a.activity.0))
        });
        Ok(list)
    }

    /// Erase one activity record and remove it from the index.
    pub fn delete(&self, activity: Activity) -> Result<(), Error> {
        let path = self.activity_path(activity);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(Error::Io),
        }
        let mut index = self.read_index()?;
        index.activities.remove(&activity.0);
        let index_bytes = serde_json::to_vec_pretty(&index).map_err(|_| Error::Invalid)?;
        self.atomic_write(&self.index_path(), &index_bytes)?;
        Ok(())
    }
}
