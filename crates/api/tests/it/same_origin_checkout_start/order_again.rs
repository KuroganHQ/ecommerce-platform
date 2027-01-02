use super::*;

const GRANT: &str = "x-link-grant";
const JANA: &str = "jana@example.test";
const PATH: &str = "/storefront/v1/order-again";

struct Again {
    session: String,
    order: Uuid,
}

impl Ctx {
    async fn sql(&self, sql: &'static str, id: Uuid) {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        sqlx::query(sql).bind(id).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn number(&self, sql: &'static str) -> i64 {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        let n = sqlx::query_scalar(sql).fetch_one(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
        n
    }

    async fn stock(&self, variant: usize, on_hand: i32) {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        sqlx::query("UPDATE inventory_levels SET on_hand = $2 WHERE variant_id = $1")
            .bind(self.shop.variants[variant])
            .bind(on_hand)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    async fn earlier_order(&self, market: Uuid, currency: &str) -> Again {
        let (session, customer) = self.signed_in(JANA).await;
        let order = testkit::storefront::raw_order(
            &self.runtime,
            &self.shop,
            market,
            currency,
            100,
            3,
            "delivered",
        )
        .await;
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        sqlx::query("UPDATE orders SET customer_id = $2 WHERE id = $1")
            .bind(order)
            .bind(customer)
            .execute(&mut *tx)
            .await
            .unwrap();
        for (position, variant, name, quantity) in [
            (2, Some(self.shop.variants[1]), "Tričko velké", 20),
            (3, None, "Zrušená mikina", 1),
        ] {
            sqlx::query(
                "INSERT INTO order_lines (tenant_id, order_id, position, variant_id, sku, name,
                     quantity, unit_gross_minor, base_minor, discount_minor, total_minor, tax_rate,
                     tax_minor, net_minor)
                 VALUES ($1, $2, $3, $4, 'SKU', $5, $6, 1, 1, 0, 1, '21', 0, 1)",
            )
            .bind(self.shop.tenant)
            .bind(order)
            .bind(position)
            .bind(variant)
            .bind(name)
            .bind(quantity)
            .execute(&mut *tx)
            .await
            .unwrap();
        }
        tx.commit().await.unwrap();
        Again { session, order }
    }

    async fn ask(&self, edge: &Edge, session: Option<&str>, order: Uuid) -> (StatusCode, Value) {
        let uri = format!("/storefront/v1/customer/orders/{order}/order-again");
        let mut call = edge.call(Call::post(&uri, json!({})));
        if let Some(session) = session {
            call = call.header("x-customer-session", session);
        }
        let (status, body, _) = call.send(&self.s).await;
        (status, body)
    }

    async fn link(&self, a: &Again) -> (String, String) {
        let (status, body) = self.ask(&self.edge, Some(&a.session), a.order).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body.as_object().unwrap().len(), 1, "{body}");
        let url = body["url"].as_str().unwrap().to_owned();
        assert!(!url.contains(&a.session) && !url.contains(&a.order.to_string()));
        let token = url.split_once("token=").unwrap().1[..64].to_owned();
        (url, token)
    }

    async fn exchange_at(&self, edge: &Edge, token: &str) -> (StatusCode, String) {
        let (status, body, res) = edge
            .call(Call::post(
                "/storefront/v1/link-grants",
                json!({ "link": { "kind": "order_again", "token": token } }),
            ))
            .send(&self.s)
            .await;
        if status == StatusCode::CREATED {
            assert_eq!(body, json!({ "resource": { "kind": "order_again" } }));
        }
        let grant = res
            .headers()
            .get(GRANT)
            .map(|v| v.to_str().unwrap().to_owned());
        (status, grant.unwrap_or_default())
    }

    async fn granted(&self, a: &Again) -> String {
        let (_, token) = self.link(a).await;
        let (status, grant) = self.exchange_at(&self.edge, &token).await;
        assert_eq!(status, StatusCode::CREATED);
        grant
    }

    async fn preview(&self, grant: &str, cart: Option<&str>) -> (StatusCode, Value) {
        let mut call = self.edge.call(Call::get(PATH)).header(GRANT, grant);
        if let Some(cart) = cart {
            call = call.header("x-cart-token", cart);
        }
        let (status, body, _) = call.send(&self.s).await;
        (status, body)
    }

