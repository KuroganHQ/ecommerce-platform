mod catalog;
mod content;
mod people;
pub mod pictures;

use std::collections::{BTreeMap, HashMap, HashSet};

use platform::Error;
use platform::db::TenantTx;
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::decimal::Decimal;
use super::html::{OldShop, OldUrl};
use super::internal;
use super::reader::Part;
use super::record::{Data, Record};
use super::report::PartReport;
use crate::catalog::tax;
use crate::invoicing::prague;
use crate::redirects::{self, RedirectInput};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Done {
    Created,
    Adopted,
    Updated,
    #[default]
    Same,
    LeftOut,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub done: Done,
    pub active: bool,
    pub pictures: u32,
    pub notes: Vec<(&'static str, String)>,
}

impl Outcome {
    fn note(&mut self, code: &'static str, at: impl Into<String>) {
        self.notes.push((code, at.into()));
    }

    fn of(done: Done) -> Self {
        Self {
            done,
            ..Self::default()
        }
    }

    pub fn left_out(code: &'static str, at: impl Into<String>) -> Self {
        let mut out = Self::of(Done::LeftOut);
        out.note(code, at);
        out
    }

    pub fn add_to(self, part: &mut PartReport) {
        match self.done {
            Done::Created => part.created += 1,
            Done::Adopted => part.adopted += 1,
            Done::Updated => part.updated += 1,
            Done::Same => part.known += 1,
            Done::LeftOut => part.left_out += 1,
        }
        part.active += u32::from(self.active);
        part.pictures += self.pictures;
        for (code, at) in self.notes {
            part.note(code, &at);
        }
    }
}

struct PriceList {
    id: Uuid,
    currency: String,
}

pub struct Writer {
    pub old: OldShop,
    move_id: Uuid,
    source_id: Uuid,
    market_id: Uuid,
    actor: String,
    locale: String,
    lists: Vec<PriceList>,
    country: String,
    rates: BTreeMap<String, Decimal>,
    pays_vat: bool,
    erased_key: Vec<u8>,
    erased: HashSet<Vec<u8>>,
}

struct Mapped {
    entity: Option<Uuid>,
    wrote: Value,
}

fn digest(text: &str) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(text)))
}

fn key(tenant: Uuid, id: &str) -> String {
    if id.contains('@') {
        digest(&format!("{tenant}:{}", id.to_lowercase()))
    } else {
        id.chars().take(2000).collect()
    }
}

fn cut(text: &str, max: usize) -> String {
    text.trim().chars().take(max).collect::<String>()
}

fn cut_opt(text: Option<&String>, max: usize) -> Option<String> {
    text.map(|t| cut(t, max)).filter(|t| !t.is_empty())
}

pub fn part_of(data: &Data) -> Part {
    match data {
        Data::Category(_) => Part::Categories,
        Data::Product(_) => Part::Products,
        Data::Customer(_) => Part::Customers,
        Data::Marketing(_) => Part::Marketing,
        Data::Order(_) => Part::Orders,
        Data::Page(_) => Part::Pages,
        Data::Menu(_) => Part::Menus,
        Data::Coupon(_) => Part::Coupons,
        Data::Review(_) => Part::Reviews,
        Data::Redirect(_) => Part::Redirects,
    }
}

pub fn name(record: &Record) -> String {
    let title = |texts: &[super::record::Text]| {
        texts
            .iter()
            .find_map(|t| t.title.clone())
            .unwrap_or_else(|| record.id.clone())
    };
    match &record.data {
        Data::Category(c) => title(&c.texts),
        Data::Product(p) => title(&p.texts),
        Data::Page(p) => title(&p.texts),
        Data::Order(o) => o.number.clone(),
        Data::Coupon(c) => c.code.clone(),
        Data::Redirect(r) => r.from.clone(),
        Data::Customer(_) | Data::Marketing(_) | Data::Menu(_) | Data::Review(_) => String::new(),
    }
}

