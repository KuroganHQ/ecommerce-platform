use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;

struct Ctx {
    s: api::AppState,
    shop: Uuid,
    other: Uuid,
    db: PgPool,
    _jwks: Jwks,
}

const PATH: &str = "/admin/v1/saved-views";

async fn setup(db: PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "views").await.tenant;
    let other = testkit::storefront::shop(&runtime, "neighbour")
        .await
        .tenant;
    for (tenant, user) in [(shop, "clerk"), (shop, "boss"), (other, "clerk")] {
        testkit::staff(&runtime, tenant, user, "staff").await;
    }
    Ctx {
        s: state(runtime.clone(), &jwks, Duration::from_secs(30)),
        shop,
        other,
        db: runtime,
        _jwks: jwks,
    }
}

impl Ctx {
    async fn send(&self, call: Call<'_>, user: &str, tenant: Uuid) -> (StatusCode, Value) {
        let token = sign(&claims(user));
        let (status, body, _) = call.token(&token).tenant(tenant).send(&self.s).await;
        (status, body)
    }

    async fn save(&self, user: &str, list: &str, name: &str, query: &str) -> (StatusCode, Value) {
        let body = json!({"list": list, "name": name, "query": query});
        self.send(Call::post(PATH, body), user, self.shop).await
    }

    async fn names(&self, user: &str, tenant: Uuid, list: &str) -> Vec<String> {
        let path = format!("{PATH}?list={list}");
        let (status, body) = self.send(Call::get(&path), user, tenant).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let items = body["items"].as_array().unwrap();
        let name = |view: &Value| view["name"].as_str().unwrap().to_owned();
        items.iter().map(name).collect()
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_view_belongs_to_one_person_one_shop_and_one_list(db: PgPool) {
    let c = setup(db).await;
    let (status, view) = c
        .save(
            "clerk",
            "orders",
            " Cash to pack ",
            "to_ship=true&payment_method=cod",
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{view}");
    assert_eq!(view["name"], "Cash to pack");
    assert_eq!(view["query"], "to_ship=true&payment_method=cod");
    c.save("clerk", "products", "Sold out", "stock=none").await;
    c.save("clerk", "orders", "Late", "unpaid=true&market_id=1")
        .await;

    assert_eq!(
        c.names("clerk", c.shop, "orders").await,
        ["Cash to pack", "Late"]
    );
    assert_eq!(c.names("clerk", c.shop, "products").await, ["Sold out"]);
    assert_eq!(c.names("boss", c.shop, "orders").await, [""; 0]);
    assert_eq!(c.names("clerk", c.other, "orders").await, [""; 0]);

    let path = format!("{PATH}/{}", view["id"].as_str().unwrap());
    for (user, tenant) in [("boss", c.shop), ("clerk", c.other)] {
        let rename = Call::patch(&path, json!({"name": "Mine"}));
        assert_eq!(c.send(rename, user, tenant).await.0, StatusCode::NOT_FOUND);
        let delete = Call::delete(&path);
        assert_eq!(c.send(delete, user, tenant).await.0, StatusCode::NOT_FOUND);
    }
    let rename = |name: &str| Call::patch(&path, json!({"name": name}));
    let (status, renamed) = c.send(rename("Cash"), "clerk", c.shop).await;
    assert_eq!((status, &renamed["name"]), (StatusCode::OK, &json!("Cash")));
    assert_eq!(renamed["query"], view["query"]);
    let (status, body) = c.send(rename("Late"), "clerk", c.shop).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("view_name_taken"))
    );

    let (status, _) = c.send(Call::delete(&path), "clerk", c.shop).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(c.names("clerk", c.shop, "orders").await, ["Late"]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_repeated_creation_makes_one_view(db: PgPool) {
    let c = setup(db).await;
    let create = async |user: &str, name: &str| {
        let body = json!({"list": "orders", "name": name, "query": "unpaid=true"});
        let token = sign(&claims(user));
        let call = Call::post(PATH, body).token(&token).tenant(c.shop);
        let (status, body, res) = call.key("k1").send(&c.s).await;
        let replayed = res.headers().contains_key("idempotent-replayed");
        (status, body, replayed)
    };
    let (status, first, replayed) = create("clerk", "Unpaid").await;
    assert_eq!((status, replayed), (StatusCode::CREATED, false), "{first}");
    let again = create("clerk", "Unpaid").await;
    assert_eq!(again, (StatusCode::CREATED, first, true));
    assert_eq!(c.names("clerk", c.shop, "orders").await, ["Unpaid"]);
    for (user, name) in [("clerk", "Another"), ("boss", "Unpaid")] {
        let (status, body, _) = create(user, name).await;
        assert_eq!(
            (status, &body["code"]),
            (StatusCode::CONFLICT, &json!("idempotency_conflict")),
            "{user}"
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_view_never_keeps_the_search_text_and_has_limits(db: PgPool) {
    let c = setup(db).await;
    let (_, view) = c
        .save(
            "clerk",
            "orders",
            "Jana",
            "?q=jana%40example.test&unpaid=true&q=nova",
        )
        .await;
    assert_eq!(view["query"], "unpaid=true");

    let long = "ž".repeat(61);
    let huge = format!("a={}", "x".repeat(4000));
    for (list, name, query, code) in [
        ("orders", "Only a search", "q=jana", "empty_view"),
        ("orders", " ", "a=1", "invalid_view_name"),
        ("orders", long.as_str(), "a=1", "invalid_view_name"),
        ("orders", "Huge", huge.as_str(), "view_too_long"),
        ("Orders!", "List", "a=1", "invalid_list"),
    ] {
        let (status, body) = c.save("clerk", list, name, query).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{name}: {body}");
        assert_eq!(body["code"], code);
    }
    let (status, body) = c.save("clerk", "orders", "Jana", "a=1").await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("view_name_taken"))
    );

    for n in 2..=20 {
        let (status, body) = c.save("clerk", "orders", &format!("View {n}"), "a=1").await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let (status, body) = c.save("clerk", "orders", "One more", "a=1").await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("too_many_views"))
    );
    let (status, _) = c.save("clerk", "products", "Another list", "a=1").await;
    assert_eq!(status, StatusCode::CREATED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn views_go_with_the_staff_member(db: PgPool) {
    let c = setup(db).await;
    c.save("clerk", "orders", "Unpaid", "unpaid=true").await;
    c.save("boss", "orders", "Boss", "unpaid=true").await;
    let mut tx = platform::db::tenant_tx(&c.db, c.shop).await.unwrap();
    sqlx::query("DELETE FROM staff_members WHERE user_id = 'clerk'")
        .execute(&mut *tx)
        .await
        .unwrap();
    let left: Vec<String> = sqlx::query_scalar("SELECT name FROM saved_views")
        .fetch_all(&mut *tx)
        .await
        .unwrap();
    assert_eq!(left, ["Boss"]);
}
