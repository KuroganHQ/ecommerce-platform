use std::time::Duration;

use chrono::{DateTime, Utc};
use object_store::path::Path;
use object_store::{ObjectStoreExt, PutPayload};
use platform::Error;
use platform::storage::Storage;
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::markets::invalid;
use crate::media::encode;

pub const MAX_PER_REQUEST: usize = 3;
const MAX_NAME_CHARS: usize = 255;
/// Within what the model reads without scaling it down, and the stricter limit per picture of a
/// request with more than 20 of them.
const MAX_SIDE: u32 = 1_568;
const KEEP: Duration = Duration::from_secs(7 * 24 * 3600);
static DECODING: Semaphore = Semaphore::const_new(1);

/// A picture uploaded for an AI theme request.
#[derive(Debug, Clone, Serialize, ToSchema)]
#[schema(as = AiThemePicture)]
pub struct Uploaded {
    pub id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = AiThemeRequestPicture)]
pub struct RequestPicture {
    /// From `POST /themes/ai-pictures`.
    pub id: Uuid,
    /// The file name, by which later requests refer to it (1–255 printable characters).
    pub name: String,
}

pub(super) fn key(tenant: Uuid, id: Uuid) -> Path {
    prefix(tenant).join(id.to_string())
}

fn prefix(tenant: Uuid) -> Path {
    Path::from(format!("theme-pictures/{tenant}"))
}

pub async fn upload(storage: &Storage, tenant: Uuid, bytes: Vec<u8>) -> Result<Uploaded, Error> {
    let internal = |e: &dyn std::fmt::Display| Error::Internal(e.to_string());
    let _slot = DECODING.acquire().await.map_err(|e| internal(&e))?;
    let picture = tokio::task::spawn_blocking(move || encode::fitted(&bytes, MAX_SIDE))
        .await
        .map_err(|e| internal(&e))?
        .map_err(|rejected| invalid(rejected.code(), rejected.detail()))?;
    let id = Uuid::now_v7();
    storage
        .private
        .put(&key(tenant, id), PutPayload::from(picture.bytes))
        .await?;
    Ok(Uploaded { id })
}

pub(super) async fn validate(
    storage: &Storage,
    tenant: Uuid,
    pictures: &[RequestPicture],
) -> Result<(), Error> {
    let named = |p: &RequestPicture| {
        !p.name.is_empty()
            && p.name.chars().count() <= MAX_NAME_CHARS
            && !p.name.chars().any(char::is_control)
    };
    if pictures.len() > MAX_PER_REQUEST || !pictures.iter().all(named) {
        return Err(invalid(
            "invalid_pictures",
            format!("send at most {MAX_PER_REQUEST} pictures, each with its file name"),
        ));
    }
    for p in pictures {
        let stored = match storage.private.head(&key(tenant, p.id)).await {
            Ok(_) => true,
            Err(object_store::Error::NotFound { .. }) => false,
            Err(e) => return Err(e.into()),
        };
        if !stored || expired(p.id, Utc::now()) {
            return Err(invalid(
                "ai_picture_missing",
                format!(
                    "the picture {} is no longer stored; upload it again",
                    p.name
                ),
            ));
        }
    }
    Ok(())
}

fn expired(id: Uuid, now: DateTime<Utc>) -> bool {
    id.get_timestamp()
        .and_then(|t| DateTime::from_timestamp(i64::try_from(t.to_unix().0).ok()?, 0))
        .is_some_and(|uploaded| uploaded + KEEP < now)
}

pub(crate) async fn expire(
    storage: &Storage,
    tenant: Uuid,
    now: DateTime<Utc>,
) -> Result<u64, Error> {
    let stored = storage
        .private
        .list_with_delimiter(Some(&prefix(tenant)))
        .await?;
    let mut deleted = 0;
    for object in stored.objects {
        let id = object
            .location
            .filename()
            .and_then(|name| Uuid::parse_str(name).ok());
        if id.is_some_and(|id| expired(id, now)) {
            storage.private.delete(&object.location).await?;
            deleted += 1;
        }
    }
    Ok(deleted)
}
