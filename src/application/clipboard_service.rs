use std::sync::{Arc, RwLock};

use crate::domain::clipboard::{
    ClipboardReplicaCursor, ClipboardReplicaPage, ClipboardReplicaRecord,
};

use crate::domain::clipboard::{
    ClipboardContentKind, ClipboardImageOcr, ClipboardLabel, ClipboardPage, ClipboardPasteMode,
    ClipboardPolicy, ClipboardQuery, ClipboardRepository, ClipboardSensitiveSettings,
    ClipboardSummary, ClipboardSyncPage, ClipboardSyncPreferences, ClipboardSyncRecord,
    ClipboardTimelinePage, ClipboardTimelineQuery,
};
use crate::domain::input_control::{InputControlRepository, InputPermissionState};
use crate::error::Result;

/// Application service for clipboard use cases. It coordinates the clipboard
/// aggregate with native input, while both capabilities remain behind domain
/// ports.
pub struct ClipboardApplicationService {
    ports: Option<ClipboardPorts>,
}

struct ClipboardPorts {
    repository: Arc<dyn ClipboardRepository>,
    input: Arc<dyn InputControlRepository>,
    sync_preferences: Arc<RwLock<ClipboardSyncPreferences>>,
}

use crate::domain::collections::{
    ClipboardCollection, CollectionDraft, CollectionVersion, TotpCode,
};
impl ClipboardApplicationService {
    /// Hosts without clipboard ownership do not construct any native ports.
    /// Preferences and commands cannot activate this service later.
    pub fn inactive() -> Self {
        Self { ports: None }
    }

    pub fn is_active(&self) -> bool {
        self.ports.is_some()
    }

    fn ports(&self) -> Result<&ClipboardPorts> {
        self.ports.as_ref().ok_or_else(|| {
            crate::Error::NotSupported("clipboard is inactive in this application".into())
        })
    }

    fn repository(&self) -> Result<&dyn ClipboardRepository> {
        Ok(self.ports()?.repository.as_ref())
    }

    pub async fn collection_app_pins(&self, app_id: String) -> Result<Vec<String>> {
        self.repository()?.collection_app_pins(app_id).await
    }
    pub async fn set_collection_app_pin(
        &self,
        id: String,
        app_id: String,
        pinned: bool,
    ) -> Result<()> {
        self.repository()?
            .set_collection_app_pin(id, app_id, pinned)
            .await
    }
    pub async fn collections(&self, after: String) -> Result<Vec<ClipboardCollection>> {
        self.repository()?.collections(after).await
    }
    pub async fn collection(&self, id: String) -> Result<Option<ClipboardCollection>> {
        self.repository()?.collection(id).await
    }
    pub async fn save_collection(&self, draft: CollectionDraft) -> Result<ClipboardCollection> {
        self.repository()?.save_collection(draft).await
    }
    pub async fn change_collection(
        &self,
        id: String,
        base: Option<CollectionVersion>,
        favorite: Option<bool>,
    ) -> Result<ClipboardCollection> {
        self.repository()?
            .change_collection(id, base, favorite)
            .await
    }
    pub async fn apply_collection(&self, record: ClipboardCollection) -> Result<bool> {
        let p = self.sync_preferences();
        if !p.enabled {
            return Err(crate::error::Error::Clipboard(
                "clipboard synchronization is disabled".into(),
            ));
        }
        self.repository()?
            .apply_collection(record, p.sync_edits_and_deletes, p.sync_favorites)
            .await
    }
    pub async fn receive_collection(
        &self,
        record: ClipboardCollection,
        edits: bool,
        favorites: bool,
    ) -> Result<bool> {
        let p = self.sync_preferences();
        if !p.enabled {
            return Err(crate::error::Error::Clipboard(
                "clipboard synchronization is disabled".into(),
            ));
        }
        self.repository()?
            .apply_collection(
                record,
                edits && p.sync_edits_and_deletes,
                favorites && p.sync_favorites,
            )
            .await
    }
    pub async fn collection_value(&self, id: String, item: String) -> Result<TotpCode> {
        self.collection(id)
            .await?
            .ok_or_else(|| crate::error::Error::Clipboard("Collection not found".into()))?
            .item_value(&item, chrono::Utc::now().timestamp_millis())
            .map_err(crate::error::Error::Clipboard)
    }

