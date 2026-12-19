use serde_json::{Map, Value};

/// Options for importing a save with
/// [`SaveLibrary::import_save_with`](crate::SaveLibrary::import_save_with).
#[derive(Debug, Default, Clone)]
pub struct ImportOptions {
    pub(crate) metadata: Map<String, Value>,
}

impl ImportOptions {
    /// Returns the options of a plain import, like
    /// [`SaveLibrary::import_save`](crate::SaveLibrary::import_save)'s.
    pub fn new() -> Self {
        Self::default()
    }

    /// Stores `metadata` for the imported save, in the same write that adds
    /// it to its profile's state, so no library ever sees the save without
    /// it. See [`Entry::metadata`](crate::Entry::metadata).
    pub fn metadata(mut self, metadata: Map<String, Value>) -> Self {
        self.metadata = metadata;
        self
    }
}