    async fn fill(&self, grant: &str, cart: Option<&str>, seen: &Value) -> (StatusCode, Value) {
        fill_call(&self.s, &self.edge, grant, cart, seen).await
    }

    async fn quantities(&self, cart: &str) -> Vec<(String, u64)> {
        let (status, cart) = self.call(Call::get("/storefront/v1/cart"), cart).await;
        assert_eq!(status, StatusCode::OK, "{cart}");
        cart["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| {
                (
                    l["variant_id"].as_str().unwrap().to_owned(),
                    l["quantity"].as_u64().unwrap(),
                )
            })
            .collect()
    }

    fn both(&self, first: u64, second: u64) -> Vec<(String, u64)> {
        let [a, b] = self.shop.variants;
        vec![(a.to_string(), first), (b.to_string(), second)]
    }
}

async fn fill_call(
    s: &api::AppState,
    edge: &Edge,
    grant: &str,
    cart: Option<&str>,
    seen: &Value,
) -> (StatusCode, Value) {
    let mut call = edge
        .call(Call::post(PATH, json!({ "seen": seen })))
        .header(GRANT, grant);
    if let Some(cart) = cart {
        call = call.header("x-cart-token", cart);
    }
    let (status, body, _) = call.send(s).await;
    (status, body)
}

fn outcome(view: &Value) -> Vec<(i64, i64, Option<&str>)> {
    view["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            (
                l["ordered"].as_i64().unwrap(),
                l["added"].as_i64().unwrap(),
                l["reason"].as_str(),
            )
        })
        .collect()
}

