use std::time::Duration;

use platform::Error;

use super::provider::Start;
use super::{AttemptStatus, attempt, not_pending};
use crate::orders;

const LOOK_AGAIN: Duration = Duration::from_millis(250);
const LOOKS: usize = 100;

pub(crate) struct Made {
    pub reference: String,
    pub link: String,
}

pub(crate) enum Turn {
    /// This start asks the provider, with this number.
    Mine(i32),
    Link(String),
}

enum Claim {
    Turn(Turn),
    Taken,
}

/// Of starts at the same moment one asks the provider, the others wait for its link. A start
/// without an answer is made again under the next number.
pub(crate) async fn turn(db: &sqlx::PgPool, start: &Start) -> Result<Turn, Error> {
    for _ in 0..LOOKS {
        match claim(db, start).await? {
            Claim::Turn(turn) => return Ok(turn),
            Claim::Taken => tokio::time::sleep(LOOK_AGAIN).await,
        }
    }
    Err(Error::Unavailable("another start is under way".into()))
}

/// The link, or `None` when another start took this turn over.
pub(crate) async fn store(
    db: &sqlx::PgPool,
    start: &Start,
    number: i32,
    made: Result<Made, Error>,
) -> Result<Option<String>, Error> {
    let mut tx = platform::db::tenant_tx(db, start.tenant_id).await?;
    orders::lock(&mut tx, start.order_id).await?;
    let (reference, link) = match &made {
        Ok(made) => (Some(&made.reference), Some(&made.link)),
        Err(_) => (None, None),
    };
    let stored = sqlx::query!(
        "UPDATE payment_attempts SET provider_ref = $3, payment_link = $4, start_at = NULL,
             updated_at = now()
         WHERE id = $1 AND start_no = $2 AND status = 'pending'",
        start.attempt_id,
        number,
        reference,
        link
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let made = made?;
    Ok((stored.rows_affected() == 1).then_some(made.link))
}

async fn claim(db: &sqlx::PgPool, start: &Start) -> Result<Claim, Error> {
    let mut tx = platform::db::tenant_tx(db, start.tenant_id).await?;
    orders::lock(&mut tx, start.order_id).await?;
    if attempt(&mut tx, start.attempt_id).await?.status != AttemptStatus::Pending {
        return Err(not_pending());
    }
    let link = sqlx::query_scalar!(
        "SELECT payment_link FROM payment_attempts WHERE id = $1",
        start.attempt_id
    )
    .fetch_one(&mut *tx)
    .await?;
    if let Some(link) = link {
        return Ok(Claim::Turn(Turn::Link(link)));
    }
    let number = sqlx::query_scalar!(
        "UPDATE payment_attempts SET start_no = start_no + 1, start_at = now()
         WHERE id = $1 AND (start_at IS NULL OR start_at < now() - interval '1 minute')
         RETURNING start_no",
        start.attempt_id
    )
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(number.map_or(Claim::Taken, |n| Claim::Turn(Turn::Mine(n))))
}
