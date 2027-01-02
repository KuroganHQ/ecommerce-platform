use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use platform::http::SafeClient;
use platform::storage::Storage;
use sqlx::PgPool;
use tokio::task::JoinSet;
use uuid::Uuid;

use crate::catalog::categories::{self, CategoryUpdate};
use crate::catalog::products::{self, ProductMedia};
use crate::content::{self, Block, PageInput};
use crate::media::{self, AssetVariant, FromUrl};
use crate::moving::{ORIGIN, begin, internal};

const AT_ONCE: usize = 6;
const TURN: Duration = Duration::from_secs(20);
const IN_PREPARATION: i64 = 20;
const MAX_GALLERY: usize = 100;

#[derive(Debug, PartialEq, Eq)]
pub enum Left {
    Nothing,
    Soon,
    Now,
}

struct Waiting {
    id: Uuid,
    place: String,
    url: String,
    alt: Option<String>,
    locale: Option<String>,
    variant_id: Option<Uuid>,
    asset_id: Option<Uuid>,
}

pub async fn turn(
    db: &PgPool,
    storage: &Storage,
    fetch: &SafeClient,
    tenant: Uuid,
    move_id: Uuid,
) -> Result<Left, Error> {
    let mut alone = tenant_tx(db, tenant).await?;
    let mine = sqlx::query_scalar!(
        r#"SELECT pg_try_advisory_xact_lock(
                      hashtextextended('move.pictures:' || $1::uuid::text, 0)) AS "mine!""#,
        tenant
    )
    .fetch_one(&mut *alone)
    .await?;
    if !mine {
        return Ok(Left::Soon);
    }
    let started = Instant::now();
    while started.elapsed() < TURN {
        let mut tx = tenant_tx(db, tenant).await?;
        if in_preparation(&mut tx, move_id).await? >= IN_PREPARATION {
            break;
        }
        let next = sqlx::query!(
            "SELECT kind, entity_id FROM move_pictures
             WHERE move_id = $1 AND status = 'waiting' ORDER BY id LIMIT 1",
            move_id
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some(next) = next else {
            break;
        };
        let waiting = sqlx::query_as!(
            Waiting,
            "SELECT id, place, url, alt, locale, variant_id, asset_id FROM move_pictures
             WHERE move_id = $1 AND kind = $2 AND entity_id = $3 AND status = 'waiting'
             ORDER BY place, position LIMIT 100",
            move_id,
            next.kind,
            next.entity_id
        )
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        let me = (tenant, move_id);
        let mut got = copy(db, storage, fetch, me, &waiting).await?;
        let entity = (next.kind.as_str(), next.entity_id);
        match place(db, me, entity, &waiting, &got).await {
            Err(e @ (Error::Validation { .. } | Error::Conflict { .. } | Error::NotFound)) => {
                got.values_mut().for_each(|g| *g = Err(e.code().into()));
                place(db, me, entity, &waiting, &got).await?;
            }
            placed => placed?,
        }
    }
    finish_texts(db, tenant, move_id).await?;
    let mut tx = tenant_tx(db, tenant).await?;
    let full = in_preparation(&mut tx, move_id).await? >= IN_PREPARATION;
    let left = sqlx::query!(
        r#"SELECT count(*) FILTER (WHERE status = 'waiting') AS "waiting!",
                  count(*) FILTER (WHERE status = 'processing') AS "processing!"
           FROM move_pictures WHERE move_id = $1"#,
        move_id
    )
    .fetch_one(&mut *tx)
    .await?;
    alone.rollback().await?;
    Ok(match (left.waiting, left.processing) {
        (0, 0) => Left::Nothing,
        (0, _) => Left::Soon,
        _ if full => Left::Soon,
        _ => Left::Now,
    })
}

async fn in_preparation(tx: &mut TenantTx, move_id: Uuid) -> Result<i64, Error> {
    Ok(sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM move_pictures p JOIN assets a ON a.id = p.asset_id
           WHERE p.move_id = $1 AND a.status = 'processing'"#,
        move_id
    )
    .fetch_one(&mut **tx)
    .await?)
}

type Copied = BTreeMap<String, Result<Uuid, String>>;

