//! Staff authentication for `/admin/v1` (spec §5.3, A8, A9) and the service token for
//! `/internal/v1` (spec §8.4).
//!
//! Staff JWTs come from the Better Auth service (EdDSA, `iss`, `aud=admin-api`, 5 min). The
//! keys are cached ([`Jwks`]). Membership in the tenant named by
//! `X-Tenant-Id` is re-checked on every request through `platform.staff_membership`.
//!
//! A shop's API key reaches a route only when the handler takes a [`Caller`] and its
//! `#[utoipa::path]` names a scope under `api_key`; every other extractor refuses keys.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;

use axum::extract::{FromRequestParts, MatchedPath};
use axum::http::Method;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use commerce::api_keys::{self, Scope};
use commerce::tenancy::{self, Role};
use jsonwebtoken::{Algorithm, Validation};
use platform::Error;
use reqwest::Url;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use utoipa::openapi::OpenApi;
use uuid::Uuid;

use crate::AppState;
use crate::jwks::Jwks;

/// The `aud` of admin API tokens (A9).
pub const AUDIENCE: &str = "admin-api";
/// Sensitive operations need a login at most this old (A9).
pub const FRESH_AUTH: Duration = Duration::from_secs(15 * 60);
pub const TENANT_HEADER: &str = "x-tenant-id";

fn invalid_token() -> Error {
    Error::Unauthorized {
        code: "invalid_token",
    }
}

/// Verifies staff JWTs against the auth service's JWKS.
pub struct StaffAuth {
    keys: Jwks,
    validation: Validation,
}

impl StaffAuth {
    pub fn new(http: reqwest::Client, jwks_url: Url, issuer: &str) -> Self {
        Self::with_keys(Jwks::new(http, jwks_url), issuer)
    }

    /// Custom cache timings (tests): `ttl` of a good key set, minimum `retry_interval`
    /// between fetches.
    pub fn with_timing(
        http: reqwest::Client,
        jwks_url: Url,
        issuer: &str,
        ttl: Duration,
        retry_interval: Duration,
    ) -> Self {
        Self::with_keys(
            Jwks::with_timing(http, jwks_url, ttl, retry_interval),
            issuer,
        )
    }

    fn with_keys(keys: Jwks, issuer: &str) -> Self {
        let mut validation = Validation::new(Algorithm::EdDSA);
        validation.set_issuer(&[issuer]);
        validation.set_audience(&[AUDIENCE]);
        validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
        validation.leeway = 30;
        Self { keys, validation }
    }

    /// Validates signature, algorithm, `iss`, `aud`, `exp` and the verified-email claim.
    pub async fn verify(&self, token: &str) -> Result<Claims, Error> {
        let header = jsonwebtoken::decode_header(token).map_err(|_| invalid_token())?;
        if header.alg != Algorithm::EdDSA {
            return Err(invalid_token());
        }
        let kid = header.kid.ok_or_else(invalid_token)?;
        let key = self.keys.key(&kid).await?.ok_or_else(invalid_token)?;
        let claims = jsonwebtoken::decode::<Claims>(token, &key, &self.validation)
            .map_err(|_| invalid_token())?
            .claims;
        if !claims.email_verified {
            // Better Auth only issues tokens to verified users; defense in depth (A9).
            return Err(Error::Forbidden {
                code: "email_not_verified",
            });
        }
        Ok(claims)
    }
}

/// The claims the auth service puts into staff JWTs (apps/auth `definePayload`).
#[derive(Debug, Clone, Deserialize)]
pub struct Claims {
    /// Better Auth user id.
    pub sub: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub email_verified: bool,
    /// Unix seconds of the login that created the session.
    #[serde(default)]
    pub auth_time: i64,
}

fn bearer(parts: &Parts) -> Option<&str> {
    let value = parts.headers.get(AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| token.trim())
        .filter(|t| !t.is_empty())
}

/// An authenticated staff user (any tenant).
#[derive(Debug, Clone)]
pub struct StaffUser {
    pub user_id: String,
    pub email: String,
    pub auth_time: i64,
}