    /// Clipboard insertion must not wait behind unrelated network commands
    /// just to query local Accessibility permission.
    pub fn input_permission_state(&self) -> InputPermissionState {
        self.ports
            .as_ref()
            .map_or(InputPermissionState::Unsupported, |ports| {
                ports.input.permission_state()
            })
    }

    pub async fn shutdown(&self) {
        if let Some(ports) = &self.ports {
            ports.repository.shutdown().await;
        }
    }

    pub fn new(
        repository: Arc<dyn ClipboardRepository>,
        input: Arc<dyn InputControlRepository>,
    ) -> Self {
        Self::with_sync_preferences(
            repository,
            input,
            Arc::new(RwLock::new(ClipboardSyncPreferences::default())),
        )
    }

    pub fn with_sync_preferences(
        repository: Arc<dyn ClipboardRepository>,
        input: Arc<dyn InputControlRepository>,
        sync_preferences: Arc<RwLock<ClipboardSyncPreferences>>,
    ) -> Self {
        Self {
            ports: Some(ClipboardPorts {
                repository,
                input,
                sync_preferences,
            }),
        }
    }

    pub async fn save_edited(
        &self,
        session: String,
        source_id: u64,
        payload: crate::domain::clipboard::ClipboardPayload,
    ) -> Result<u64> {
        self.repository()?
            .save_edited(session, source_id, payload)
            .await
    }

    pub async fn copy_edited(&self, id: u64) -> Result<()> {
        self.repository()?.copy_edited(id).await
    }

    pub async fn edit_origins(&self, ids: Vec<u64>) -> Result<Vec<(u64, u64)>> {
        self.repository()?.edit_origins(ids).await
    }

    pub async fn revision(&self) -> Result<u64> {
        self.repository()?.revision().await
    }

    pub fn subscribe_captures(
        &self,
    ) -> Option<tokio::sync::broadcast::Receiver<crate::domain::clipboard::ClipboardCaptureEvent>>
    {
        self.ports.as_ref()?.repository.subscribe_captures()
    }

    pub fn subscribe_changes(&self) -> Option<tokio::sync::broadcast::Receiver<()>> {
        self.ports.as_ref()?.repository.subscribe_changes()
    }

    pub fn subscribe_ocr_changes(&self) -> Option<tokio::sync::broadcast::Receiver<u64>> {
        self.ports.as_ref()?.repository.subscribe_ocr_changes()
    }

    pub fn subscribe_sync_changes(
        &self,
    ) -> Option<tokio::sync::broadcast::Receiver<ClipboardSyncRecord>> {
        self.ports.as_ref()?.repository.subscribe_sync_changes()
    }

    pub fn sync_preferences(&self) -> ClipboardSyncPreferences {
        let Some(ports) = &self.ports else {
            return ClipboardSyncPreferences {
                enabled: false,
                update_system_clipboard: false,
                sync_edits_and_deletes: false,
                sync_favorites: false,
            };
        };
        *ports
            .sync_preferences
            .read()
            .unwrap_or_else(|error| error.into_inner())
    }

    pub fn update_sync_preferences(&self, preferences: ClipboardSyncPreferences) {
        let Some(ports) = &self.ports else {
            return;
        };
        *ports
            .sync_preferences
            .write()
            .unwrap_or_else(|error| error.into_inner()) = preferences;
    }

    pub fn should_send_sync_record(&self, record: &ClipboardSyncRecord) -> bool {
        let preferences = self.sync_preferences();
        if !preferences.enabled || !is_device_syncable_kind(record.kind) {
            return false;
        }
        match record.change_kind {
            crate::domain::clipboard::ClipboardSyncChangeKind::Edit
            | crate::domain::clipboard::ClipboardSyncChangeKind::Delete => {
                preferences.sync_edits_and_deletes
            }
            crate::domain::clipboard::ClipboardSyncChangeKind::Favorite => {
                preferences.sync_favorites
            }
            crate::domain::clipboard::ClipboardSyncChangeKind::Label => true,
            crate::domain::clipboard::ClipboardSyncChangeKind::Copy
            | crate::domain::clipboard::ClipboardSyncChangeKind::Snapshot => true,
        }
    }

    pub async fn current_summary(&self) -> Result<Option<ClipboardSummary>> {
        self.repository()?.current_summary().await
    }

    pub async fn history(&self, query: ClipboardQuery) -> Result<ClipboardPage> {
        self.repository()?.history(query).await
    }

