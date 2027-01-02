use object_store::path::Path;
use object_store::{ObjectStoreExt, PutPayload};
use platform::Error;
use platform::db::TenantTx;
use platform::queue::{self, NewJob};
use platform::storage::Storage;
use serde_json::json;
use uuid::Uuid;

use super::internal;
use super::reader::Part;
use super::record::Record;

pub fn upload_key(tenant: Uuid, id: Uuid, kind: &str) -> Path {
    Path::from(format!("move-uploads/{tenant}/{id}/{kind}"))
}

pub fn file_key(tenant: Uuid, id: Uuid, kind: &str) -> Path {
    Path::from(format!("moves/{tenant}/{id}/files/{kind}"))
}

pub async fn take_over(
    storage: &Storage,
    (tenant, id): (Uuid, Uuid),
    kind: &str,
) -> Result<(), Error> {
    let (from, to) = (upload_key(tenant, id, kind), file_key(tenant, id, kind));
    Ok(storage.private.copy(&from, &to).await?)
}

pub struct Chunk {
    pub number: i32,
    pub part: Part,
    key: String,
}

pub async fn put(
    storage: &Storage,
    (tenant, id): (Uuid, Uuid),
    turn: i32,
    records: &[Record],
) -> Result<String, Error> {
    let mut lines = Vec::new();
    for r in records {
        serde_json::to_writer(&mut lines, r).map_err(internal)?;
        lines.push(b'\n');
    }
    let key = format!("moves/{tenant}/{id}/records/{turn}.ndjson");
    storage
        .private
        .put(&Path::from(key.as_str()), PutPayload::from(lines))
        .await?;
    Ok(key)
}

pub async fn add(
    tx: &mut TenantTx,
    id: Uuid,
    number: i32,
    part: Part,
    key: &str,
    records: usize,
) -> Result<(), Error> {
    sqlx::query!(
        "INSERT INTO move_chunks (tenant_id, move_id, number, part, object_key, records)
         VALUES ($1, $2, $3, $4, $5, $6)",
        tx.tenant_id(),
        id,
        number,
        part.as_str(),
        key,
        i32::try_from(records).map_err(internal)?
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn chunk(tx: &mut TenantTx, id: Uuid, number: i32) -> Result<Option<Chunk>, Error> {
    let row = sqlx::query!(
        "SELECT number, part, object_key FROM move_chunks WHERE move_id = $1 AND number = $2",
        id,
        number
    )
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|r| {
        Ok(Chunk {
            number: r.number,
            part: Part::parse(&r.part).ok_or_else(|| internal("unknown part of a move"))?,
            key: r.object_key,
        })
    })
    .transpose()
}

pub async fn records(storage: &Storage, chunk: &Chunk) -> Result<Vec<Record>, Error> {
    let path = Path::from(chunk.key.as_str());
    let bytes = storage.private.get(&path).await?.bytes().await?;
    bytes
        .split(|b| *b == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).map_err(internal))
        .collect()
}

pub async fn sweep_later(tx: &mut TenantTx, id: Uuid) -> Result<(), Error> {
    let tenant = tx.tenant_id();
    let folders = [
        format!("moves/{tenant}/{id}/files/"),
        format!("moves/{tenant}/{id}/records/"),
        format!("move-uploads/{tenant}/{id}/"),
    ];
    let mut job = NewJob::new(
        crate::privacy::DELETE_OBJECTS_JOB,
        json!({ "keys": folders }),
    );
    job.tenant_id = Some(tenant);
    let no_upload_is_left = chrono::Duration::from_std(4 * crate::media::UPLOAD_URL_TTL);
    job.run_at = Some(chrono::Utc::now() + no_upload_is_left.map_err(internal)?);
    queue::enqueue(&mut **tx, &job).await?;
    Ok(())
}

pub async fn forget(
    tx: &mut TenantTx,
    id: Uuid,
    files: impl IntoIterator<Item = String>,
) -> Result<(), Error> {
    let tenant = tx.tenant_id();
    let mut keys = sqlx::query_scalar!(
        "DELETE FROM move_chunks WHERE move_id = $1 RETURNING object_key",
        id
    )
    .fetch_all(&mut **tx)
    .await?;
    for kind in files {
        keys.push(upload_key(tenant, id, &kind).to_string());
        keys.push(file_key(tenant, id, &kind).to_string());
    }
    for keys in keys.chunks(200) {
        let mut job = NewJob::new(crate::privacy::DELETE_OBJECTS_JOB, json!({ "keys": keys }));
        job.tenant_id = Some(tenant);
        queue::enqueue(&mut **tx, &job).await?;
    }
    Ok(())
}
