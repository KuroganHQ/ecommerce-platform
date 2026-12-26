use axum::Json;
use axum::extract::State;
use commerce::todo::{self, Todo};
use platform::Error;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::AppState;
use crate::admin::{TenantHeader, in_tx};
use crate::auth::TenantStaff;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(get_todo))
}

/// How many orders, payments, withdrawals, products to restock and reviews wait for staff. Each count uses the
/// condition of the list its field names; the payment exceptions show at most 100 bank
/// transactions and 100 orders and the withdrawals at most 200, the counts have no limit. A shop
/// without a real order also gets its first steps.
#[utoipa::path(
    get,
    path = "/admin/v1/todo",
    tag = "todo",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses((status = 200, body = Todo))
)]
async fn get_todo(staff: TenantStaff, State(s): State<AppState>) -> Result<Json<Todo>, Error> {
    let todo = in_tx(&s, staff.tenant_id, async |tx| {
        todo::todo(tx, &s.checkout.payments, &s.domains, &s.public_urls).await
    });
    Ok(Json(todo.await?))
}