    pub async fn timeline(
        &self,
        query: ClipboardTimelineQuery,
    ) -> Result<Option<ClipboardTimelinePage>> {
        self.repository()?.timeline(query).await
    }

    pub async fn image_png(&self, id: u64) -> Result<Option<Vec<u8>>> {
        self.repository()?.image_png(id).await
    }

    pub async fn image_ocr(&self, id: u64) -> Result<Option<ClipboardImageOcr>> {
        self.repository()?.image_ocr(id).await
    }

    pub async fn file_paths(&self, id: u64) -> Result<Vec<String>> {
        self.repository()?.file_paths(id).await
    }

    pub async fn text_content(&self, id: u64) -> Result<String> {
        self.repository()?.text_content(id).await
    }

    pub async fn export_records(
        &self,
        ids: Vec<u64>,
    ) -> Result<Vec<crate::domain::clipboard::ClipboardExportRecord>> {
        self.repository()?.export_records(ids).await
    }

    pub async fn validate_export(&self, versions: Vec<(u64, String)>) -> Result<bool> {
        self.repository()?.validate_export(versions).await
    }

    pub async fn text_preview(
        &self,
        id: u64,
        format: Option<crate::domain::clipboard::ClipboardTextFormat>,
    ) -> Result<crate::domain::clipboard::ClipboardTextPreview> {
        self.repository()?.text_preview(id, format).await
    }

    pub async fn set_files(&self, paths: Vec<String>) -> Result<()> {
        self.repository()?.set_files(paths).await
    }

    pub async fn safe_html_preview(&self, id: u64) -> Result<Option<String>> {
        self.repository()?.safe_html_preview(id).await
    }

    pub async fn sensitive_settings(&self) -> Result<ClipboardSensitiveSettings> {
        self.repository()?.sensitive_settings().await
    }

    pub async fn update_sensitive_settings(
        &self,
        settings: ClipboardSensitiveSettings,
    ) -> Result<()> {
        self.repository()?.update_sensitive_settings(settings).await
    }

    pub async fn policy(&self) -> Result<ClipboardPolicy> {
        self.repository()?.policy().await
    }

    pub async fn update_policy(&self, policy: ClipboardPolicy) -> Result<()> {
        self.repository()?.update_policy(policy).await
    }

    pub async fn set_ephemeral_text(&self, content: &str) -> Result<String> {
        self.repository()?.set_ephemeral_text(content).await
    }
    pub async fn clear_ephemeral_text(&self, receipt: &str) -> Result<bool> {
        self.repository()?.clear_ephemeral_text(receipt).await
    }

    pub async fn clear_owned_ephemeral_text(&self) -> Result<bool> {
        self.repository()?.clear_owned_ephemeral_text().await
    }

    pub async fn set_text(&self, content: &str) -> Result<()> {
        self.repository()?.set_text(content).await
    }

    /// Restores a record to the local system clipboard without emitting a
    /// paste shortcut. Desktop clipboard managers use this for explicit copy
    /// actions while double-click insertion uses `paste_record` below.
    pub async fn copy_record(&self, id: u64) -> Result<()> {
        self.repository()?
            .activate(id, ClipboardPasteMode::Source)
            .await
            .map(|_| ())
    }

    pub async fn clear_history(&self) -> Result<()> {
        self.repository()?.clear_history().await
    }

    pub async fn delete(&self, id: u64) -> Result<()> {
        self.repository()?.delete(id).await
    }

    pub async fn app_pins(
        &self,
        app_id: String,
        query: ClipboardQuery,
    ) -> Result<Vec<ClipboardSummary>> {
        self.repository()?.app_pins(app_id, query).await
    }

    pub async fn set_app_pin(&self, id: u64, app_id: String, pinned: bool) -> Result<()> {
        self.repository()?.set_app_pin(id, app_id, pinned).await
    }

    pub async fn set_favorite(&self, id: u64, favorite: bool) -> Result<()> {
        self.repository()?.set_favorite(id, favorite).await
    }

    pub async fn labels(&self) -> Result<Vec<ClipboardLabel>> {
        self.repository()?.labels().await
    }

    pub async fn create_label(&self, name: &str, color: &str) -> Result<ClipboardLabel> {
        self.repository()?.create_label(name, color).await
    }

