//! Signing in with Google (docs/decisions/google-sign-in.md). An attempt belongs to one shop, one
//! account origin and one browser, and is used once. Google's account id (`sub`) opens the
//! customer it was connected to; its address opens nothing. The first time, the usual e-mail link
//! goes to that address, and opening it in the same browser connects the two.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use platform::Error;
use platform::db::TenantTx;
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{Session, create_session, safe_redirect, send_link, too_many};
use crate::staff::normalize_email;
use crate::storefront::Context;
use crate::{audit, capability};

pub const RETURN_PATH: &str = "/google/return";
const ATTEMPT_MINUTES: i32 = 10;
const CODE_SECONDS: f64 = 60.0;
/// As long as the cookie at the edge: an attempt, its code and its e-mail link end before.
const BROWSER_MINUTES: i32 = 30;
const STARTS_PER_IP: i64 = 20;

/// The merchant's switch; on unless switched off.
pub async fn enabled(tx: &mut TenantTx) -> Result<bool, Error> {
    Ok(sqlx::query_scalar!(
        r#"SELECT settings -> 'google_sign_in' IS DISTINCT FROM 'false'::jsonb AS "enabled!"
           FROM platform.tenants WHERE id = $1"#,
        tx.tenant_id()
    )
    .fetch_one(&mut **tx)
    .await?)
}

pub async fn set_enabled(tx: &mut TenantTx, actor: &str, enabled: bool) -> Result<(), Error> {
    sqlx::query!(
        "UPDATE platform.tenants
         SET settings = settings || jsonb_build_object('google_sign_in', $2::boolean)
         WHERE id = $1",
        tx.tenant_id(),
        enabled
    )
    .execute(&mut **tx)
    .await?;
    audit::record(
        tx,
        actor,
        "google_sign_in.updated",
        "google_sign_in",
        None,
        &json!({ "enabled": enabled }),
    )
    .await?;
    Ok(())
}

pub struct Started {
    pub state: String,
    pub nonce: String,
    pub code_challenge: String,
    pub browser: String,
}

/// `404` when the merchant switched it off, `429` when the IP started too often. `browser` is the
/// token of an earlier attempt: a browser keeps it, so that its open attempts and e-mail links
/// stay good. One this account origin did not give out lately is replaced.
pub async fn start(
    tx: &mut TenantTx,
    ctx: &Context,
    redirect: Option<&str>,
    browser: Option<&str>,
    ip_hash: Option<&[u8]>,
) -> Result<Started, Error> {
    if !enabled(tx).await? {
        return Err(Error::NotFound);
    }
    if let Some(ip) = ip_hash {
        count_start(tx, ip).await?;
    }
    let state = capability::mint();
    let browser = match browser {
        Some(token) if gave_out(tx, ctx, token).await? => token.to_owned(),
        _ => capability::mint().token,
    };
    let [nonce, code_verifier] = [capability::mint().token, capability::mint().token];
    sqlx::query!(
        "INSERT INTO customer_google_attempts
             (tenant_id, state_hash, browser_hash, market_id, account_origin, redirect, nonce,
              code_verifier, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, now() + make_interval(mins => $9))",
        tx.tenant_id(),
        state.hash,
        capability::hash(&browser),
        ctx.market.id,
        ctx.account_base,
        safe_redirect(redirect),
        nonce,
        code_verifier,
        ATTEMPT_MINUTES
    )
    .execute(&mut **tx)
    .await?;
    Ok(Started {
        state: format!("{}{}", tx.tenant_id().simple(), state.token),
        nonce,
        code_challenge: URL_SAFE_NO_PAD.encode(Sha256::digest(code_verifier.as_bytes())),
        browser,
    })
}

async fn gave_out(tx: &mut TenantTx, ctx: &Context, browser: &str) -> Result<bool, Error> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM customer_google_attempts
                          WHERE browser_hash = $1 AND account_origin = $2
                            AND created_at > now() - make_interval(mins => $3)) AS "known!""#,
        capability::hash(browser),
        ctx.account_base,
        BROWSER_MINUTES
    )
    .fetch_one(&mut **tx)
    .await?)
}

