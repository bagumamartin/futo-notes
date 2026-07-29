use std::collections::HashSet;

use futo_notes_core::files::{classify_incoming_sync_path, IncomingSyncPath};
use futo_notes_core::image::is_syncable_filename;

use crate::checkpoint::ObjectState;
use crate::server::Mutation;
use crate::session::connect::collection_error;
use crate::sync::encrypted_note::{decrypt, state_from_remote};
use crate::sync::outcome::note_id;
use crate::sync::vault::write_content;
use crate::sync::vault_fs;
use crate::sync::{FailureKind, SyncErrorKind, SyncFailure};

use super::PushContext;

fn eligible_deletions(
    missing: Vec<(String, ObjectState)>,
    claimed_missing: &HashSet<String>,
    context: &PushContext<'_>,
) -> Vec<(String, ObjectState)> {
    missing
        .into_iter()
        .filter(|(name, _)| !claimed_missing.contains(name))
        .filter(|(name, _)| is_syncable_filename(name))
        .filter_map(|(name, _)| {
            context
                .state
                .object_map
                .get(&name)
                .cloned()
                .map(|entry| (name, entry))
        })
        .collect()
}

async fn apply_delete_conflict(
    context: &mut PushContext<'_>,
    name: &str,
    entry: &ObjectState,
) -> Result<(), SyncErrorKind> {
    let current = context
        .http
        .object(&context.state.collection_id, &entry.object_id)
        .await
        .map_err(collection_error)?;
    let Ok(remote) = decrypt(context.http, &context.state.vault_key, &current).await else {
        return Ok(());
    };
    let target = match classify_incoming_sync_path(&remote.name) {
        IncomingSyncPath::Accept => remote.name.clone(),
        IncomingSyncPath::Sanitize(name) => name,
        _ => name.to_owned(),
    };
    write_content(context.root, &target, &remote.content, context.pre_write)
        .map_err(SyncErrorKind::Io)?;
    let remote_state = state_from_remote(&remote);
    if let Some(mtime) = remote_state.mtime_ms {
        let _ = vault_fs::set_mtime_ms(context.root, &target, mtime);
    }
    context.state.object_map.remove(name);
    context
        .state
        .object_map
        .insert(target.clone(), remote_state);
    context.summary.downloaded += 1;
    context.summary.conflicts += 1;
    context.summary.local_writes_applied += 1;
    context.summary.peer_updated_ids.push(note_id(&target));
    Ok(())
}

pub(super) async fn delete_missing_objects(
    mut context: PushContext<'_>,
    missing: Vec<(String, ObjectState)>,
    claimed_missing: &HashSet<String>,
) -> Result<(), SyncErrorKind> {
    let deleted = eligible_deletions(missing, claimed_missing, &context);

    for (name, entry) in deleted {
        match context
            .http
            .delete_object(
                &context.state.collection_id,
                &entry.object_id,
                entry.version,
            )
            .await
        {
            Ok(Mutation::Written(write)) => {
                context.state.max_version = context.state.max_version.max(write.collection_version);
                context.state.object_map.remove(&name);
                context.summary.deleted += 1;
                context.summary.deleted_ids.push(note_id(&name));
            }
            Ok(Mutation::Conflict(_)) => {
                apply_delete_conflict(&mut context, &name, &entry).await?;
            }
            Err(error) => context.summary.failures.push(SyncFailure {
                filename: name,
                kind: FailureKind::Delete,
                status_code: error.status,
            }),
        }
    }
    Ok(())
}