async fn copy(
    db: &PgPool,
    storage: &Storage,
    fetch: &SafeClient,
    (tenant, move_id): (Uuid, Uuid),
    waiting: &[Waiting],
) -> Result<Copied, Error> {
    let mut urls: Vec<String> = waiting.iter().map(|w| w.url.clone()).collect();
    urls.sort();
    urls.dedup();
    let mut urls = urls.into_iter();
    let mut running = JoinSet::new();
    let mut got = Copied::new();
    loop {
        while running.len() < AT_ONCE
            && let Some(url) = urls.next()
        {
            let (db, storage, fetch) = (db.clone(), storage.clone(), fetch.clone());
            running.spawn(async move {
                let actor = format!("move:{move_id}");
                let copied =
                    media::from_url(&db, &storage, &fetch, (tenant, &actor), ORIGIN, &url).await;
                (url, copied)
            });
        }
        let Some(done) = running.join_next().await else {
            return Ok(got);
        };
        let (url, copied) = done.map_err(internal)?;
        let copied = match copied? {
            FromUrl::Known(id) | FromUrl::Downloaded(id) => Ok(id),
            FromUrl::Refused(why) => Err(why),
        };
        got.insert(url, copied);
    }
}

async fn place(
    db: &PgPool,
    (tenant, move_id): (Uuid, Uuid),
    (kind, entity): (&str, Uuid),
    waiting: &[Waiting],
    got: &Copied,
) -> Result<(), Error> {
    let mut tx = begin(db, tenant).await?;
    lock(&mut tx, kind, entity).await?;
    let actor = format!("move:{move_id}");
    let copied = |w: &Waiting| got.get(&w.url).and_then(|r| r.as_ref().ok()).copied();
    let gallery: Vec<(&Waiting, Uuid)> = waiting
        .iter()
        .filter(|w| w.place == "gallery")
        .filter_map(|w| Some((w, copied(w)?)))
        .collect();
    let cover = waiting.iter().find(|w| w.place == "cover");
    let cover = cover.and_then(|w| Some((copied(w)?, w.asset_id)));
    if kind == "product"
        && !gallery.is_empty()
        && let Some(product) = found(products::get(&mut tx, entity).await)?
    {
        let mut input = products::product_input(&product);
        for (w, asset) in gallery {
            let there = input.media.iter().any(|m| m.asset_id == asset);
            if there || input.media.len() >= MAX_GALLERY {
                continue;
            }
            let before = input
                .media
                .iter_mut()
                .find(|m| Some(m.asset_id) == w.asset_id);
            if let Some(before) = before {
                before.asset_id = asset;
                continue;
            }
            let variant = product.variants.iter().find(|v| Some(v.id) == w.variant_id);
            input.media.push(ProductMedia {
                asset_id: asset,
                variant_sku: variant.map(|v| v.sku.clone()),
                alt_i18n: w.locale.clone().zip(w.alt.clone()).into_iter().collect(),
            });
        }
        products::replace(&mut tx, &actor, entity, &input).await?;
    }
    if let Some((asset, before)) = cover {
        cover_of(&mut tx, &actor, (kind, entity), asset, before).await?;
    }
    for w in waiting {
        let (status, asset, error) = match got.get(&w.url) {
            Some(Ok(id)) if w.place == "text" => ("processing", Some(*id), None),
            Some(Ok(id)) => ("done", Some(*id), None),
            Some(Err(why)) => ("failed", w.asset_id, Some(super::cut(why, 300))),
            None => continue,
        };
        sqlx::query!(
            "UPDATE move_pictures SET status = $2, asset_id = $3, error = $4 WHERE id = $1",
            w.id,
            status,
            asset,
            error
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn lock(tx: &mut TenantTx, kind: &str, entity: Uuid) -> Result<(), Error> {
    match kind {
        "product" => {
            sqlx::query_scalar!("SELECT id FROM products WHERE id = $1 FOR UPDATE", entity)
                .fetch_optional(&mut **tx)
                .await?
        }
        "category" => {
            sqlx::query_scalar!("SELECT id FROM categories WHERE id = $1 FOR UPDATE", entity)
                .fetch_optional(&mut **tx)
                .await?
        }
        _ => {
            sqlx::query_scalar!("SELECT id FROM pages WHERE id = $1 FOR UPDATE", entity)
                .fetch_optional(&mut **tx)
                .await?
        }
    };
    Ok(())
}

fn found<T>(got: Result<T, Error>) -> Result<Option<T>, Error> {
    match got {
        Ok(v) => Ok(Some(v)),
        Err(Error::NotFound) => Ok(None),
        Err(e) => Err(e),
    }
}

fn page_input(page: &content::Page) -> PageInput {
    PageInput {
        kind: page.kind,
        legal_type: page.legal_type,
        status: page.status,
        published_at: page.published_at,
        image_asset_id: page.image_asset_id,
        translations: page.translations.clone(),
        still_covers_experiments: false,
    }
}

async fn cover_of(
    tx: &mut TenantTx,
    actor: &str,
    (kind, entity): (&str, Uuid),
    asset: Uuid,
    before: Option<Uuid>,
) -> Result<(), Error> {
    let free = |now: Option<Uuid>| now.is_none() || now == before;
    if kind == "category" {
        if let Some(c) = found(categories::get(tx, entity).await)?
            && free(c.image_asset_id)
        {
            let input = CategoryUpdate {
                image_asset_id: Some(asset),
                size_guide_id: c.size_guide_id,
                translations: c.translations,
            };
            categories::update(tx, actor, entity, &input).await?;
        }
    } else if kind == "page"
        && let Some(page) = found(content::get(tx, entity).await)?
        && free(page.image_asset_id)
    {
        let input = PageInput {
            image_asset_id: Some(asset),
            ..page_input(&page)
        };
        content::update(tx, actor, entity, &input).await?;
    }
    Ok(())
}

fn address(variants: &[AssetVariant]) -> Option<String> {
    let wide = |v: &&AssetVariant| (v.width <= 1600, v.width.min(1600), v.format == "webp");
    let known = variants
        .iter()
        .filter(|v| matches!(v.format.as_str(), "webp" | "jpeg" | "png"));
    known.max_by_key(wide).map(|v| format!("/{}", v.key))
}

type Swap = (Uuid, String, Option<String>);

async fn finish_texts(db: &PgPool, tenant: Uuid, move_id: Uuid) -> Result<(), Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let ready = sqlx::query!(
        r#"SELECT p.id, p.kind, p.entity_id, p.url, a.status AS "status?", a.variants AS "variants?"
           FROM move_pictures p LEFT JOIN assets a ON a.id = p.asset_id
           WHERE p.move_id = $1 AND p.status = 'processing'
             AND (a.id IS NULL OR a.status IN ('ready', 'failed'))
           ORDER BY p.kind, p.entity_id LIMIT 500"#,
        move_id
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    let mut texts: BTreeMap<(String, Uuid), Vec<Swap>> = BTreeMap::new();
    for r in ready {
        let variants: Vec<AssetVariant> = r
            .variants
            .filter(|_| r.status.as_deref() == Some("ready"))
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        texts
            .entry((r.kind, r.entity_id))
            .or_default()
            .push((r.id, r.url, address(&variants)));
    }
    let actor = format!("move:{move_id}");
    for ((kind, entity), pictures) in texts {
        let mut tx = begin(db, tenant).await?;
        lock(&mut tx, &kind, entity).await?;
        let swap = |html: &str| {
            pictures.iter().fold(html.to_owned(), |html, (_, url, to)| {
                let old = url.replace('&', "&amp;");
                match to {
                    Some(to) => html.replace(&format!("\"{old}\""), &format!("\"{to}\"")),
                    None => html,
                }
            })
        };
        match kind.as_str() {
            "product" => {
                if let Some(p) = found(products::get(&mut tx, entity).await)? {
                    let mut input = products::product_input(&p);
                    for t in &mut input.translations {
                        t.description_html = swap(&t.description_html);
                    }
                    products::replace(&mut tx, &actor, entity, &input).await?;
                }
            }
            "category" => {
                if let Some(mut c) = found(categories::get(&mut tx, entity).await)? {
                    for t in &mut c.translations {
                        t.description_html = swap(&t.description_html);
                    }
                    let input = CategoryUpdate {
                        image_asset_id: c.image_asset_id,
                        size_guide_id: c.size_guide_id,
                        translations: c.translations,
                    };
                    categories::update(&mut tx, &actor, entity, &input).await?;
                }
            }
            _ => {
                if let Some(page) = found(content::get(&mut tx, entity).await)? {
                    let mut input = page_input(&page);
                    for block in input.translations.iter_mut().flat_map(|t| &mut t.blocks) {
                        if let Block::RichText { html } = block {
                            *html = swap(html);
                        }
                    }
                    content::update(&mut tx, &actor, entity, &input).await?;
                }
            }
        }
        for (id, _, to) in &pictures {
            let (status, error) = match to {
                Some(_) => ("done", None),
                None => ("failed", Some("the picture could not be read")),
            };
            sqlx::query!(
                "UPDATE move_pictures SET status = $2, error = $3 WHERE id = $1",
                id,
                status,
                error
            )
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
    }
    Ok(())
}
