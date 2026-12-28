use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;

use crate::common::*;

pub struct Lists {
    pub s: api::AppState,
    pub shop: Shop,
    pub other: Shop,
    pub runtime: PgPool,
    _jwks: Jwks,
}

pub async fn setup(db: PgPool) -> Lists {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "filters").await;
    let other = testkit::storefront::shop(&runtime, "neighbour").await;
    testkit::staff(&runtime, shop.tenant, "boss", "owner").await;
    testkit::staff(&runtime, shop.tenant, "clerk", "staff").await;
    Lists {
        s: state(runtime.clone(), &jwks, Duration::from_secs(30)),
        shop,
        other,
        runtime,
        _jwks: jwks,
    }
}

impl Lists {
    pub async fn sql(&self, shop: &Shop, statements: &str) {
        let mut tx = platform::db::tenant_tx(&self.runtime, shop.tenant)
            .await
            .unwrap();
        let ids = [("{t}", shop.tenant), ("{cz}", shop.cz), ("{sk}", shop.sk)];
        let statements = ids.iter().fold(statements.to_owned(), |sql, (name, id)| {
            sql.replace(name, &format!("'{id}'"))
        });
        sqlx::raw_sql(sqlx::AssertSqlSafe(statements))
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    pub async fn get(&self, uri: &str) -> (StatusCode, Value) {
        let (status, body, _) = Call::get(&format!("/admin/v1/{uri}"))
            .tenant(self.shop.tenant)
            .token(&sign(&claims("clerk")))
            .send(&self.s)
            .await;
        (status, body)
    }

    pub async fn shown(&self, list: &str, key: &str, query: &str) -> Vec<String> {
        let (status, body) = self.get(&format!("{list}?{query}")).await;
        assert_eq!(status, StatusCode::OK, "{query}: {body}");
        let items = body["items"].as_array().unwrap();
        assert_eq!(
            body["total"],
            items.len(),
            "{query}: the count agrees with the list"
        );
        let mut shown: Vec<_> = items
            .iter()
            .map(|i| i[key].as_str().unwrap().to_owned())
            .collect();
        shown.sort();
        shown
    }

    pub async fn refused(&self, uri: &str) -> String {
        let (status, body) = self.get(uri).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{uri}: {body}");
        body["code"].as_str().unwrap().to_owned()
    }

    pub async fn export(&self, claims: &Value, list: &str, body: Value) -> (StatusCode, String) {
        let (status, text, res) = Call::post(&format!("/admin/v1/{list}/export"), body)
            .tenant(self.shop.tenant)
            .token(&sign(claims))
            .send_text(&self.s)
            .await;
        if status == StatusCode::OK {
            assert_eq!(res.headers()["content-type"], "text/csv; charset=utf-8");
            assert_eq!(res.headers()["cache-control"], "no-store");
        }
        (status, text)
    }

    pub async fn file(&self, list: &str, locale: &str, filter: Value) -> Vec<String> {
        let body = json!({ "locale": locale, "filter": filter });
        let (status, csv) = self.export(&claims("boss"), list, body).await;
        assert_eq!(status, StatusCode::OK, "{csv}");
        let csv = csv.strip_prefix('\u{feff}').unwrap();
        csv.lines().map(str::to_owned).collect()
    }

    pub async fn exports_personal_data(&self, list: &str, action: &str, secret: &str) {
        let body = json!({ "locale": "cs", "filter": { "q": secret } });
        let (status, _) = self.export(&claims("clerk"), list, body.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let mut stale = claims("boss");
        stale["auth_time"] = json!(now() - 3600);
        let (status, text) = self.export(&stale, list, body.clone()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(text.contains("reauth_required"), "{text}");
        let (status, _) = self.export(&claims("boss"), list, body).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(self.logged(action).await, json!({ "rows": 1 }));
    }

    pub async fn logged(&self, action: &str) -> Value {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        sqlx::query_scalar("SELECT diff FROM audit_log WHERE action = $1 ORDER BY id DESC LIMIT 1")
            .bind(action)
            .fetch_one(&mut *tx)
            .await
            .unwrap()
    }
}