impl Writer {
    pub async fn load(
        tx: &mut TenantTx,
        (move_id, source_id, market_id): (Uuid, Uuid, Uuid),
        old: OldShop,
    ) -> Result<Self, Error> {
        let market = sqlx::query!(
            r#"SELECT default_locale, country_codes[1] AS "country!" FROM markets WHERE id = $1"#,
            market_id
        )
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(Error::NotFound)?;
        let lists = sqlx::query_as!(
            PriceList,
            r#"SELECT DISTINCT p.id AS "id!", p.currency AS "currency!"
               FROM markets m JOIN price_lists p ON p.id = m.price_list_id"#
        )
        .fetch_all(&mut **tx)
        .await?;
        let today = prague::date(chrono::Utc::now());
        let rates = tax::list(tx, Some(&market.country), today)
            .await?
            .into_iter()
            .filter_map(|r| Some((r.code, Decimal::parse(&r.rate)?)))
            .collect();
        let profile = crate::tax::get(tx).await?;
        let source = sqlx::query!(
            "SELECT erased_key, erased FROM move_sources WHERE id = $1",
            source_id
        )
        .fetch_one(&mut **tx)
        .await?;
        Ok(Self {
            old,
            move_id,
            source_id,
            market_id,
            actor: format!("move:{move_id}"),
            locale: market.default_locale,
            lists,
            country: market.country,
            rates,
            pays_vat: profile.is_none_or(|p| p.vat_payer),
            erased_key: source.erased_key,
            erased: source.erased.into_iter().collect(),
        })
    }

    fn is_erased(&self, email: &str) -> Result<bool, Error> {
        Ok(!self.erased.is_empty()
            && self
                .erased
                .contains(&super::erased_mark(&self.erased_key, email)?))
    }

    pub async fn write(&self, tx: &mut TenantTx, record: &Record) -> Result<Outcome, Error> {
        match &record.data {
            Data::Category(c) => self.category(tx, record, c).await,
            Data::Product(p) => self.product(tx, record, p).await,
            Data::Customer(c) => self.customer(tx, record, c).await,
            Data::Marketing(m) => self.marketing(tx, record, m).await,
            Data::Order(o) => self.order(tx, record, o).await,
            Data::Page(p) => self.page(tx, record, p).await,
            Data::Menu(m) => self.menu(tx, record, m).await,
            Data::Coupon(c) => self.coupon(tx, record, c).await,
            Data::Review(r) => self.review(tx, record, r).await,
            Data::Redirect(r) => self.redirect(tx, record, r).await,
        }
    }

    pub async fn look(
        &self,
        tx: &mut TenantTx,
        records: &[Record],
        part: &mut PartReport,
    ) -> Result<(), Error> {
        let Some(first) = records.first() else {
            return Ok(());
        };
        let kind = part_of(&first.data);
        let keys: Vec<String> = records.iter().map(|r| key(tx.tenant_id(), &r.id)).collect();
        let known: HashMap<String, Option<Uuid>> = sqlx::query!(
            "UPDATE move_mappings SET seen_in = $4, updated_at = now()
             WHERE source_id = $1 AND kind = $2 AND external_id = ANY($3)
             RETURNING external_id, entity_id",
            self.source_id,
            mapping_kind(kind),
            &keys,
            self.move_id
        )
        .fetch_all(&mut **tx)
        .await?
        .into_iter()
        .map(|r| (r.external_id, r.entity_id))
        .collect();
        for record in records {
            part.read += 1;
            part.example(&name(record));
            for n in &record.notes {
                part.note(&n.code, &n.at);
            }
        }
        if kind == Part::Products {
            return self.look_at_products(tx, records, part).await;
        }
        let here: Vec<Uuid> = known.values().flatten().copied().collect();
        let here = existing(tx, mapping_kind(kind), &here).await?;
        let mut fresh = Vec::new();
        for (record, key) in records.iter().zip(&keys) {
            match known.get(key).copied().flatten() {
                Some(id) if here.contains(&id) => part.known += 1,
                Some(_) => Outcome::left_out("deleted_here", name(record)).add_to(part),
                None => fresh.push(record),
            }
        }
        match kind {
            Part::Categories => self.look_at_categories(tx, &fresh, part).await,
            Part::Customers | Part::Marketing | Part::Orders => {
                self.look_at_people(tx, records, &fresh, part).await
            }
            _ => self.look_at_content(tx, &fresh, part).await,
        }
    }