impl FromRequestParts<AppState> for StaffUser {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Error> {
        let token = bearer(parts).ok_or(Error::Unauthorized {
            code: "missing_token",
        })?;
        if api_keys::is_api_key(token) {
            return Err(Error::Forbidden {
                code: "not_for_apps",
            });
        }
        let claims = state.staff_auth.verify(token).await?;
        Ok(Self {
            user_id: claims.sub,
            email: claims.email,
            auth_time: claims.auth_time,
        })
    }
}

/// A staff user acting in the tenant named by `X-Tenant-Id`, with a verified membership.
#[derive(Debug, Clone)]
pub struct TenantStaff {
    pub user: StaffUser,
    pub tenant_id: Uuid,
    pub role: Role,
}

impl TenantStaff {
    /// 403 `insufficient_role` unless the member's role is at least `min`.
    pub fn require(&self, min: Role) -> Result<(), Error> {
        if self.role >= min {
            Ok(())
        } else {
            Err(Error::Forbidden {
                code: "insufficient_role",
            })
        }
    }

    /// 401 `reauth_required` unless the login is at most 15 minutes old (A9). For staff
    /// management, payment/tax settings, exports and theme publishing.
    pub fn require_fresh_auth(&self) -> Result<(), Error> {
        require_fresh(self.user.auth_time, now_unix())
    }
}

fn now_unix() -> i64 {
    chrono::Utc::now().timestamp()
}

fn require_fresh(auth_time: i64, now: i64) -> Result<(), Error> {
    let max_age = i64::try_from(FRESH_AUTH.as_secs()).unwrap_or(i64::MAX);
    if auth_time > 0 && now.saturating_sub(auth_time) <= max_age {
        Ok(())
    } else {
        Err(Error::Unauthorized {
            code: "reauth_required",
        })
    }
}

fn named_tenant(parts: &Parts) -> Result<Option<Uuid>, Error> {
    let Some(value) = parts.headers.get(TENANT_HEADER) else {
        return Ok(None);
    };
    let id = value.to_str().ok().map(|v| Uuid::parse_str(v.trim()));
    match id {
        Some(Ok(id)) => Ok(Some(id)),
        _ => Err(Error::BadRequest {
            code: "invalid_tenant_id",
            detail: "X-Tenant-Id must be a UUID".into(),
        }),
    }
}

impl FromRequestParts<AppState> for TenantStaff {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Error> {
        let user = StaffUser::from_request_parts(parts, state).await?;
        let tenant_id = named_tenant(parts)?.ok_or_else(|| Error::BadRequest {
            code: "tenant_required",
            detail: "X-Tenant-Id header is required".into(),
        })?;
        let role = tenancy::membership(&state.db, &user.user_id, tenant_id)
            .await?
            .ok_or(Error::Forbidden {
                code: "not_a_member",
            })?;
        Ok(Self {
            user,
            tenant_id,
            role,
        })
    }
}

/// Whoever may call a route that is open to API keys: a member of the shop's staff, or a key of
/// the shop holding one of the route's scopes.
#[derive(Debug, Clone)]
pub struct Caller {
    pub tenant_id: Uuid,
    actor: String,
    /// `None` for a key.
    role: Option<Role>,
}

impl Caller {
    /// For the audit log and `created_by` columns.
    pub fn actor(&self) -> &str {
        &self.actor
    }

    /// As [`TenantStaff::require`]. A key does what an admin allowed it when they chose its
    /// scopes, so it stands for an admin here, never for an owner.
    pub fn require(&self, min: Role) -> Result<(), Error> {
        if self.role.unwrap_or(Role::Admin) >= min {
            Ok(())
        } else {
            Err(Error::Forbidden {
                code: "insufficient_role",
            })
        }
    }
}

type RouteScopes = HashMap<(String, String), Vec<Scope>>;

static ROUTE_SCOPES: LazyLock<RouteScopes> = LazyLock::new(|| route_scopes(&crate::openapi()));

/// The scopes of each `(METHOD, path)` open to API keys; any one of them is enough.
pub fn route_scopes(spec: &OpenApi) -> RouteScopes {
    let mut open = RouteScopes::new();
    for (path, item) in &spec.paths.paths {
        let operations = [
            (Method::GET, &item.get),
            (Method::POST, &item.post),
            (Method::PUT, &item.put),
            (Method::PATCH, &item.patch),
            (Method::DELETE, &item.delete),
        ];
        for (method, operation) in operations {
            let security = operation.iter().filter_map(|o| o.security.as_ref());
            let scopes: Vec<Scope> = security
                .flatten()
                .filter_map(|requirement| serde_json::to_value(requirement).ok())
                .filter_map(|requirement| {
                    let named = requirement.get("api_key")?.as_array()?.clone();
                    let [scope] = named.as_slice() else {
                        return None;
                    };
                    Scope::parse(scope.as_str()?)
                })
                .collect();
            if !scopes.is_empty() {
                open.insert((method.to_string(), path.clone()), scopes);
            }
        }
    }
    open
}

