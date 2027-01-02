use super::*;

#[sqlx::test(migrations = "../../migrations")]
async fn a_closed_shop_refuses_a_start_and_an_open_checkout(db: PgPool) {
    commerce::plans::set_billing_on(true);
    let c = setup(db, CheckoutMode::SameOrigin).await;
    let shop_cart = c.shop_cart().await;
    let typed = json!({ "contact": { "email": "jana@example.cz" } });
    let checkout = c.started(&shop_cart, None).await;
    let checkout = c.rotated(&checkout, typed.clone()).await;

    testkit::closed(&c.runtime, c.shop.tenant).await;
    let (status, body) = c.start(&shop_cart, None).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("shop_closed"))
    );
    let (status, body) = c.checkout(&checkout).await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("shop_closed"))
    );
    let (status, text, replaced) = c.details(&checkout, typed).await;
    assert_eq!(
        (status, code(&text)),
        (StatusCode::CONFLICT, json!("shop_closed"))
    );
    assert_eq!(replaced, None, "the browser keeps its capability");

    testkit::subscribed(&c.runtime, c.shop.tenant, "launch").await;
    let (status, body) = c.checkout(&checkout).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["email"], "jana@example.cz");
}
