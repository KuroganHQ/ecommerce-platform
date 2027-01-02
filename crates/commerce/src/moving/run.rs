use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use object_store::signer::{HeaderName, HeaderValue, Method, SignedUrlOptions};
use object_store::{ObjectStoreExt, PutPayload};
use platform::Error;
use platform::crypto::SecretBox;
use platform::db::{TenantTx, tenant_tx};
use platform::http::{FetchError, Limits, SafeClient};
use platform::queue::{self, NewJob};
use platform::storage::Storage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::html::OldShop;
use super::reader::{Cursor, Part, Platform, ReadError, Reader};
use super::record::Note;
use super::report::Report;
use super::source::{self, Defaults, FileKind, Opening, Way};
use super::tabular::{self, Columns, MoveFile};
use super::writer::{self, Writer, pictures};
use super::{QUEUE, begin, internal, stage};
use crate::audit;
use crate::markets::invalid;
use crate::media::{self, UploadTarget};
use crate::portability::imports::lock_tenant;

pub const JOB: &str = "moving.step";
pub const PICTURES_JOB: &str = "moving.pictures";
pub const KEEP_DAYS: i32 = 30;
const TURN: Duration = Duration::from_secs(8);
const ATTEMPTS: i32 = 5;
const PICTURE_ATTEMPTS: i32 = 20;
const CONTENT_TYPE: &str = "application/octet-stream";
const LINK_LIMITS: Limits = Limits {
    max_bytes: tabular::MAX_BYTES,
    timeout: Duration::from_secs(120),
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MoveStatus {
    /// Waiting for files or keys.
    Collecting,
    Reading,
    /// Read: the report says what writing will do.
    Ready,
    Writing,
    Done,
    /// Stopped; `resume` goes on where it was.
    Failed,
    Cancelled,
}

impl MoveStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Collecting => "collecting",
            Self::Reading => "reading",
            Self::Ready => "ready",
            Self::Writing => "writing",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    fn parse(s: &str) -> Self {
        [
            Self::Reading,
            Self::Ready,
            Self::Writing,
            Self::Done,
            Self::Failed,
            Self::Cancelled,
        ]
        .into_iter()
        .find(|x| x.as_str() == s)
        .unwrap_or(Self::Collecting)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewMove {
    pub platform: Platform,
    pub way: Way,
    /// The old shop's address as a person types it: `www.example.cz`.
    #[schema(example = "www.example.cz")]
    pub address: String,
    /// Its language and currency hold for what the old shop leaves unsaid.
    pub market_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewFile {
    pub name: String,
    /// At most 100 MB.
    pub size: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FileCheck {
    /// Columns matched by hand: our field to the file's column.
    #[serde(default)]
    pub columns: BTreeMap<String, String>,
}

/// Keys of a connection, or the permanent link of each file. Never shown again.
#[derive(Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Access {
    /// An empty value forgets one.
    pub values: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Parts {
    /// What to move; absent = everything the files or the key give.
    pub parts: Option<Vec<Part>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct PictureCount {
    pub waiting: i64,
    /// Copied; the sizes for the shop are being made.
    pub processing: i64,
    pub done: i64,
    pub failed: i64,
    /// Addresses of the first ones that could not be copied.
    pub failed_examples: Vec<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Move {
    pub id: Uuid,
    pub platform: Platform,
    pub way: Way,
    /// The old shop, as it was typed last.
    pub address: String,
    pub market_id: Uuid,
    pub status: MoveStatus,
    /// `reading` or `writing`: what `resume` goes on with.
    pub failed_step: Option<String>,
    /// Chosen parts; empty = all.
    pub parts: Vec<Part>,
    pub files: BTreeMap<String, MoveFile>,
    /// Names of the keys or links that are stored.
    pub access: Vec<String>,
    /// What reading found and writing will do.
    pub report: Report,
    /// What writing did.
    pub result: Report,
    pub pictures: PictureCount,
    /// The old shop asked us to wait until then.
    pub waiting_until: Option<DateTime<Utc>>,
    /// Stable snake_case, in the words of the admin there.
    pub error: Option<String>,
    pub error_detail: Option<String>,
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    /// When the old shop was last read from the beginning.
    pub read_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct MoveList {
    /// Newest first, at most 20; an open one is the first.
    pub items: Vec<Move>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct FileUpload {
    /// PUT the file here with exactly these headers, then `check` it.
    pub upload: UploadTarget,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Position {
    #[serde(default)]
    part: Option<Part>,
    #[serde(default)]
    after: Option<String>,
    #[serde(default)]
    chunk: i32,
    #[serde(default)]
    index: usize,
}

struct Row {
    id: Uuid,
    source_id: Uuid,
    platform: String,
    address: String,
    market_id: Uuid,
    way: String,
    status: String,
    failed_step: Option<String>,
    parts: Value,
    files: Value,
    access: Option<Vec<u8>>,
    access_names: Vec<String>,
    choices: Value,
    turn: i32,
    position: Value,
    report: Value,
    result: Value,
    waiting_until: Option<DateTime<Utc>>,
    error: Option<String>,
    error_detail: Option<String>,
    created_by: String,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    read_at: Option<DateTime<Utc>>,
    finished_at: Option<DateTime<Utc>>,
}

fn of<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, Error> {
    serde_json::from_value(v).map_err(internal)
}

fn to(v: &impl Serialize) -> Result<Value, Error> {
    serde_json::to_value(v).map_err(internal)
}

impl Row {
    fn status(&self) -> MoveStatus {
        MoveStatus::parse(&self.status)
    }

    fn platform(&self) -> Result<Platform, Error> {
        Platform::parse(&self.platform).ok_or_else(|| internal("unknown platform of a move"))
    }

    fn files(&self) -> Result<BTreeMap<String, MoveFile>, Error> {
        of(self.files.clone())
    }

    fn choices(&self) -> Result<BTreeMap<String, String>, Error> {
        of(self.choices.clone())
    }

    fn given(&self) -> Result<Vec<String>, Error> {
        let mut names = self.access_names.clone();
        names.extend(self.choices()?.into_keys());
        names.sort();
        Ok(names)
    }

    fn old(&self) -> Result<OldShop, Error> {
        OldShop::parse(&self.address).ok_or_else(|| internal("unreadable address of a move"))
    }

    fn view(self, pictures: PictureCount) -> Result<Move, Error> {
        Ok(Move {
            access: self.given()?,
            id: self.id,
            platform: self.platform()?,
            way: Way::parse(&self.way),
            market_id: self.market_id,
            status: self.status(),
            parts: of(self.parts)?,
            files: of(self.files)?,
            report: of(self.report)?,
            result: of(self.result)?,
            address: self.address,
            failed_step: self.failed_step,
            pictures,
            waiting_until: self.waiting_until,
            error: self.error,
            error_detail: self.error_detail,
            created_by: self.created_by,
            created_at: self.created_at,
            updated_at: self.updated_at,
            read_at: self.read_at,
            finished_at: self.finished_at,
        })
    }
}

macro_rules! rows {
    ($tail:literal $(, $arg:expr)*) => {
        sqlx::query_as!(
            Row,
            "SELECT m.id, m.source_id, s.platform, s.typed_address AS address, m.market_id, m.way, m.status,
                    m.failed_step, m.parts, m.files, m.access, m.access_names, s.choices, m.turn, m.position,
                    m.report, m.result, m.waiting_until, m.error, m.error_detail, m.created_by,
                    m.created_at, m.updated_at, m.read_at, m.finished_at
             FROM shop_moves m JOIN move_sources s ON s.id = m.source_id " + $tail
            $(, $arg)*
        )
    };
}

async fn row(tx: &mut TenantTx, id: Uuid) -> Result<Row, Error> {
    rows!("WHERE m.id = $1", id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(Error::NotFound)
}

async fn locked(tx: &mut TenantTx, id: Uuid) -> Result<Row, Error> {
    rows!("WHERE m.id = $1 FOR UPDATE OF m", id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(Error::NotFound)
}

async fn pictures_of(tx: &mut TenantTx, id: Uuid) -> Result<PictureCount, Error> {
    let n = sqlx::query!(
        r#"SELECT count(*) FILTER (WHERE p.status = 'waiting') AS "waiting!",
                  count(*) FILTER (WHERE p.status = 'processing'
                      OR (p.status = 'done' AND a.status = 'processing')) AS "processing!",
                  count(*) FILTER (WHERE p.status = 'done'
                      AND (a.id IS NULL OR a.status = 'ready')) AS "done!",
                  count(*) FILTER (WHERE p.status = 'failed'
                      OR (p.status = 'done' AND a.status = 'failed')) AS "failed!",
                  (array_agg(p.url ORDER BY p.id) FILTER (WHERE p.status = 'failed'
                      OR (p.status = 'done' AND a.status = 'failed')))[1:5] AS examples
           FROM move_pictures p LEFT JOIN assets a ON a.id = p.asset_id
           WHERE p.move_id = $1"#,
        id
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(PictureCount {
        waiting: n.waiting,
        processing: n.processing,
        done: n.done,
        failed: n.failed,
        failed_examples: n.examples.unwrap_or_default(),
    })
}

pub async fn get(tx: &mut TenantTx, id: Uuid) -> Result<Move, Error> {
    let pictures = pictures_of(tx, id).await?;
    row(tx, id).await?.view(pictures)
}

pub async fn list(tx: &mut TenantTx) -> Result<MoveList, Error> {
    let rows = rows!("ORDER BY (m.status NOT IN ('done', 'cancelled')) DESC, m.id DESC LIMIT 20")
        .fetch_all(&mut **tx)
        .await?;
    let mut items = Vec::new();
    for r in rows {
        let pictures = pictures_of(tx, r.id).await?;
        items.push(r.view(pictures)?);
    }
    Ok(MoveList { items })
}

fn conflict(code: &'static str, detail: impl Into<String>) -> Error {
    Error::Conflict {
        code,
        detail: detail.into(),
    }
}

async fn record(
    tx: &mut TenantTx,
    actor: &str,
    action: &str,
    id: Uuid,
    with: Value,
) -> Result<(), Error> {
    audit::record(tx, actor, action, "shop_move", Some(&id.to_string()), &with).await?;
    Ok(())
}

pub async fn create(tx: &mut TenantTx, actor: &str, input: &NewMove) -> Result<Move, Error> {
    if !source::ways(input.platform).contains(&input.way) {
        return Err(invalid("invalid_way", "this platform has no such way"));
    }
    let old = OldShop::parse(&input.address)
        .ok_or_else(|| invalid("invalid_address", "the address of the old shop is not one"))?;
    let tenant = tx.tenant_id();
    let source = sqlx::query_scalar!(
        "INSERT INTO move_sources (id, tenant_id, platform, address, typed_address)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (tenant_id, platform, address)
         DO UPDATE SET typed_address = EXCLUDED.typed_address
         RETURNING id",
        crate::id::new_id(),
        tenant,
        input.platform.as_str(),
        old.address(),
        old.typed()
    )
    .fetch_one(&mut **tx)
    .await?;
    let id = crate::id::new_id();
    sqlx::query!(
        "INSERT INTO shop_moves (id, tenant_id, source_id, market_id, way, created_by)
         VALUES ($1, $2, $3, $4, $5, $6)",
        id,
        tenant,
        source,
        input.market_id,
        input.way.as_str(),
        actor
    )
    .execute(&mut **tx)
    .await
    .map_err(|e| {
        let constraint = e.as_database_error().and_then(|d| d.constraint());
        if constraint == Some("shop_moves_one_open") {
            conflict("move_open", "finish or cancel the move that is open first")
        } else {
            crate::catalog::db_error(e)
        }
    })?;
    let with = json!({ "platform": input.platform, "way": input.way, "address": old.address() });
    record(tx, actor, "shop_move.created", id, with).await?;
    get(tx, id).await
}

async fn open_to_change(tx: &mut TenantTx, id: Uuid) -> Result<Row, Error> {
    let r = locked(tx, id).await?;
    let writing = r.failed_step.as_deref() == Some("writing");
    match r.status() {
        MoveStatus::Collecting | MoveStatus::Ready => Ok(r),
        MoveStatus::Failed if !writing => Ok(r),
        _ => Err(conflict("move_busy", format!("the move is {}", r.status))),
    }
}

async fn changing(tx: &mut TenantTx, id: Uuid) -> Result<Row, Error> {
    let r = open_to_change(tx, id).await?;
    if r.status() != MoveStatus::Collecting {
        stage::forget(tx, id, []).await?;
        sqlx::query!(
            "UPDATE shop_moves SET status = 'collecting', failed_step = NULL, error = NULL,
                    error_detail = NULL, position = '{}', report = '{}', updated_at = now()
             WHERE id = $1",
            id
        )
        .execute(&mut **tx)
        .await?;
    }
    Ok(r)
}

fn kind_of(r: &Row, kind: &str) -> Result<&'static FileKind, Error> {
    if Way::parse(&r.way) != Way::Files {
        return Err(invalid("invalid_way", "this move takes a key, not files"));
    }
    source::files(r.platform()?)
        .iter()
        .find(|k| k.name == kind)
        .ok_or(Error::NotFound)
}

async fn save_files(
    tx: &mut TenantTx,
    id: Uuid,
    files: &BTreeMap<String, MoveFile>,
) -> Result<(), Error> {
    sqlx::query!(
        "UPDATE shop_moves SET files = $2, updated_at = now() WHERE id = $1",
        id,
        to(files)?
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn upload(
    tx: &mut TenantTx,
    storage: &Storage,
    id: Uuid,
    kind: &str,
    input: &NewFile,
) -> Result<FileUpload, Error> {
    let r = changing(tx, id).await?;
    let kind = kind_of(&r, kind)?;
    if !(1..=tabular::MAX_BYTES).contains(&input.size) {
        return Err(invalid("file_too_large", "a file has 1 byte to 100 MB"));
    }
    let name = input.name.trim();
    if name.is_empty() || name.chars().count() > 200 || name.chars().any(char::is_control) {
        return Err(invalid("invalid_filename", "the file needs a name"));
    }
    let mut files = r.files()?;
    let file = MoveFile::expected(Some(name.to_owned()), input.size);
    files.insert(kind.name.into(), file);
    save_files(tx, id, &files).await?;
    let options = SignedUrlOptions::new().with_signed_header(
        HeaderName::from_static("content-type"),
        HeaderValue::from_static(CONTENT_TYPE),
    );
    let key = stage::upload_key(tx.tenant_id(), id, kind.name);
    let url = storage
        .private_signer
        .signed_url_opts(Method::PUT, &key, media::UPLOAD_URL_TTL, &options)
        .await?;
    Ok(FileUpload {
        upload: UploadTarget {
            method: "PUT".into(),
            url: url.to_string(),
            headers: BTreeMap::from([("content-type".into(), CONTENT_TYPE.into())]),
            expires_at: Utc::now()
                + chrono::Duration::from_std(media::UPLOAD_URL_TTL).map_err(internal)?,
        },
    })
}

fn refused(n: &Note) -> Error {
    const KNOWN: [&str; 6] = [
        "file_is_spreadsheet",
        "file_is_web_page",
        "file_is_empty",
        "file_must_be_csv",
        "file_has_no_header",
        "file_too_large",
    ];
    let code = KNOWN.into_iter().find(|k| *k == n.code);
    invalid(
        code.unwrap_or("file_unreadable"),
        format!("{}: {}", n.code, n.at),
    )
}

async fn look(
    storage: &Storage,
    (tenant, id): (Uuid, Uuid),
    kind: &FileKind,
    file: &MoveFile,
    chosen: &Columns,
) -> Result<Result<MoveFile, Note>, Error> {
    let key = stage::file_key(tenant, id, kind.name);
    let size = storage.private.head(&key).await?.size;
    let file = MoveFile {
        size,
        ..file.clone()
    };
    let to = size.min(tabular::HEAD);
    let head = if to == 0 {
        Vec::new()
    } else {
        storage.private.get_range(&key, 0..to).await?.to_vec()
    };
    Ok(tabular::inspect(
        &head,
        &file,
        kind.columns,
        kind.xml,
        chosen,
    ))
}

pub async fn check(
    tx: &mut TenantTx,
    storage: &Storage,
    id: Uuid,
    kind: &str,
    input: &FileCheck,
) -> Result<Move, Error> {
    let r = changing(tx, id).await?;
    let kind = kind_of(&r, kind)?;
    let mut files = r.files()?;
    let file = files.get(kind.name).ok_or(Error::NotFound)?.clone();
    for (field, header) in &input.columns {
        let known = kind.columns.iter().any(|c| c.name == field);
        if !known || header.chars().count() > 300 {
            return Err(invalid(
                "invalid_columns",
                format!("{field:?} is not a field"),
            ));
        }
    }
    let tenant = tx.tenant_id();
    if !file.checked {
        let uploaded = stage::upload_key(tenant, id, kind.name);
        let size = match storage.private.head(&uploaded).await {
            Ok(meta) => meta.size,
            Err(object_store::Error::NotFound { .. }) => {
                return Err(conflict("upload_missing", "the file was not uploaded"));
            }
            Err(e) => return Err(e.into()),
        };
        if size > tabular::MAX_BYTES {
            return Err(invalid("file_too_large", "a file has at most 100 MB"));
        }
        stage::take_over(storage, (tenant, id), kind.name).await?;
    }
    let seen = look(storage, (tenant, id), kind, &file, &input.columns).await?;
    let seen = seen.map_err(|n| refused(&n))?;
    files.insert(kind.name.into(), seen);
    save_files(tx, id, &files).await?;
    get(tx, id).await
}

pub async fn remove_file(tx: &mut TenantTx, id: Uuid, kind: &str) -> Result<Move, Error> {
    let r = changing(tx, id).await?;
    let kind = kind_of(&r, kind)?;
    let mut files = r.files()?;
    files.remove(kind.name);
    save_files(tx, id, &files).await?;
    get(tx, id).await
}

fn aad(tenant: Uuid, id: Uuid) -> Vec<u8> {
    format!("shop_move:{tenant}:{id}").into_bytes()
}

fn opened(
    secrets: Option<&SecretBox>,
    tenant: Uuid,
    r: &Row,
) -> Result<BTreeMap<String, String>, Error> {
    let mut access = r.choices()?;
    if let (Some(sealed), Some(secrets)) = (&r.access, secrets) {
        let plain = secrets.open(sealed, &aad(tenant, r.id)).map_err(internal)?;
        let keys: BTreeMap<String, String> =
            serde_json::from_slice(&plain).map_err(|_| internal("stored access is unreadable"))?;
        access.extend(keys);
    }
    Ok(access)
}

/// Whether an earlier run wrote what a key of the old shop opened.
async fn brought_by_key(tx: &mut TenantTx, r: &Row) -> Result<bool, Error> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM shop_moves
                          WHERE source_id = $1 AND id <> $2 AND way = 'connection'
                            AND result <> '{}') AS "x!""#,
        r.source_id,
        r.id
    )
    .fetch_one(&mut **tx)
    .await?)
}

pub async fn set_access(
    tx: &mut TenantTx,
    secrets: &SecretBox,
    fetch: &SafeClient,
    actor: &str,
    id: Uuid,
    input: &Access,
) -> Result<Move, Error> {
    let r = changing(tx, id).await?;
    let tenant = tx.tenant_id();
    let (platform, files_way) = (r.platform()?, Way::parse(&r.way) == Way::Files);
    let mut access = opened(Some(secrets), tenant, &r)?;
    let mut files = r.files()?;
    for (name, value) in &input.values {
        let is_answer = files_way && source::answers(platform).contains(&name.as_str());
        let is_link = files_way && !is_answer;
        let known = if is_answer {
            matches!(value.trim(), "" | "yes")
        } else if files_way {
            source::files(platform).iter().any(|k| k.name == name)
        } else {
            let keys = [source::keys(platform), source::optional_keys(platform)];
            keys.iter().any(|k| k.contains(&name.as_str()))
        };
        let value = value.trim();
        if !known || value.len() > 2000 {
            return Err(invalid(
                "invalid_access",
                format!("{name:?} is not asked for"),
            ));
        }
        if is_link {
            files.remove(name);
        }
        if value.is_empty() {
            if name != "shop" || !brought_by_key(tx, &r).await? {
                access.remove(name);
            }
            continue;
        }
        if is_link {
            fetch
                .check_https(value)
                .map_err(|_| invalid("invalid_link", "the link must start with https://"))?;
            files.insert(name.clone(), MoveFile::expected(None, 0));
            access.insert(name.clone(), value.to_owned());
            continue;
        }
        let value = source::accept(platform, name, value).ok_or_else(|| match name.as_str() {
            "shop" => invalid("invalid_shop_name", "this does not name the old shop"),
            _ => invalid("invalid_access", format!("{name:?} cannot be this")),
        })?;
        if name == "shop" && access.get(name).is_some_and(|known| *known != value) {
            if brought_by_key(tx, &r).await? {
                return Err(conflict(
                    "other_shop",
                    "another shop was moved from this address",
                ));
            }
            access.remove("places");
        }
        access.insert(name.clone(), value);
    }
    let kept = source::choices(platform);
    let (choices, access): (BTreeMap<_, _>, BTreeMap<_, _>) = access
        .into_iter()
        .partition(|(name, _)| kept.contains(&name.as_str()));
    sqlx::query!(
        "UPDATE move_sources SET choices = $2 WHERE id = $1",
        r.source_id,
        to(&choices)?
    )
    .execute(&mut **tx)
    .await?;
    let plain = serde_json::to_vec(&access).map_err(internal)?;
    let names: Vec<String> = access.keys().cloned().collect();
    sqlx::query!(
        "UPDATE shop_moves SET access = $2, access_names = $3, files = $4, updated_at = now()
         WHERE id = $1",
        id,
        (!access.is_empty()).then(|| secrets.seal(&plain, &aad(tenant, id))),
        &names,
        to(&files)?
    )
    .execute(&mut **tx)
    .await?;
    record(
        tx,
        actor,
        "shop_move.access_changed",
        id,
        json!({ "names": names }),
    )
    .await?;
    get(tx, id).await
}

pub async fn keys(
    tx: &mut TenantTx,
    secrets: &SecretBox,
    id: Uuid,
) -> Result<(Platform, BTreeMap<String, String>), Error> {
    let r = row(tx, id).await?;
    let access = opened(Some(secrets), tx.tenant_id(), &r)?;
    if Way::parse(&r.way) != Way::Connection {
        return Err(conflict("nothing_to_read", "give the key first"));
    }
    can_be_read(&r)?;
    Ok((r.platform()?, access))
}

pub fn refusal(e: ReadError) -> Error {
    match e {
        ReadError::Credentials => invalid("key_refused", "the old shop refused the key"),
        ReadError::Blocked(what) => invalid("shop_blocks_us", what),
        ReadError::Stop(n) => invalid(source::reason(&n.code), n.at),
        ReadError::RetryAt(at) => conflict("shop_asks_to_wait", at.to_rfc3339()),
        ReadError::Other(e) => e,
        e => invalid("answer_unclear", e.to_string()),
    }
}

fn step_job(tenant: Uuid, id: Uuid, turn: i32, at: Option<DateTime<Utc>>) -> NewJob<'static> {
    let mut job = NewJob::new(JOB, json!({ "move_id": id, "turn": turn }));
    job.tenant_id = Some(tenant);
    job.queue = QUEUE;
    job.run_at = at;
    job.max_attempts = ATTEMPTS;
    let wait = at.map_or(0, |t| t.timestamp());
    job.idempotency_key = Some(format!("{JOB}:{id}:{turn}:{wait}"));
    job
}

async fn start(
    tx: &mut TenantTx,
    r: &Row,
    status: MoveStatus,
    position: &Position,
) -> Result<(), Error> {
    let turn = r.turn + 1;
    sqlx::query!(
        "UPDATE shop_moves SET status = $2, failed_step = NULL, error = NULL, error_detail = NULL,
                waiting_until = NULL, turn = $3, position = $4, updated_at = now()
         WHERE id = $1",
        r.id,
        status.as_str(),
        turn,
        to(position)?
    )
    .execute(&mut **tx)
    .await?;
    let job = step_job(tx.tenant_id(), r.id, turn, None);
    queue::enqueue(&mut **tx, &job).await?;
    Ok(())
}

fn can_be_read(r: &Row) -> Result<(), Error> {
    let files = r.files()?;
    if Way::parse(&r.way) == Way::Files {
        let given = |name: &String, f: &MoveFile| f.checked || r.access_names.contains(name);
        if !files.iter().any(|(name, f)| given(name, f)) {
            return Err(conflict("nothing_to_read", "give at least one file first"));
        }
        if let Some((name, _)) = files.iter().find(|(_, f)| !f.missing.is_empty()) {
            return Err(conflict(
                "columns_missing",
                format!("match the columns of {name}"),
            ));
        }
    } else if let given = r.given()?
        && source::keys(r.platform()?)
            .iter()
            .any(|k| !given.iter().any(|n| n == k))
    {
        return Err(conflict("nothing_to_read", "give the key first"));
    }
    Ok(())
}

pub async fn read(tx: &mut TenantTx, actor: &str, id: Uuid, input: &Parts) -> Result<Move, Error> {
    lock_tenant(tx).await?;
    let r = open_to_change(tx, id).await?;
    can_be_read(&r)?;
    stage::forget(tx, id, []).await?;
    sqlx::query!(
        "UPDATE shop_moves SET parts = $2, report = '{}', result = '{}', read_at = now()
         WHERE id = $1",
        id,
        to(&input.parts.clone().unwrap_or_default())?
    )
    .execute(&mut **tx)
    .await?;
    start(tx, &r, MoveStatus::Reading, &Position::default()).await?;
    record(tx, actor, "shop_move.read", id, json!({})).await?;
    get(tx, id).await
}

pub async fn write(tx: &mut TenantTx, actor: &str, id: Uuid) -> Result<Move, Error> {
    lock_tenant(tx).await?;
    let r = locked(tx, id).await?;
    if r.status() != MoveStatus::Ready {
        return Err(conflict("move_not_ready", "read the old shop first"));
    }
    let report: Report = of(r.report.clone())?;
    if let Some(p) = report.get(Part::Products)
        && p.created > 0
        && p.active == 0
        && p.note_count("currency_without_market") >= p.created
    {
        return Err(conflict(
            "no_price_fits",
            "no price is in a currency of this shop; add a market with it first",
        ));
    }
    start(tx, &r, MoveStatus::Writing, &Position::default()).await?;
    sqlx::query!(
        "UPDATE move_pictures p SET move_id = $1 FROM shop_moves m
         WHERE m.id = p.move_id AND m.source_id = $2
           AND (p.status <> 'done' OR EXISTS (SELECT 1 FROM assets a
                                              WHERE a.id = p.asset_id AND a.status = 'failed'))",
        id,
        r.source_id
    )
    .execute(&mut **tx)
    .await?;
    start_pictures(tx, id).await?;
    record(tx, actor, "shop_move.write", id, json!({})).await?;
    get(tx, id).await
}

pub async fn resume(tx: &mut TenantTx, actor: &str, id: Uuid) -> Result<Move, Error> {
    lock_tenant(tx).await?;
    let r = locked(tx, id).await?;
    let status = match (r.status(), r.failed_step.as_deref()) {
        (MoveStatus::Failed, Some("writing")) => MoveStatus::Writing,
        (MoveStatus::Failed, _) => {
            can_be_read(&r)?;
            MoveStatus::Reading
        }
        _ => return Err(conflict("move_not_failed", "the move did not stop")),
    };
    let position = of(r.position.clone())?;
    start(tx, &r, status, &position).await?;
    record(
        tx,
        actor,
        "shop_move.resumed",
        id,
        json!({ "step": r.failed_step }),
    )
    .await?;
    get(tx, id).await
}

async fn end(tx: &mut TenantTx, r: &Row, status: MoveStatus) -> Result<(), Error> {
    let kinds = source::files(r.platform()?).iter();
    stage::forget(tx, r.id, kinds.map(|k| k.name.to_owned())).await?;
    stage::sweep_later(tx, r.id).await?;
    sqlx::query!(
        "UPDATE shop_moves SET status = $2, failed_step = NULL, access = NULL, access_names = '{}',
                files = '{}', turn = turn + 1, waiting_until = NULL, finished_at = now(),
                updated_at = now()
         WHERE id = $1",
        r.id,
        status.as_str()
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn cancel(tx: &mut TenantTx, actor: &str, id: Uuid) -> Result<Move, Error> {
    let r = locked(tx, id).await?;
    if matches!(r.status(), MoveStatus::Done | MoveStatus::Cancelled) {
        return Err(conflict("move_ended", "the move has ended"));
    }
    end(tx, &r, MoveStatus::Cancelled).await?;
    record(tx, actor, "shop_move.cancelled", id, json!({})).await?;
    get(tx, id).await
}

fn pictures_job(
    tenant: Uuid,
    id: Uuid,
    (chain, n): (Uuid, u64),
    at: Option<DateTime<Utc>>,
) -> NewJob<'static> {
    let payload = json!({ "move_id": id, "chain": chain, "n": n });
    let mut job = NewJob::new(PICTURES_JOB, payload);
    job.tenant_id = Some(tenant);
    job.queue = QUEUE;
    job.run_at = at;
    job.max_attempts = PICTURE_ATTEMPTS;
    job.idempotency_key = Some(format!("{PICTURES_JOB}:{chain}:{n}"));
    job
}

async fn start_pictures(tx: &mut TenantTx, id: Uuid) -> Result<(), Error> {
    let job = pictures_job(tx.tenant_id(), id, (crate::id::new_id(), 0), None);
    queue::enqueue(&mut **tx, &job).await?;
    Ok(())
}

pub async fn retry_pictures(tx: &mut TenantTx, actor: &str, id: Uuid) -> Result<Move, Error> {
    let r = locked(tx, id).await?;
    sqlx::query!(
        "DELETE FROM import_mappings i USING move_pictures p, assets a
         WHERE p.move_id = $1 AND a.id = p.asset_id AND a.status = 'failed'
           AND i.source = $2 AND i.entity_type = 'asset' AND i.entity_id = a.id",
        r.id,
        super::ORIGIN
    )
    .execute(&mut **tx)
    .await?;
    let again = sqlx::query!(
        "UPDATE move_pictures p SET status = 'waiting', error = NULL
         WHERE move_id = $1
           AND (status = 'failed' OR EXISTS (SELECT 1 FROM assets a
                                             WHERE a.id = p.asset_id AND a.status = 'failed'))",
        r.id
    )
    .execute(&mut **tx)
    .await?
    .rows_affected();
    if again > 0 {
        start_pictures(tx, id).await?;
        record(
            tx,
            actor,
            "shop_move.pictures_retried",
            id,
            json!({ "pictures": again }),
        )
        .await?;
    }
    get(tx, id).await
}

#[derive(Clone)]
pub struct Worker {
    pub storage: Storage,
    pub fetch: SafeClient,
    pub secrets: Option<SecretBox>,
    /// [`super::shopify::ADMIN_URL`], or the stand-in's.
    pub shopify_url: String,
}

pub async fn fail(
    db: &PgPool,
    tenant: Uuid,
    (id, turn): (Uuid, i32),
    code: &str,
    detail: &str,
) -> Result<(), Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    sqlx::query!(
        "UPDATE shop_moves SET status = 'failed', failed_step = status, error = $3,
                error_detail = $4, waiting_until = NULL, updated_at = now()
         WHERE id = $1 AND turn = $2 AND status IN ('reading', 'writing')",
        id,
        turn,
        code,
        detail.chars().take(500).collect::<String>()
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn advance(
    tx: &mut TenantTx,
    (id, turn): (Uuid, i32),
    position: &Position,
    report: &Report,
    writing: bool,
    wait_until: Option<DateTime<Utc>>,
) -> Result<bool, Error> {
    let report = to(report)?;
    let saved = sqlx::query!(
        "UPDATE shop_moves SET turn = turn + 1, position = $3,
                report = CASE WHEN $5 THEN report ELSE $4 END,
                result = CASE WHEN $5 THEN $4 ELSE result END,
                waiting_until = $6, updated_at = now()
         WHERE id = $1 AND turn = $2 AND status IN ('reading', 'writing')",
        id,
        turn,
        to(position)?,
        report,
        writing,
        wait_until
    )
    .execute(&mut **tx)
    .await?
    .rows_affected()
        > 0;
    if saved {
        let job = step_job(tx.tenant_id(), id, turn + 1, wait_until);
        queue::enqueue(&mut **tx, &job).await?;
    }
    Ok(saved)
}

pub async fn step(
    db: &PgPool,
    worker: &Worker,
    tenant: Uuid,
    id: Uuid,
    turn: i32,
) -> Result<(), Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let r = match row(&mut tx, id).await {
        Ok(r) if r.turn == turn => r,
        Ok(_) | Err(Error::NotFound) => return Ok(()),
        Err(e) => return Err(e),
    };
    match r.status() {
        MoveStatus::Reading => {
            let writer = load(&mut tx, &r).await?;
            let defaults = defaults(&mut tx, &r).await?;
            tx.commit().await?;
            read_turn(db, worker, tenant, r, writer, defaults).await
        }
        MoveStatus::Writing => {
            let writer = load(&mut tx, &r).await?;
            tx.commit().await?;
            write_turn(db, worker, tenant, r, writer).await
        }
        _ => Ok(()),
    }
}

async fn load(tx: &mut TenantTx, r: &Row) -> Result<Writer, Error> {
    Writer::load(tx, (r.id, r.source_id, r.market_id), r.old()?).await
}

async fn defaults(tx: &mut TenantTx, r: &Row) -> Result<Defaults, Error> {
    let market = sqlx::query!(
        "SELECT default_locale, currency FROM markets WHERE id = $1",
        r.market_id
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(Defaults {
        locale: market.default_locale,
        currency: market.currency,
        now: r.read_at.unwrap_or(r.created_at),
    })
}

async fn fetch_link(
    db: &PgPool,
    worker: &Worker,
    tenant: Uuid,
    r: &Row,
    access: &BTreeMap<String, String>,
) -> Result<bool, Error> {
    let mut files = r.files()?;
    let next = files
        .iter()
        .find(|(_, f)| !f.checked)
        .map(|(n, _)| n.clone());
    let Some(name) = next else {
        return Ok(false);
    };
    let me = (r.id, r.turn);
    let kind = kind_of(r, &name)?;
    let Some(url) = access.get(&name) else {
        files.remove(&name);
        return save_link(db, tenant, r, &files).await.map(|()| true);
    };
    let got = match worker.fetch.get(url, LINK_LIMITS).await {
        Ok(got) => got.bytes,
        Err(e) => {
            let code = match e {
                FetchError::Status(401 | 403 | 404 | 410) => "link_refused",
                FetchError::TooLarge(_) => "file_too_large",
                _ => "link_no_answer",
            };
            fail(db, tenant, me, code, &name).await?;
            return Ok(true);
        }
    };
    let size = got.len() as u64;
    let key = stage::file_key(tenant, r.id, &name);
    worker
        .storage
        .private
        .put(&key, PutPayload::from(got))
        .await?;
    let file = MoveFile::expected(None, size);
    match look(
        &worker.storage,
        (tenant, r.id),
        kind,
        &file,
        &Columns::new(),
    )
    .await?
    {
        Err(n) => {
            fail(db, tenant, me, &n.code, &name).await?;
        }
        Ok(seen) => {
            let missing = !seen.missing.is_empty();
            files.insert(name.clone(), seen);
            if missing {
                let mut tx = tenant_tx(db, tenant).await?;
                if !reads(&mut tx, me).await? {
                    return Ok(true);
                }
                save_files(&mut tx, r.id, &files).await?;
                tx.commit().await?;
                fail(db, tenant, me, "columns_missing", &name).await?;
            } else {
                save_link(db, tenant, r, &files).await?;
            }
        }
    }
    Ok(true)
}

async fn save_link(
    db: &PgPool,
    tenant: Uuid,
    r: &Row,
    files: &BTreeMap<String, MoveFile>,
) -> Result<(), Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let (position, report) = (of(r.position.clone())?, of(r.report.clone())?);
    if advance(&mut tx, (r.id, r.turn), &position, &report, false, None).await? {
        save_files(&mut tx, r.id, files).await?;
        tx.commit().await?;
    }
    Ok(())
}

async fn read_turn(
    db: &PgPool,
    worker: &Worker,
    tenant: Uuid,
    r: Row,
    writer: Writer,
    defaults: Defaults,
) -> Result<(), Error> {
    let access = opened(worker.secrets.as_ref(), tenant, &r)?;
    if Way::parse(&r.way) == Way::Files && fetch_link(db, worker, tenant, &r, &access).await? {
        return Ok(());
    }
    let (id, turn) = (r.id, r.turn);
    let opening = Opening {
        storage: worker.storage.clone(),
        fetch: worker.fetch.clone(),
        shopify_url: worker.shopify_url.clone(),
        tenant,
        id,
        platform: r.platform()?,
        way: Way::parse(&r.way),
        files: r.files()?,
        access,
        shop: writer.old.clone(),
        defaults,
    };
    let source = match source::open(opening) {
        Ok(source) => source,
        Err(e) => return stop(db, tenant, (id, turn), &e).await,
    };
    let chosen: Vec<Part> = of(r.parts.clone())?;
    let parts: Vec<Part> = source
        .parts()
        .into_iter()
        .filter(|p| chosen.is_empty() || chosen.contains(p))
        .collect();
    let mut position: Position = of(r.position.clone())?;
    let mut report: Report = of(r.report.clone())?;
    let Some(part) = position.part.or(parts.first().copied()) else {
        return fail(db, tenant, (id, turn), "nothing_to_read", "").await;
    };
    let cursor = Cursor {
        part,
        after: position.after.take(),
    };
    let batch = match source.read(&cursor).await {
        Ok(batch) => batch,
        Err(ReadError::RetryAt(at)) => {
            let mut tx = tenant_tx(db, tenant).await?;
            sqlx::query!(
                "UPDATE shop_moves SET waiting_until = $3, updated_at = now()
                 WHERE id = $1 AND turn = $2",
                id,
                turn,
                at
            )
            .execute(&mut *tx)
            .await?;
            queue::enqueue(&mut *tx, &step_job(tenant, id, turn, Some(at))).await?;
            return Ok(tx.commit().await?);
        }
        Err(ReadError::Scope(right)) => {
            report.part(part).error = Some(tabular::note("right_missing", right));
            Default::default()
        }
        Err(ReadError::Invalid(note)) => {
            report.part(part).error = Some(note);
            Default::default()
        }
        Err(ReadError::Other(e)) => return Err(e),
        Err(e) => return stop(db, tenant, (id, turn), &e).await,
    };
    let key = if batch.records.is_empty() {
        None
    } else {
        let records = &batch.records;
        Some(stage::put(&worker.storage, (tenant, id), turn, records).await?)
    };
    let mut tx = tenant_tx(db, tenant).await?;
    if !reads(&mut tx, (id, turn)).await? {
        return Ok(());
    }
    let seen = report.part(part);
    seen.total = batch.total.or(seen.total);
    for n in &batch.skipped {
        seen.left_out += 1;
        seen.note(&n.code, &n.at);
    }
    writer.look(&mut tx, &batch.records, seen).await?;
    if let Some(key) = key {
        let records = batch.records.len();
        stage::add(&mut tx, id, position.chunk, part, &key, records).await?;
        position.chunk += 1;
    }
    let next = match batch.next {
        Some(after) => {
            position.after = Some(after);
            Some(part)
        }
        None => {
            seen.complete = seen.error.is_none();
            let whole = matches!(part, Part::Products | Part::Categories | Part::Pages);
            if seen.complete && whole && source.sees_all(part) {
                let gone = writer::gone(&mut tx, (id, r.source_id), part).await?;
                seen.notes("gone_there", gone, "");
            }
            parts.iter().copied().find(|p| *p > part)
        }
    };
    position.part = next;
    if next.is_none() {
        sqlx::query!(
            "UPDATE shop_moves SET status = 'ready', report = $2, turn = turn + 1,
                    waiting_until = NULL, updated_at = now()
             WHERE id = $1",
            id,
            to(&report)?
        )
        .execute(&mut *tx)
        .await?;
        return Ok(tx.commit().await?);
    }
    let wait = batch.wait_until;
    if advance(&mut tx, (id, turn), &position, &report, false, wait).await? {
        tx.commit().await?;
    }
    Ok(())
}

async fn stop(db: &PgPool, tenant: Uuid, me: (Uuid, i32), e: &ReadError) -> Result<(), Error> {
    let (code, detail) = match e {
        ReadError::Credentials => ("key_refused", String::new()),
        ReadError::Blocked(what) => ("shop_blocks_us", what.clone()),
        ReadError::Stop(n) => (n.code.as_str(), n.at.clone()),
        e => ("unexpected", e.to_string()),
    };
    fail(db, tenant, me, code, &detail).await
}

async fn reads(tx: &mut TenantTx, (id, turn): (Uuid, i32)) -> Result<bool, Error> {
    Ok(sqlx::query_scalar!(
        "SELECT id FROM shop_moves WHERE id = $1 AND turn = $2 AND status = 'reading' FOR UPDATE",
        id,
        turn
    )
    .fetch_optional(&mut **tx)
    .await?
    .is_some())
}

async fn holds(
    tx: &mut TenantTx,
    (id, turn): (Uuid, i32),
    position: &Value,
) -> Result<bool, Error> {
    Ok(sqlx::query_scalar!(
        r#"SELECT position = $3 AS "same!" FROM shop_moves
           WHERE id = $1 AND turn = $2 AND status = 'writing' FOR UPDATE"#,
        id,
        turn,
        position
    )
    .fetch_optional(&mut **tx)
    .await?
    .unwrap_or(false))
}

async fn write_turn(
    db: &PgPool,
    worker: &Worker,
    tenant: Uuid,
    r: Row,
    writer: Writer,
) -> Result<(), Error> {
    let started = Instant::now();
    let (id, turn) = (r.id, r.turn);
    let mut position: Position = of(r.position.clone())?;
    let mut result: Report = of(r.result.clone())?;
    let mut here = r.position.clone();
    while started.elapsed() < TURN {
        let mut tx = tenant_tx(db, tenant).await?;
        let chunk = stage::chunk(&mut tx, id, position.chunk).await?;
        tx.commit().await?;
        let Some(chunk) = chunk else {
            let mut tx = tenant_tx(db, tenant).await?;
            let now = locked(&mut tx, id).await?;
            if now.turn == turn && now.status() == MoveStatus::Writing {
                result.parts.iter_mut().for_each(|p| p.complete = true);
                sqlx::query!(
                    "UPDATE shop_moves SET result = $2 WHERE id = $1",
                    id,
                    to(&result)?
                )
                .execute(&mut *tx)
                .await?;
                end(&mut tx, &now, MoveStatus::Done).await?;
                record(&mut tx, "system", "shop_move.done", id, json!({})).await?;
                tx.commit().await?;
            }
            return Ok(());
        };
        let records = stage::records(&worker.storage, &chunk).await?;
        while position.index < records.len() && started.elapsed() < TURN {
            let record = &records[position.index];
            let mut tx = begin(db, tenant).await?;
            if !holds(&mut tx, (id, turn), &here).await? {
                return Ok(());
            }
            let written = writer.write(&mut tx, record).await;
            let mut after = result.clone();
            let part = after.part(chunk.part);
            part.read += 1;
            let outcome = match written {
                Ok(outcome) => outcome,
                Err(e @ (Error::Validation { .. } | Error::Conflict { .. } | Error::NotFound)) => {
                    tx.rollback().await?;
                    tx = begin(db, tenant).await?;
                    if !holds(&mut tx, (id, turn), &here).await? {
                        return Ok(());
                    }
                    let at = format!("{} ({})", writer::name(record), e.code());
                    writer::Outcome::left_out("refused_here", at)
                }
                Err(e) => return Err(e),
            };
            outcome.add_to(part);
            position.index += 1;
            let next = to(&position)?;
            sqlx::query!(
                "UPDATE shop_moves SET position = $2, result = $3, updated_at = now()
                 WHERE id = $1",
                id,
                next,
                to(&after)?
            )
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            (result, here) = (after, next);
        }
        if position.index >= records.len() {
            position.chunk = chunk.number + 1;
            position.index = 0;
        }
    }
    let mut tx = tenant_tx(db, tenant).await?;
    if advance(&mut tx, (id, turn), &position, &result, true, None).await? {
        tx.commit().await?;
    }
    Ok(())
}

pub async fn pictures_step(
    db: &PgPool,
    worker: &Worker,
    tenant: Uuid,
    id: Uuid,
    (chain, n): (Uuid, u64),
) -> Result<(), Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let writing = match row(&mut tx, id).await {
        Ok(r) => matches!(r.status(), MoveStatus::Writing | MoveStatus::Failed),
        Err(Error::NotFound) => return Ok(()),
        Err(e) => return Err(e),
    };
    tx.commit().await?;
    let left = pictures::turn(db, &worker.storage, &worker.fetch, tenant, id).await?;
    let wait = match left {
        pictures::Left::Now => 0,
        pictures::Left::Soon => 5,
        pictures::Left::Nothing if writing => 5,
        pictures::Left::Nothing => return Ok(()),
    };
    let at = (wait > 0).then(|| Utc::now() + chrono::Duration::seconds(wait));
    let mut tx = tenant_tx(db, tenant).await?;
    let job = pictures_job(tenant, id, (chain, n + 1), at);
    queue::enqueue(&mut *tx, &job).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn expire(db: &PgPool, tenant: Uuid) -> Result<u64, Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let old = sqlx::query_scalar!(
        "SELECT id FROM shop_moves WHERE status NOT IN ('done', 'cancelled')
           AND updated_at < now() - make_interval(days => $1)",
        KEEP_DAYS
    )
    .fetch_all(&mut *tx)
    .await?;
    for id in &old {
        cancel(&mut tx, crate::ops::ACTOR, *id).await?;
    }
    tx.commit().await?;
    Ok(old.len() as u64)
}

pub async fn make_way_for_erasure(tx: &mut TenantTx, actor: &str) -> Result<bool, Error> {
    let open = sqlx::query!(
        "SELECT id, status FROM shop_moves WHERE status NOT IN ('done', 'cancelled') FOR UPDATE"
    )
    .fetch_optional(&mut **tx)
    .await?;
    let Some(open) = open else {
        return Ok(true);
    };
    if matches!(open.status.as_str(), "reading" | "writing") {
        return Ok(false);
    }
    cancel(tx, actor, open.id).await?;
    Ok(true)
}