    pub async fn update_label(&self, label_id: &str, name: &str, color: &str) -> Result<()> {
        self.repository()?.update_label(label_id, name, color).await
    }

    pub async fn delete_label(&self, label_id: &str) -> Result<()> {
        self.repository()?.delete_label(label_id).await
    }

    pub async fn set_labels(&self, id: u64, label_ids: Vec<String>) -> Result<()> {
        self.repository()?.set_labels(id, label_ids).await
    }

    pub async fn set_label_membership(
        &self,
        id: u64,
        label_id: &str,
        attached: bool,
    ) -> Result<()> {
        self.repository()?
            .set_label_membership(id, label_id, attached)
            .await
    }

    pub async fn edit_text(&self, id: u64, content: &str) -> Result<()> {
        self.repository()?.edit_text(id, content).await
    }

    pub async fn sync_records(
        &self,
        after_local_id: u64,
        limit: usize,
    ) -> Result<ClipboardSyncPage> {
        let mut page = self
            .repository()?
            .sync_records(after_local_id, limit)
            .await?;
        page.records
            .retain(|(_, record)| is_device_syncable_kind(record.kind));
        Ok(page)
    }

    pub async fn sync_record_requires_payload(
        &self,
        sync_id: &str,
        revision: u64,
        updated_by_device_id: &str,
    ) -> Result<bool> {
        self.repository()?
            .sync_record_requires_payload(sync_id, revision, updated_by_device_id)
            .await
    }

    pub async fn apply_sync_record(
        &self,
        record: ClipboardSyncRecord,
        relay_change: bool,
    ) -> Result<bool> {
        let repository = self.repository()?;
        let preferences = self.sync_preferences();
        if !self.should_send_sync_record(&record) {
            return Ok(false);
        }
        repository
            .apply_sync_record(record, preferences.update_system_clipboard, relay_change)
            .await
    }

    pub async fn replica_page(
        &self,
        cursor: Option<ClipboardReplicaCursor>,
        limit: usize,
    ) -> Result<ClipboardReplicaPage> {
        self.repository()?.replica_page(cursor, limit).await
    }

    pub async fn replica_record(&self, sync_id: &str) -> Result<Option<ClipboardReplicaRecord>> {
        self.repository()?.replica_record(sync_id).await
    }

    pub async fn check_replica_storage(&self, replica: &ClipboardReplicaRecord) -> Result<()> {
        self.repository()?.check_replica_storage(replica).await
    }

    pub async fn replica_selection(&self) -> Result<Option<ClipboardSyncRecord>> {
        self.repository()?.replica_selection().await
    }

    pub async fn replica_labels(&self) -> Result<Vec<ClipboardLabel>> {
        self.repository()?.replica_labels().await
    }

    pub async fn apply_replica_labels(&self, labels: Vec<ClipboardLabel>) -> Result<usize> {
        if !self.sync_preferences().enabled {
            return Err(crate::Error::Clipboard(
                "clipboard synchronization is disabled".into(),
            ));
        }
        self.repository()?.apply_replica_labels(labels).await
    }

    pub async fn apply_replica_record(&self, mut replica: ClipboardReplicaRecord) -> Result<bool> {
        let preferences = self.sync_preferences();
        if !self.should_send_sync_record(&replica.record) {
            return Err(crate::Error::Clipboard(
                "clipboard synchronization is disabled for this change".into(),
            ));
        }
        // A snapshot cannot bypass preferences for already existing records.
        if let Some(current) = self
            .repository()?
            .replica_record(&replica.record.sync_id)
            .await?
        {
            if !preferences.sync_edits_and_deletes
                && (
                    replica.record.revision,
                    &replica.record.updated_by_device_id,
                ) > (
                    current.record.revision,
                    &current.record.updated_by_device_id,
                )
                && (replica.record.deleted != current.record.deleted
                    || replica.record.text != current.record.text
                    || replica.record.html != current.record.html
                    || replica.record.rtf != current.record.rtf
                    || replica.record.image_png != current.record.image_png)
            {
                return Err(crate::Error::Clipboard(
                    "clipboard edits and deletes synchronization is disabled".into(),
                ));
            }
            if !preferences.sync_favorites {
                replica.record.favorite = current.record.favorite;
                replica.record.favorite_revision = current.record.favorite_revision;
                replica.record.favorite_updated_by_device_id =
                    current.record.favorite_updated_by_device_id;
            }
        } else {
            if replica.record.deleted && !preferences.sync_edits_and_deletes {
                return Err(crate::Error::Clipboard(
                    "clipboard deletes synchronization is disabled".into(),
                ));
            }
            if !preferences.sync_favorites {
                replica.record.favorite = false;
            }
        }
        self.repository()?
            .apply_replica_record(replica, preferences.update_system_clipboard)
            .await
    }