    async fn mapped(
        &self,
        tx: &mut TenantTx,
        kind: &str,
        id: &str,
    ) -> Result<Option<Mapped>, Error> {
        let key = key(tx.tenant_id(), id);
        Ok(sqlx::query_as!(
            Mapped,
            "SELECT entity_id AS entity, wrote FROM move_mappings
             WHERE source_id = $1 AND kind = $2 AND external_id = $3",
            self.source_id,
            kind,
            key
        )
        .fetch_optional(&mut **tx)
        .await?)
    }

    async fn map(
        &self,
        tx: &mut TenantTx,
        kind: &str,
        id: &str,
        entity: Option<Uuid>,
        wrote: &Value,
    ) -> Result<(), Error> {
        let key = key(tx.tenant_id(), id);
        sqlx::query!(
            "INSERT INTO move_mappings (tenant_id, source_id, kind, external_id, entity_id, wrote,
                                        seen_in)
             VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (tenant_id, source_id, kind, external_id)
             DO UPDATE SET entity_id = $5, wrote = $6, seen_in = $7, updated_at = now()",
            tx.tenant_id(),
            self.source_id,
            kind,
            key,
            entity,
            wrote,
            self.move_id
        )
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    async fn target(&self, tx: &mut TenantTx, kind: &str, id: &str) -> Result<Option<Uuid>, Error> {
        match self.mapped(tx, kind, id).await? {
            Some(Mapped {
                entity: Some(id), ..
            }) if exists(tx, kind, id).await? => Ok(Some(id)),
            _ => Ok(None),
        }
    }

    async fn redirects(
        &self,
        tx: &mut TenantTx,
        old_urls: &[String],
        to_path: &str,
        out: &mut Outcome,
    ) -> Result<(), Error> {
        for url in old_urls {
            match self.old.old_url(url) {
                OldUrl::Foreign => out.note("address_foreign", url.as_str()),
                OldUrl::Query(at) => out.note("address_with_query", at),
                OldUrl::Path(path) => {
                    self.lead(tx, &path, to_path, out).await?;
                }
            }
        }
        Ok(())
    }

    async fn lead(
        &self,
        tx: &mut TenantTx,
        from: &str,
        to_path: &str,
        out: &mut Outcome,
    ) -> Result<bool, Error> {
        if from == "/" || from == to_path {
            return Ok(false);
        }
        let taken = sqlx::query_scalar!("SELECT to_path FROM redirects WHERE from_path = $1", from)
            .fetch_optional(&mut **tx)
            .await?;
        if let Some(there) = taken {
            if there != to_path {
                out.note("address_taken", from);
            }
            return Ok(false);
        }
        let input = RedirectInput {
            from_path: from.to_owned(),
            to_path: to_path.to_owned(),
            code: 301,
        };
        if input.validate().is_err() {
            out.note("address_reserved", from);
            return Ok(false);
        }
        redirects::create(tx, &self.actor, &input).await?;
        Ok(true)
    }

