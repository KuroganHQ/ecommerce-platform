use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::markets::invalid;
use crate::unique_violation;

const MAX_VIEWS: i64 = 20;
const MAX_NAME: usize = 60;
const MAX_QUERY: usize = 4000;

/// Filters a staff member keeps as a tab of a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct SavedView {
    pub id: Uuid,
    pub name: String,
    /// The query string of the list's address, without the search text `q`.
    pub query: String,
}

#[derive(Debug, Clone, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SavedViewList {
    /// Name of the list, such as `orders`.
    pub list: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewSavedView {
    /// Name of the list, such as `orders`: lower-case letters, digits and `_`, at most 40.
    pub list: String,
    /// Unique among the caller's views of this list, at most 60 characters.
    pub name: String,
    /// The query string of the list's address, at most 4000 bytes. The search text `q` is dropped:
    /// it may name a person.
    pub query: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SavedViewName {
    /// Unique among the caller's views of this list, at most 60 characters.
    pub name: String,
}

fn checked_name(name: &str) -> Result<&str, Error> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME {
        return Err(invalid(
            "invalid_view_name",
            format!("name is 1 to {MAX_NAME} characters"),
        ));
    }
    Ok(name)
}

fn checked_list(list: &str) -> Result<&str, Error> {
    let known = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
    if !list.starts_with(|c: char| c.is_ascii_lowercase())
        || list.len() > 40
        || !list.chars().all(known)
    {
        return Err(invalid("invalid_list", "list is a lower-case name"));
    }
    Ok(list)
}

fn without_search(query: &str) -> Result<String, Error> {
    if query.len() > MAX_QUERY {
        return Err(invalid(
            "view_too_long",
            format!("query is at most {MAX_QUERY} bytes"),
        ));
    }
    let kept: Vec<&str> = query
        .trim_start_matches('?')
        .split('&')
        .filter(|pair| !pair.is_empty() && pair.split('=').next() != Some("q"))
        .collect();
    if kept.is_empty() {
        return Err(invalid("empty_view", "there is no filter to save"));
    }
    Ok(kept.join("&"))
}

fn taken(e: sqlx::Error) -> Error {
    if unique_violation(&e) {
        return Error::Conflict {
            code: "view_name_taken",
            detail: "another view of this list has this name".into(),
        };
    }
    e.into()
}

pub async fn list(tx: &mut TenantTx, user: &str, list: &str) -> Result<Vec<SavedView>, Error> {
    Ok(sqlx::query_as!(
        SavedView,
        "SELECT id, name, query FROM saved_views WHERE user_id = $1 AND list = $2 ORDER BY id",
        user,
        checked_list(list)?
    )
    .fetch_all(&mut **tx)
    .await?)
}

pub async fn create(
    tx: &mut TenantTx,
    user: &str,
    input: &NewSavedView,
) -> Result<SavedView, Error> {
    let list = checked_list(&input.list)?;
    let name = checked_name(&input.name)?;
    let query = without_search(&input.query)?;
    let tenant_id = sqlx::query_scalar!(
        "SELECT tenant_id FROM staff_members WHERE user_id = $1 FOR UPDATE",
        user
    )
    .fetch_one(&mut **tx)
    .await?;
    let kept = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM saved_views WHERE user_id = $1 AND list = $2"#,
        user,
        list
    )
    .fetch_one(&mut **tx)
    .await?;
    if kept >= MAX_VIEWS {
        return Err(Error::Conflict {
            code: "too_many_views",
            detail: format!("a list has at most {MAX_VIEWS} saved views"),
        });
    }
    sqlx::query_as!(
        SavedView,
        "INSERT INTO saved_views (tenant_id, user_id, list, name, query)
         VALUES ($1, $2, $3, $4, $5) RETURNING id, name, query",
        tenant_id,
        user,
        list,
        name,
        query
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(taken)
}

pub async fn rename(
    tx: &mut TenantTx,
    user: &str,
    id: Uuid,
    name: &str,
) -> Result<SavedView, Error> {
    sqlx::query_as!(
        SavedView,
        "UPDATE saved_views SET name = $3 WHERE id = $1 AND user_id = $2
         RETURNING id, name, query",
        id,
        user,
        checked_name(name)?
    )
    .fetch_optional(&mut **tx)
    .await
    .map_err(taken)?
    .ok_or(Error::NotFound)
}

pub async fn delete(tx: &mut TenantTx, user: &str, id: Uuid) -> Result<(), Error> {
    let gone = sqlx::query!(
        "DELETE FROM saved_views WHERE id = $1 AND user_id = $2",
        id,
        user
    )
    .execute(&mut **tx)
    .await?;
    if gone.rows_affected() == 0 {
        return Err(Error::NotFound);
    }
    Ok(())
}