    /// Restores a record locally, then emits the native paste shortcut at the
    /// host's current focus. This single use case works for text, HTML, images,
    /// and file lists because applications consume the system clipboard.
    pub async fn paste_record(&self, id: u64) -> Result<()> {
        self.paste_record_as(id, ClipboardPasteMode::Source).await
    }

    pub async fn paste_record_as(&self, id: u64, mode: ClipboardPasteMode) -> Result<()> {
        let kind = self.prepare_record_as(id, mode).await?;
        self.paste_prepared(kind).await
    }

    /// Resolve and convert a history record, then place the resulting payload
    /// on the system clipboard without emitting a paste shortcut yet.
    pub async fn prepare_record_as(
        &self,
        id: u64,
        mode: ClipboardPasteMode,
    ) -> Result<ClipboardContentKind> {
        self.repository()?.activate(id, mode).await
    }

    /// Paste a payload already prepared by `prepare_record_as`.
    pub async fn paste_prepared(&self, kind: ClipboardContentKind) -> Result<()> {
        self.ports()?
            .input
            .paste_clipboard(matches!(
                kind,
                ClipboardContentKind::Text | ClipboardContentKind::Html
            ))
            .await
    }

    /// Type already-resolved clipboard text as physical keyboard events. The
    /// caller owns target-window preparation because desktop UI surfaces must
    /// restore focus before injection starts.
    pub async fn type_text_as_keys(&self, text: &str) -> Result<()> {
        self.ports()?.input.type_text_as_keys(text).await
    }
}

fn is_device_syncable_kind(kind: ClipboardContentKind) -> bool {
    // File clipboard entries contain paths that are meaningful only on the
    // source device. Nearby Transfer is the explicit cross-device file path.
    kind != ClipboardContentKind::Files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inactive_clipboard_has_no_ports_even_after_settings_replay() {
        assert!(tokio::runtime::Handle::try_current().is_err());
        let clipboard = ClipboardApplicationService::inactive();
        clipboard.update_sync_preferences(ClipboardSyncPreferences::default());
        assert!(!clipboard.is_active());
        assert_eq!(
            clipboard.input_permission_state(),
            InputPermissionState::Unsupported
        );
        let prefs = clipboard.sync_preferences();
        assert!(!prefs.enabled);
        assert!(!prefs.update_system_clipboard);
        assert!(!prefs.sync_edits_and_deletes);
        assert!(!prefs.sync_favorites);
        assert!(clipboard.subscribe_changes().is_none());
        assert!(clipboard.subscribe_captures().is_none());
        assert!(clipboard.subscribe_ocr_changes().is_none());
        assert!(clipboard.subscribe_sync_changes().is_none());
        tokio_test::block_on(async {
            assert!(matches!(
                clipboard.history(ClipboardQuery::recent(1)).await,
                Err(crate::Error::NotSupported(_))
            ));
            assert!(clipboard.current_summary().await.is_err());
            assert!(clipboard.set_text("should not be written").await.is_err());
            assert!(clipboard.set_ephemeral_text("private").await.is_err());
            assert!(clipboard
                .update_policy(ClipboardPolicy::default())
                .await
                .is_err());
            assert!(clipboard
                .paste_prepared(ClipboardContentKind::Text)
                .await
                .is_err());
            assert!(clipboard.type_text_as_keys("x").await.is_err());
            assert!(clipboard.collections(String::new()).await.is_err());
            assert!(clipboard.sync_records(0, 20).await.is_err());
            assert!(clipboard.replica_page(None, 20).await.is_err());
            clipboard.shutdown().await;
        });
    }

    #[test]
    fn file_paths_never_leave_the_source_device() {
        assert!(!is_device_syncable_kind(ClipboardContentKind::Files));
        assert!(is_device_syncable_kind(ClipboardContentKind::Text));
        assert!(is_device_syncable_kind(ClipboardContentKind::Html));
        assert!(is_device_syncable_kind(ClipboardContentKind::Image));
    }
}
