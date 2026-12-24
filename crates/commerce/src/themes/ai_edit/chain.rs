//! Follow-up requests (SHOP-174): a run that continues another run of the same shop.

use platform::Error;
use platform::db::TenantTx;
use serde_json::{Value, json};
use uuid::Uuid;

use super::pictures::RequestPicture;
use super::{NewRun, cap, failures, speed_notes};
use crate::markets::invalid;
use crate::themes::revisions::{active_id, ensure_validated_base};

/// Earlier requests the agent is told, and how much of each text.
const MAX_EARLIER: i32 = 10;
const MAX_TEXT_CHARS: usize = 1_000;
const MAX_REPORT_CHARS: usize = 6_000;

pub(super) struct Follows {
    pub run: Uuid,
    /// The first run of the chain.
    pub chain: Uuid,
    /// The version whose source the new run starts from.
    pub start: Uuid,
}

/// Where a new run starts.
pub(super) struct Origin {
    pub base: Uuid,
    pub insight: Option<Uuid>,
    pub follows: Option<Follows>,
}

pub(super) async fn origin(tx: &mut TenantTx, input: &NewRun) -> Result<Origin, Error> {
    if let Some(run) = input.continues_run_id {
        if input.base_revision_id.is_some() || input.insight_id.is_some() {
            return Err(invalid(
                "invalid_follow_up",
                "a follow-up takes its version and its insight from the run it continues",
            ));
        }
        return continued(tx, run).await;
    }
    let base = match input.base_revision_id {
        Some(id) => id,
        None => active_id(tx).await?.ok_or(Error::Conflict {
            code: "no_active_theme",
            detail: "the shop has no active theme revision yet".into(),
        })?,
    };
    ensure_validated_base(tx, base).await?;
    if let Some(insight) = input.insight_id {
        let known = sqlx::query_scalar!(
            r#"SELECT EXISTS (SELECT 1 FROM insight_signals WHERE id = $1) AS "ok!""#,
            insight
        )
        .fetch_one(&mut **tx)
        .await?;
        if !known {
            return Err(Error::NotFound);
        }
    }
    Ok(Origin {
        base,
        insight: input.insight_id,
        follows: None,
    })
}

/// The start is the run's last version that was built or checked, whether it passed or not. This
/// is the only way to build on a version nobody accepted: the client names the run, never the
/// version.
async fn continued(tx: &mut TenantTx, run: Uuid) -> Result<Origin, Error> {
    let r = sqlx::query!(
        r#"SELECT r.base_revision_id, r.insight_id, coalesce(r.chain_id, r.id) AS "chain!",
                  coalesce(
                      (SELECT v.id FROM theme_revisions v
                       WHERE v.ai_run_id = r.id
                         AND v.number <= (SELECT number FROM theme_revisions
                                          WHERE id = r.revision_id)
                         AND (v.artifact_id IS NOT NULL
                              OR jsonb_path_exists(v.checks, '$.steps[*]'))
                       ORDER BY v.number DESC LIMIT 1),
                      r.start_revision_id, r.base_revision_id) AS "start!"
           FROM ai_theme_runs r WHERE r.id = $1"#,
        run
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    Ok(Origin {
        base: r.base_revision_id,
        insight: r.insight_id,
        follows: Some(Follows {
            run,
            chain: r.chain,
            start: r.start,
        }),
    })
}

/// What the agent is told about the steps that lead to `run`, oldest first, and the last check
/// report among them.
pub(super) async fn history(tx: &mut TenantTx, run: Uuid) -> Result<(Value, Value), Error> {
    let steps = sqlx::query!(
        r#"WITH RECURSIVE way AS (
               SELECT id, continues_run_id, 1 AS back FROM ai_theme_runs WHERE id = $1
               UNION ALL
               SELECT r.id, r.continues_run_id, way.back + 1
               FROM ai_theme_runs r JOIN way ON r.id = way.continues_run_id
               WHERE way.back < $2)
           SELECT r.prompt, r.pictures, r.status, r.error, r.summary, r.report
           FROM way JOIN ai_theme_runs r ON r.id = way.id ORDER BY way.back DESC"#,
        run,
        MAX_EARLIER
    )
    .fetch_all(&mut **tx)
    .await?;
    let earlier = steps
        .iter()
        .map(|s| {
            json!({
                "request": cap(&s.prompt, MAX_TEXT_CHARS),
                "pictures": names(&s.pictures),
                "result": s.error.as_ref().map_or(s.status.clone(), |e| cap(e, MAX_TEXT_CHARS)),
                "closing_message": s.summary.as_ref().map(|t| cap(t, MAX_TEXT_CHARS)),
            })
        })
        .collect();
    let last_check = steps
        .iter()
        .rev()
        .find_map(|s| s.report.as_ref())
        .map(|report| {
            let mut left = MAX_REPORT_CHARS;
            let mut failures = failures(report);
            failures.retain(|f| {
                let chars = f.chars().count();
                let fits = chars <= left;
                if fits {
                    left -= chars;
                }
                fits
            });
            json!({ "failures": failures, "notes": speed_notes(report) })
        })
        .unwrap_or_default();
    Ok((earlier, last_check))
}

pub(super) fn names(pictures: &Value) -> Vec<String> {
    serde_json::from_value::<Vec<RequestPicture>>(pictures.clone())
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.name)
        .collect()
}