fn check_scope(parts: &Parts, held: &[Scope]) -> Result<(), Error> {
    let method = match parts.method {
        Method::HEAD => Method::GET,
        ref other => other.clone(),
    };
    let asked = parts
        .extensions
        .get::<MatchedPath>()
        .and_then(|path| ROUTE_SCOPES.get(&(method.to_string(), path.as_str().to_owned())))
        .ok_or(Error::Forbidden {
            code: "not_for_apps",
        })?;
    if held.iter().any(|h| asked.iter().any(|a| h.grants(*a))) {
        Ok(())
    } else {
        Err(Error::Forbidden {
            code: "missing_scope",
        })
    }
}

async fn key_caller(parts: &Parts, state: &AppState, token: &str) -> Result<Caller, Response> {
    let refused = |e: Error| e.into_response();
    let key = api_keys::active(&state.db, token)
        .await
        .map_err(refused)?
        .ok_or_else(|| {
            refused(Error::Unauthorized {
                code: "invalid_api_key",
            })
        })?;
    state
        .api_keys
        .check(&key.id.to_string(), "")
        .map_err(crate::rate_limit::rate_limited)?;
    if named_tenant(parts)
        .map_err(refused)?
        .is_some_and(|id| id != key.tenant_id)
    {
        return Err(refused(Error::Forbidden {
            code: "key_of_another_shop",
        }));
    }
    check_scope(parts, &key.scopes).map_err(refused)?;
    api_keys::mark_used(&state.db, &key)
        .await
        .map_err(refused)?;
    Ok(Caller {
        tenant_id: key.tenant_id,
        actor: api_keys::actor(key.id),
        role: None,
    })
}

impl FromRequestParts<AppState> for Caller {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Response> {
        if let Some(token) = bearer(parts).filter(|t| api_keys::is_api_key(t)) {
            return key_caller(parts, state, token).await;
        }
        let staff = TenantStaff::from_request_parts(parts, state)
            .await
            .map_err(IntoResponse::into_response)?;
        Ok(Self {
            tenant_id: staff.tenant_id,
            actor: staff.user.user_id,
            role: Some(staff.role),
        })
    }
}

/// Hash of the internal service token; comparing digests keeps the comparison independent of
/// how many leading characters of a guess are right.
#[derive(Clone)]
pub struct ServiceToken([u8; 32]);

impl ServiceToken {
    pub fn new(token: &str) -> Self {
        Self(Sha256::digest(token.as_bytes()).into())
    }

    pub fn matches(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

/// A caller holding the internal service token (edge, checkout, theme builder).
pub struct Service;

impl FromRequestParts<AppState> for Service {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Error> {
        let token = bearer(parts).ok_or(Error::Unauthorized {
            code: "missing_token",
        })?;
        if ServiceToken::new(token).0 == state.internal_token.0 {
            Ok(Self)
        } else {
            Err(invalid_token())
        }
    }
}

/// The theme builder (WP23), holding `THEME_BUILDER_TOKEN`. A separate token from the edge's
/// `INTERNAL_API_TOKEN` (A7): neither is accepted in place of the other.
pub struct BuilderService;

impl FromRequestParts<AppState> for BuilderService {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Error> {
        let token = bearer(parts).ok_or(Error::Unauthorized {
            code: "missing_token",
        })?;
        match &state.builder_token {
            Some(t) if ServiceToken::new(token).0 == t.0 => Ok(Self),
            _ => Err(invalid_token()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_auth_window() {
        let now = 1_800_000_000;
        assert!(require_fresh(now - 60, now).is_ok());
        assert!(require_fresh(now - 15 * 60, now).is_ok());
        assert_eq!(
            require_fresh(now - 15 * 60 - 1, now).unwrap_err().code(),
            "reauth_required"
        );
        assert!(require_fresh(0, now).is_err());
    }
}
