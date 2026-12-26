use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::ToSchema;
use uuid::Uuid;

use super::look::{self, Live};
use crate::home::{self, HomeText};
use crate::markets::invalid;

/// What the shop shows at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ShopVersion {
    /// The live theme revision.
    pub theme: Uuid,
    /// The saved look that is live; null while the theme's own values are.
    pub look: Option<Uuid>,
    /// The live home page; null before its first change.
    pub home: Option<Uuid>,
}

impl ShopVersion {
    pub(super) async fn of(tx: &mut TenantTx, live: &Live) -> Result<Self, Error> {
        Ok(Self {
            theme: live.revision(),
            look: live.version(),
            home: home::live_version(tx).await?,
        })
    }
}

/// Values of the look and texts of the home page, which need no theme build.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DirectChange {
    /// The shop it was made for; another one refuses it.
    pub made_for: ShopVersion,
    /// Only the values that change, in the groups `colors`, `fonts` and `radius`.
    #[schema(value_type = std::collections::HashMap<String, std::collections::HashMap<String, String>>)]
    pub tokens: Value,
    pub texts: Vec<HomeText>,
}

/// The versions one change made live.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PublishedChange {
    /// The theme revision that was live.
    pub theme: Uuid,
    /// Null when the look stayed as it was.
    pub look: Option<Uuid>,
    /// Null when the home page stayed as it was.
    pub home: Option<Uuid>,
}

pub(super) fn shop_changed() -> Error {
    Error::Conflict {
        code: "shop_changed",
        detail: "the theme, the look or the home page changed in the meantime".into(),
    }
}

async fn locked(tx: &mut TenantTx) -> Result<(Live, ShopVersion), Error> {
    home::lock(tx).await?;
    let live = look::locked(tx).await?;
    let now = ShopVersion::of(tx, &live).await?;
    Ok((live, now))
}

pub async fn publish(
    tx: &mut TenantTx,
    actor: &str,
    change: &DirectChange,
) -> Result<PublishedChange, Error> {
    let (live, now) = locked(tx).await?;
    if now != change.made_for {
        return Err(shop_changed());
    }
    let tokens = live.changed(&change.tokens)?;
    if tokens == json!({}) && change.texts.is_empty() {
        return Err(invalid("nothing_to_publish", "the change is empty"));
    }
    let look = if tokens == json!({}) {
        None
    } else {
        Some(look::publish_changed(tx, actor, &tokens).await?)
    };
    let home = if change.texts.is_empty() {
        None
    } else {
        Some(home::publish_texts(tx, actor, &change.texts).await?)
    };
    Ok(PublishedChange {
        theme: now.theme,
        look,
        home,
    })
}

pub async fn undo(tx: &mut TenantTx, actor: &str, made: &PublishedChange) -> Result<(), Error> {
    let (_, now) = locked(tx).await?;
    let stands = |made: Option<Uuid>, now| made.is_none() || made == now;
    if made.theme != now.theme || !stands(made.look, now.look) || !stands(made.home, now.home) {
        return Err(shop_changed());
    }
    if made.look.is_some() {
        look::step_back(tx, actor, now.theme).await?;
    }
    if made.home.is_some() {
        home::step_back(tx, actor).await?;
    }
    Ok(())
}