#[sqlx::test(migrations = "../../migrations")]
async fn goods_join_the_cart_at_todays_price_and_stock(db: PgPool) {
    let c = setup(db, CheckoutMode::SameOrigin).await;
    let a = c.earlier_order(c.shop.cz, "CZK").await;
    testkit::pricing::set_prices(
        &c.runtime,
        c.shop.tenant,
        c.shop.czk,
        &[(c.shop.variants[0], 9_900)],
    )
    .await;
    let shop_cart = c.shop_cart().await;
    let orders = c.number("SELECT count(*) FROM orders").await;

    let (url, token) = c.link(&a).await;
    assert!(
        url.starts_with(&format!("{}/_p/order-again?token=", c.shop.origin.as_str())),
        "{url}"
    );
    let (_, grant) = c.exchange_at(&c.edge, &token).await;
    let (status, view) = c.preview(&grant, Some(&shop_cart)).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(
        outcome(&view),
        [
            (3, 3, None),
            (20, 10, Some("limited_stock")),
            (1, 0, Some("not_sold"))
        ]
    );
    assert_eq!(view["lines"][1]["available"], 10);
    assert_eq!(view["lines"][2]["name"], "Zrušená mikina");
    assert_eq!(
        c.quantities(&shop_cart).await.len(),
        1,
        "the preview adds nothing"
    );

    let (status, filled) = c.fill(&grant, Some(&shop_cart), &view["seen"]).await;
    assert_eq!(status, StatusCode::OK, "{filled}");
    assert_eq!(
        filled,
        json!({ "cart_token": shop_cart }),
        "the open cart stays"
    );
    assert_eq!(c.quantities(&shop_cart).await, c.both(4, 10));
    let (_, cart) = c.call(Call::get("/storefront/v1/cart"), &shop_cart).await;
    assert_eq!(cart["lines"][0]["unit_price"]["amount_minor"], 9_900);
    assert_eq!(c.number("SELECT count(*) FROM orders").await, orders);
    assert_eq!(
        c.number("SELECT count(*) FROM carts WHERE customer_id IS NOT NULL")
            .await,
        0,
        "the cart learns nothing about the account"
    );

    let (status, _) = c.fill(&grant, Some(&shop_cart), &view["seen"]).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the grant is spent");
    let (status, _) = c.exchange_at(&c.edge, &token).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the link is spent");
    assert_eq!(c.quantities(&shop_cart).await, c.both(4, 10));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_visitor_without_a_cart_gets_one(db: PgPool) {
    let c = setup(db, CheckoutMode::SameOrigin).await;
    let a = c.earlier_order(c.shop.cz, "CZK").await;
    let grant = c.granted(&a).await;
    let (_, view) = c.preview(&grant, None).await;
    let (status, filled) = c.fill(&grant, None, &view["seen"]).await;
    assert_eq!(status, StatusCode::OK, "{filled}");
    let cart = filled["cart_token"].as_str().unwrap();
    assert_eq!(c.quantities(cart).await, c.both(3, 10));
}

#[sqlx::test(migrations = "../../migrations")]
async fn pressing_twice_at_once_adds_once(db: PgPool) {
    let c = setup(db, CheckoutMode::SameOrigin).await;
    let a = c.earlier_order(c.shop.cz, "CZK").await;
    let shop_cart = c.shop_cart().await;
    let grant = c.granted(&a).await;
    let (_, view) = c.preview(&grant, Some(&shop_cart)).await;
    let press = || fill_call(&c.s, &c.edge, &grant, Some(&shop_cart), &view["seen"]);
    let ((one, _), (two, _)) = tokio::join!(press(), press());
    let mut answers = [one, two];
    answers.sort();
    assert_eq!(answers, [StatusCode::OK, StatusCode::NOT_FOUND]);
    assert_eq!(c.quantities(&shop_cart).await, c.both(4, 10));
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_the_customer_of_the_order_gets_a_link(db: PgPool) {
    let c = setup(db, CheckoutMode::SameOrigin).await;
    let a = c.earlier_order(c.shop.cz, "CZK").await;
    let (petr, _) = c.signed_in("petr@example.test").await;
    let (status, _) = c.ask(&c.edge, Some(&petr), a.order).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another customer");
    let (status, _) = c.ask(&c.edge, None, a.order).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "signed out");

    let other = testkit::storefront::shop(&c.runtime, "other").await;
    let elsewhere = Edge {
        token: other.token.clone(),
        market: other.cz,
        origin: other.origin.as_str().to_owned(),
    };
    let (status, _) = c.ask(&elsewhere, Some(&a.session), a.order).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "another shop");
    let (_, token) = c.link(&a).await;
    let (status, _, _) = elsewhere
        .call(Call::get(&format!("{PATH}?token={token}")))
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a link at another shop");
    let sk = Edge {
        market: c.shop.sk,
        origin: c.shop.sk_origin.as_str().to_owned(),
        ..c.edge.clone()
    };
    let (status, _, _) = sk
        .call(Call::get(&format!("{PATH}?token={token}")))
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a link at another market");

    let (status, _) = c.preview(&"f".repeat(64), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a made-up grant");
    c.sql(
        "UPDATE flow_restore_tokens SET expires_at = now() WHERE order_id = $1",
        a.order,
    )
    .await;
    let (status, _) = c.exchange_at(&c.edge, &token).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "an expired link");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_order_from_another_market_fills_this_markets_cart(db: PgPool) {
    let c = setup(db, CheckoutMode::SameOrigin).await;
    let a = c.earlier_order(c.shop.sk, "EUR").await;
    c.sql(
        "DELETE FROM price_intervals WHERE variant_id = $1
           AND price_list_id = (SELECT price_list_id FROM markets WHERE is_default)",
        c.shop.variants[1],
    )
    .await;
    let grant = c.granted(&a).await;
    let (_, view) = c.preview(&grant, None).await;
    assert_eq!(
        outcome(&view),
        [
            (3, 3, None),
            (20, 0, Some("not_sold")),
            (1, 0, Some("not_sold"))
        ]
    );
    let (status, filled) = c.fill(&grant, None, &view["seen"]).await;
    assert_eq!(status, StatusCode::OK, "{filled}");
    let cart = filled["cart_token"].as_str().unwrap();
    let (_, cart) = c.call(Call::get("/storefront/v1/cart"), cart).await;
    assert_eq!(cart["lines"][0]["unit_price"]["currency"], "CZK");
    assert_eq!(cart["lines"][0]["unit_price"]["amount_minor"], 12_900);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_change_after_the_page_was_read_is_shown_first(db: PgPool) {
    let c = setup(db, CheckoutMode::SameOrigin).await;
    let a = c.earlier_order(c.shop.cz, "CZK").await;
    let shop_cart = c.shop_cart().await;
    let grant = c.granted(&a).await;
    let (_, view) = c.preview(&grant, Some(&shop_cart)).await;
    c.stock(0, 2).await;
    c.stock(1, 0).await;
    let (status, body) = c.fill(&grant, Some(&shop_cart), &view["seen"]).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "goods_changed");
    assert_eq!(c.quantities(&shop_cart).await.len(), 1);

    let (_, view) = c.preview(&grant, Some(&shop_cart)).await;
    assert_eq!(
        outcome(&view),
        [
            (3, 1, Some("limited_stock")),
            (20, 0, Some("out_of_stock")),
            (1, 0, Some("not_sold"))
        ]
    );
    assert_eq!(view["lines"][0]["in_cart"], 1);
    let (status, body) = c.fill(&grant, Some(&shop_cart), &view["seen"]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        c.quantities(&shop_cart).await,
        [(c.shop.variants[0].to_string(), 2)]
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn any_change_of_what_the_page_says_is_shown_first(db: PgPool) {
    let c = setup(db, CheckoutMode::SameOrigin).await;
    let a = c.earlier_order(c.shop.cz, "CZK").await;
    let shop_cart = c.shop_cart().await;
    for (before, after, reason) in [
        (1, 0, "out_of_stock"),
        (2, 1, "limited_stock"),
        (0, 1, "limited_stock"),
    ] {
        c.stock(0, before).await;
        c.sql(
            "UPDATE cart_lines SET quantity = 2 WHERE tenant_id = $1",
            c.shop.tenant,
        )
        .await;
        let grant = c.granted(&a).await;
        let (_, view) = c.preview(&grant, Some(&shop_cart)).await;
        assert_eq!(view["lines"][0]["added"], 0, "{view}");
        c.stock(0, after).await;
        let (status, body) = c.fill(&grant, Some(&shop_cart), &view["seen"]).await;
        assert_eq!(status, StatusCode::CONFLICT, "{before} to {after}: {body}");
        let (_, view) = c.preview(&grant, Some(&shop_cart)).await;
        assert_eq!(outcome(&view)[0], (3, 0, Some(reason)));
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_grant_works_only_for_its_own_purpose(db: PgPool) {
    let c = setup(db, CheckoutMode::SameOrigin).await;
    let a = c.earlier_order(c.shop.cz, "CZK").await;
    let grant = c.granted(&a).await;
    let restore = "/storefront/v1/link-grants/restore-cart";
    let call = async |call: Call| c.edge.call(call).header(GRANT, &grant).send(&c.s).await;
    let (status, _, _) = call(Call::get(restore)).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "the address exists");
    let (status, body, _) = call(Call::post(restore, json!({}))).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, _) = c.preview(&grant, None).await;
    assert_eq!(status, StatusCode::OK, "the refusal does not spend it");
    c.sql(
        "UPDATE link_grants SET scope = 'restore_cart' WHERE tenant_id = $1",
        c.shop.tenant,
    )
    .await;
    let (status, _) = c.preview(&grant, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a grant to restore a cart");
}

#[sqlx::test(migrations = "../../migrations")]
async fn order_again_links_are_exported_and_erased_with_the_customer(db: PgPool) {
    let c = setup(db, CheckoutMode::SameOrigin).await;
    let a = c.earlier_order(c.shop.cz, "CZK").await;
    c.link(&a).await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    let export = commerce::privacy::access(&mut tx, "t", JANA).await.unwrap();
    let links = export["flow_restore_tokens"].as_array().unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0]["order_id"], json!(a.order));
    let request = commerce::privacy::ErasureRequest {
        email: JANA.into(),
        confirm_email: JANA.into(),
    };
    commerce::privacy::erase(&mut tx, "t", &request)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let links = c.number("SELECT count(*) FROM flow_restore_tokens").await;
    assert_eq!(links, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_order_with_nothing_left_to_sell_adds_nothing(db: PgPool) {
    let c = setup(db, CheckoutMode::SameOrigin).await;
    let a = c.earlier_order(c.shop.cz, "CZK").await;
    c.sql(
        "UPDATE products SET status = 'archived' WHERE id = $1",
        c.shop.product,
    )
    .await;
    let grant = c.granted(&a).await;
    let (_, view) = c.preview(&grant, None).await;
    assert!(
        outcome(&view)
            .iter()
            .all(|l| l.1 == 0 && l.2 == Some("not_sold")),
        "{view}"
    );
    let carts = c.number("SELECT count(*) FROM carts").await;
    let (status, body) = c.fill(&grant, None, &view["seen"]).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(c.number("SELECT count(*) FROM carts").await, carts);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_isolated_shop_fills_the_checkout_cart(db: PgPool) {
    let c = setup(db, CheckoutMode::Isolated).await;
    let a = c.earlier_order(c.shop.cz, "CZK").await;
    let (url, token) = c.link(&a).await;
    assert!(
        url.starts_with("http://checkout.shop.localhost:8080/order-again?token="),
        "{url}"
    );
    let (status, _) = c.exchange_at(&c.edge, &token).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "no grants on an isolated shop"
    );

    let uri = format!("{PATH}?token={token}");
    let fill = async |token: &str, cart: Option<&str>| {
        let uri = format!("{PATH}?token={token}");
        let with = |call| match cart {
            Some(cart) => c.edge.call(call).header("x-cart-token", cart),
            None => c.edge.call(call),
        };
        let (_, view, _) = with(Call::get(&uri)).send(&c.s).await;
        let (status, body, _) = with(Call::post(
            PATH,
            json!({ "token": token, "seen": view["seen"].as_str().unwrap_or("none") }),
        ))
        .send(&c.s)
        .await;
        (status, body)
    };
    let (status, view, _) = c.edge.call(Call::get(&uri)).send(&c.s).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(outcome(&view)[0], (3, 3, None));
    let (status, body) = fill(&token, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let checkout = body["cart_token"].as_str().unwrap().to_owned();
    assert_eq!(c.checkout(&checkout).await.0, StatusCode::OK);
    assert_eq!(c.quantities(&checkout).await, c.both(3, 10));
    let (status, _) = fill(&token, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the link is spent");

    let (_, token) = c.link(&a).await;
    let (status, body) = fill(&token, Some(&checkout)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["cart_token"], checkout.as_str());
    assert_eq!(c.quantities(&checkout).await, c.both(6, 10));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_link_asked_for_while_the_order_is_erased_is_refused(db: PgPool) {
    let c = setup(db, CheckoutMode::SameOrigin).await;
    let a = c.earlier_order(c.shop.cz, "CZK").await;
    c.sql(
        "UPDATE orders SET email = 'kontakt@example.test' WHERE id = $1",
        a.order,
    )
    .await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    let request = commerce::privacy::ErasureRequest {
        email: "kontakt@example.test".into(),
        confirm_email: "kontakt@example.test".into(),
    };
    commerce::privacy::erase(&mut tx, "t", &request)
        .await
        .unwrap();
    let ((status, body), ()) = tokio::join!(c.ask(&c.edge, Some(&a.session), a.order), async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        tx.commit().await.unwrap();
    });
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let links = c.number("SELECT count(*) FROM flow_restore_tokens").await;
    assert_eq!(links, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_closed_shop_hands_out_no_link_and_keeps_an_earlier_one(db: PgPool) {
    commerce::plans::set_billing_on(true);
    let c = setup(db, CheckoutMode::SameOrigin).await;
    let a = c.earlier_order(c.shop.cz, "CZK").await;
    let grant = c.granted(&a).await;
    let (_, view) = c.preview(&grant, None).await;

    testkit::closed(&c.runtime, c.shop.tenant).await;
    let (status, body) = c.ask(&c.edge, Some(&a.session), a.order).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("shop_closed"))
    );
    let (status, body) = c.fill(&grant, None, &view["seen"]).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("shop_closed"))
    );

    testkit::subscribed(&c.runtime, c.shop.tenant, "launch").await;
    let (status, body) = c.fill(&grant, None, &view["seen"]).await;
    assert!(status.is_success(), "{body}");
}