    async fn remember_picture(
        &self,
        tx: &mut TenantTx,
        (kind, entity): (&str, Uuid),
        picture: Wanted<'_>,
    ) -> Result<u32, Error> {
        let url = picture.url.trim();
        if url.is_empty() || url.len() > 2000 {
            return Ok(0);
        }
        let added = sqlx::query!(
            "INSERT INTO move_pictures (id, tenant_id, move_id, kind, entity_id, place, position,
                                        url, alt, locale, variant_id)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
             ON CONFLICT (tenant_id, kind, entity_id, place, url) DO NOTHING",
            crate::id::new_id(),
            tx.tenant_id(),
            self.move_id,
            kind,
            entity,
            picture.place,
            i32::try_from(picture.position).map_err(internal)?,
            url,
            picture.alt.map(|a| cut(a, 300)).filter(|a| !a.is_empty()),
            picture.locale,
            picture.variant
        )
        .execute(&mut **tx)
        .await?;
        Ok(u32::try_from(added.rows_affected()).unwrap_or(0))
    }
}

#[derive(Default)]
struct Wanted<'a> {
    place: &'a str,
    position: usize,
    url: &'a str,
    alt: Option<&'a str>,
    locale: Option<&'a str>,
    variant: Option<Uuid>,
}

pub fn mapping_kind(part: Part) -> &'static str {
    match part {
        Part::Categories => "category",
        Part::Products => "product",
        Part::Customers => "customer",
        Part::Marketing => "marketing",
        Part::Orders => "order",
        Part::Pages => "page",
        Part::Menus => "menu",
        Part::Coupons => "coupon",
        Part::Reviews => "review",
        Part::Redirects => "redirect",
    }
}

async fn exists(tx: &mut TenantTx, kind: &str, id: Uuid) -> Result<bool, Error> {
    Ok(!existing(tx, kind, &[id]).await?.is_empty())
}

async fn existing(tx: &mut TenantTx, kind: &str, ids: &[Uuid]) -> Result<HashSet<Uuid>, Error> {
    Ok(sqlx::query_scalar!(
        r#"SELECT u.id AS "id!" FROM unnest($2::uuid[]) AS u (id)
           WHERE CASE $1
               WHEN 'category' THEN EXISTS (SELECT 1 FROM categories x WHERE x.id = u.id)
               WHEN 'category_path' THEN EXISTS (SELECT 1 FROM categories x WHERE x.id = u.id)
               WHEN 'product' THEN EXISTS (SELECT 1 FROM products x WHERE x.id = u.id)
               WHEN 'variant' THEN EXISTS (SELECT 1 FROM variants x WHERE x.id = u.id)
               WHEN 'customer' THEN EXISTS (SELECT 1 FROM customers x WHERE x.id = u.id)
               WHEN 'marketing' THEN EXISTS (SELECT 1 FROM subscribers x WHERE x.id = u.id)
               WHEN 'order' THEN EXISTS (SELECT 1 FROM archived_orders x WHERE x.id = u.id)
               WHEN 'page' THEN EXISTS (SELECT 1 FROM pages x WHERE x.id = u.id)
               WHEN 'menu' THEN EXISTS (SELECT 1 FROM menus x WHERE x.id = u.id)
               WHEN 'coupon' THEN EXISTS (SELECT 1 FROM coupons x WHERE x.id = u.id)
               WHEN 'review' THEN EXISTS (SELECT 1 FROM reviews x WHERE x.id = u.id)
               WHEN 'redirect' THEN EXISTS (SELECT 1 FROM redirects x WHERE x.id = u.id)
               ELSE false END"#,
        kind,
        ids
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .collect())
}

pub async fn gone(
    tx: &mut TenantTx,
    (move_id, source_id): (Uuid, Uuid),
    part: Part,
) -> Result<u32, Error> {
    let n = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM move_mappings
           WHERE source_id = $1 AND kind = $2 AND entity_id IS NOT NULL
             AND seen_in IS DISTINCT FROM $3"#,
        source_id,
        mapping_kind(part),
        move_id
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(u32::try_from(n).unwrap_or(u32::MAX))
}

fn distinct<T: Clone + Eq + std::hash::Hash>(all: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut seen = HashSet::new();
    all.into_iter().filter(|x| seen.insert(x.clone())).collect()
}