async fn count_start(tx: &mut TenantTx, ip: &[u8]) -> Result<(), Error> {
    sqlx::query!(
        "SELECT pg_advisory_xact_lock(hashtextextended('google_start:' || $1::text || ':' || encode($2, 'hex'), 0))",
        tx.tenant_id().to_string(),
        ip
    )
    .execute(&mut **tx)
    .await?;
    let recent = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM customer_auth_attempts
           WHERE kind = 'google_start' AND ip_hash = $1 AND at > now() - interval '15 minutes'"#,
        ip
    )
    .fetch_one(&mut **tx)
    .await?;
    if recent >= STARTS_PER_IP {
        return Err(too_many());
    }
    sqlx::query!(
        "INSERT INTO customer_auth_attempts (tenant_id, kind, email, ip_hash)
         VALUES ($1, 'google_start', '', $2)",
        tx.tenant_id(),
        ip
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub struct State {
    pub tenant_id: Uuid,
    hash: Vec<u8>,
}

impl State {
    pub fn parse(state: &str) -> Option<Self> {
        let (tenant, token) = state.split_at_checked(32)?;
        capability::well_formed(token).then_some(())?;
        Some(Self {
            tenant_id: Uuid::try_parse(tenant).ok()?,
            hash: capability::hash(token),
        })
    }
}

pub struct Returned {
    /// Where the browser goes on, on the origin the attempt was started from.
    pub back: String,
    /// `None` for a state that was used or ran out.
    pub open: Option<OpenAttempt>,
}

pub struct OpenAttempt {
    pub nonce: String,
    pub code_verifier: String,
}

/// Uses up the state. `None` for one this platform did not give out.
pub async fn returned(tx: &mut TenantTx, state: &State) -> Result<Option<Returned>, Error> {
    let open = sqlx::query!(
        "UPDATE customer_google_attempts SET returned_at = now()
         WHERE state_hash = $1 AND returned_at IS NULL AND expires_at > now()
         RETURNING nonce, code_verifier",
        state.hash
    )
    .fetch_optional(&mut **tx)
    .await?;
    let origin = sqlx::query_scalar!(
        "SELECT account_origin FROM customer_google_attempts WHERE state_hash = $1",
        state.hash
    )
    .fetch_optional(&mut **tx)
    .await?;
    Ok(origin.map(|origin| Returned {
        back: format!("{origin}{RETURN_PATH}"),
        open: open.map(|a| OpenAttempt {
            nonce: a.nonce,
            code_verifier: a.code_verifier,
        }),
    }))
}

pub struct Person {
    pub issuer: String,
    pub subject: String,
    /// Only an address Google calls verified.
    pub email: Option<String>,
}

/// Keeps the answer for the browser that asked; the code it needs works once, for a minute.
/// Without a `person` it only says which attempt failed.
pub async fn answered(
    tx: &mut TenantTx,
    state: &State,
    person: Option<&Person>,
) -> Result<String, Error> {
    let code = capability::mint();
    let email = person
        .and_then(|p| p.email.as_deref())
        .and_then(|e| normalize_email(e).ok());
    sqlx::query!(
        "UPDATE customer_google_attempts
         SET code_hash = $2, code_expires_at = now() + make_interval(secs => $3), issuer = $4,
             subject = $5, email = $6
         WHERE state_hash = $1",
        state.hash,
        code.hash,
        CODE_SECONDS,
        person.map(|p| p.issuer.as_str()),
        person.map(|p| p.subject.as_str()),
        email
    )
    .execute(&mut **tx)
    .await?;
    Ok(code.token)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    SignedIn,
    /// Nobody is connected yet: the e-mail link was sent.
    Confirm,
    Failed,
    /// The address or the IP asked for too many links.
    TooMany,
}

pub enum Finished {
    SignedIn {
        session_token: String,
        redirect: String,
    },
    NotYet {
        outcome: Outcome,
        redirect: String,
    },
}

pub(super) struct Connects {
    pub issuer: String,
    pub subject: String,
    pub browser_hash: Vec<u8>,
}

/// The browser is back on the account origin. Without a valid `code` it only learns where it
/// was going.
pub async fn finish(
    tx: &mut TenantTx,
    ctx: &Context,
    browser: Option<&str>,
    code: Option<&str>,
    ip_hash: Option<&[u8]>,
) -> Result<Finished, Error> {
    let [browser_hash, code_hash] = [browser, code].map(|token| token.map(capability::hash));
    let redirect = sqlx::query_scalar!(
        "SELECT redirect FROM customer_google_attempts
         WHERE browser_hash = $1 AND market_id = $2 AND account_origin = $3
         ORDER BY coalesce(code_hash = $4, false) DESC, created_at DESC LIMIT 1",
        browser_hash,
        ctx.market.id,
        ctx.account_base,
        code_hash
    )
    .fetch_optional(&mut **tx)
    .await?;
    let not_yet = |outcome| Finished::NotYet {
        outcome,
        redirect: safe_redirect(redirect.as_deref()),
    };
    let (Some(redirect), Some(browser_hash), Some(code_hash)) =
        (&redirect, browser_hash, code_hash)
    else {
        return Ok(not_yet(Outcome::Failed));
    };
    let answer = sqlx::query!(
        r#"UPDATE customer_google_attempts a
           SET code_hash = NULL, issuer = NULL, subject = NULL, email = NULL
           FROM (SELECT state_hash, issuer, subject, email FROM customer_google_attempts
                 WHERE browser_hash = $1 AND code_hash = $2 AND code_expires_at > now()
                   AND market_id = $3 AND account_origin = $4 FOR UPDATE) was
           WHERE a.state_hash = was.state_hash
           RETURNING was.issuer AS "issuer?", was.subject AS "subject?", was.email AS "email?""#,
        browser_hash,
        code_hash,
        ctx.market.id,
        ctx.account_base
    )
    .fetch_optional(&mut **tx)
    .await?;
    let person = answer.and_then(|a| Some((a.issuer?, a.subject?, a.email)));
    let Some((issuer, subject, email)) = person else {
        return Ok(not_yet(Outcome::Failed));
    };
    if !enabled(tx).await? {
        return Ok(not_yet(Outcome::Failed));
    }
    let connected = sqlx::query_scalar!(
        "UPDATE customer_identities SET last_used_at = now()
         WHERE issuer = $1 AND subject = $2 RETURNING customer_id",
        issuer,
        subject
    )
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(customer_id) = connected {
        return Ok(Finished::SignedIn {
            session_token: create_session(tx, customer_id, false).await?,
            redirect: safe_redirect(Some(redirect)),
        });
    }
    let Some(email) = email else {
        return Ok(not_yet(Outcome::Failed));
    };
    let connects = Connects {
        issuer,
        subject,
        browser_hash,
    };
    match send_link(tx, ctx, &email, redirect, ip_hash, Some(&connects)).await {
        Ok(()) => Ok(not_yet(Outcome::Confirm)),
        Err(Error::TooManyRequests { .. }) => Ok(not_yet(Outcome::TooMany)),
        Err(e) => Err(e),
    }
}

/// The mailbox agreed in `session`. A customer has one Google account: a newly confirmed one takes
/// the place of the old, which ends every other session. One that already opens another customer
/// stays there, and none is connected when the merchant has switched Google off since.
pub(super) async fn connect(
    tx: &mut TenantTx,
    session: &Session,
    issuer: &str,
    subject: &str,
) -> Result<(), Error> {
    let known = sqlx::query!(
        r#"SELECT EXISTS (SELECT 1 FROM customer_identities
                          WHERE issuer = $1 AND subject = $2) AS "taken!",
                  EXISTS (SELECT 1 FROM customer_identities WHERE customer_id = $3) AS "replaces!""#,
        issuer,
        subject,
        session.customer_id
    )
    .fetch_one(&mut **tx)
    .await?;
    if known.taken || !enabled(tx).await? {
        return Ok(());
    }
    if known.replaces {
        disconnect(tx, session).await?;
    }
    sqlx::query!(
        "INSERT INTO customer_identities (tenant_id, issuer, subject, customer_id)
         VALUES ($1, $2, $3, $4)",
        tx.tenant_id(),
        issuer,
        subject,
        session.customer_id
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Removes the connection and, as a password change does, signs out every other device. E-mail
/// links on their way still sign in, but connect nothing any more.
pub async fn disconnect(tx: &mut TenantTx, session: &Session) -> Result<(), Error> {
    sqlx::query!(
        "UPDATE customer_magic_links
         SET google_issuer = NULL, google_subject = NULL, browser_hash = NULL
         WHERE google_subject IS NOT NULL
           AND (email = (SELECT email FROM customers WHERE id = $1)
                OR (google_issuer, google_subject) IN
                   (SELECT issuer, subject FROM customer_identities WHERE customer_id = $1))",
        session.customer_id
    )
    .execute(&mut **tx)
    .await?;
    sqlx::query!(
        "DELETE FROM customer_identities WHERE customer_id = $1",
        session.customer_id
    )
    .execute(&mut **tx)
    .await?;
    sqlx::query!(
        "DELETE FROM customer_sessions WHERE customer_id = $1 AND token_hash <> $2",
        session.customer_id,
        session.token_hash
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}
