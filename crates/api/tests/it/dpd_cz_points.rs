use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::Query;
use axum::http::StatusCode;
use axum::routing::get;
use commerce::carriers::Carriers;
use commerce::pickup_points::Timing;
use commerce::shipping::Carrier;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::gls_points::{self, code, payment};

pub(crate) const SHOP: &str = "CZ90001";
pub(crate) const SLOVAK: &str = "SK90001";
const BOX: &str = "CZ90002";
const NO_CASH: &str = "CZ90003";

pub(crate) struct Points {
    pub(crate) url: String,
    pub(crate) gate: gls_points::Gate,
    closed: Arc<Mutex<Vec<&'static str>>>,
    down: Arc<Mutex<bool>>,
}

fn listed(id: &str) -> Value {
    let (company, street, number, kind) = match id {
        SHOP => ("Vzorové květinářství", "Vzorová", "67/3", "pickup_point"),
        BOX => ("DPD Pickup Box", "Zkušební", "12", "dpd_box"),
        _ => ("Bez dobírky", "Vzorová", "5", "pickup_point"),
    };
    let country = if id == SLOVAK { 703 } else { 203 };
    let hours: Vec<_> = (1..=7)
        .map(|day| {
            json!({"day": day, "openMorning": "00:00", "closeMorning": "23:59",
                          "openAfternoon": "", "closeAfternoon": ""})
        })
        .collect();
    json!({"id": id, "company": company, "street": street, "house_number": number,
           "city": "Praha", "postcode": "11000", "country_id": country, "pickup_network_type": kind,
           "pickup_allowed": 1, "cod_allowed": u8::from(id != NO_CASH), "hours": hours})
}

impl Points {
    pub(crate) async fn start() -> Self {
        let gate = gls_points::Gate::default();
        let held = gate.clone();
        let closed = Arc::new(Mutex::new(Vec::new()));
        let down = Arc::new(Mutex::new(false));
        let (shut, off) = (closed.clone(), down.clone());
        let open = move || -> Result<Vec<Value>, StatusCode> {
            if *off.lock().unwrap() {
                return Err(StatusCode::BAD_GATEWAY);
            }
            let shut = shut.lock().unwrap();
            let ids = [SHOP, BOX, NO_CASH, SLOVAK];
            Ok(ids
                .into_iter()
                .filter(|id| !shut.contains(id))
                .map(listed)
                .collect())
        };
        let one = open.clone();
        let list = |Query(q): Query<HashMap<String, String>>| async move {
            let mut items = open()?;
            items.retain(|p| p["country_id"].as_u64() == q["country"].parse().ok());
            Ok::<_, StatusCode>(axum::Json(json!({"code": 200, "data": {"items": items}})))
        };
        let single = |Query(q): Query<HashMap<String, String>>| async move {
            held.pass().await;
            let mut items = one()?;
            let abroad = q.get("crossboarder").is_some_and(|c| c == "1");
            items.retain(|p| abroad || p["country_id"] == 203);
            let found = items.into_iter().find(|p| p["id"] == q["id"].as_str());
            Ok::<_, StatusCode>(axum::Json(match found {
                Some(point) => json!({"code": 200, "data": point}),
                None => json!({"code": 404, "message": "Parcel shop not found"}),
            }))
        };
        let router = axum::Router::new()
            .route("/get-all", get(list))
            .route("/GetParcelShopById", get(single));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self {
            url,
            gate,
            closed,
            down,
        }
    }

    pub(crate) fn listed_in(&self, carriers: Carriers) -> Carriers {
        carriers.with_dpd_cz_points(&self.url, Timing::dpd_cz())
    }

    pub(crate) fn closes(&self, id: &'static str) {
        self.closed.lock().unwrap().push(id);
    }

    pub(crate) fn fails(&self) {
        *self.down.lock().unwrap() = true;
    }
}

async fn setup(db: PgPool) -> (gls_points::Ctx, Points) {
    let mut c = gls_points::setup(db).await;
    let points = Points::start().await;
    let carriers = c.phone.s.carriers.take().unwrap();
    c.phone.s.carriers = Some(points.listed_in(carriers));
    let service = serde_json::from_value::<Carrier>(json!("dpd_cz_point"));
    let input = gls_points::method(c.phone.shop.cz, service.expect("a service of DPD"));
    let mut tx = platform::db::tenant_tx(&c.runtime, c.phone.shop.tenant)
        .await
        .unwrap();
    let method = commerce::shipping::create(&mut tx, "t", &input).await;
    c.point = method.unwrap().id;
    tx.commit().await.unwrap();
    (c, points)
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shopper_and_staff_order_to_a_point_of_dpd_without_a_phone(db: PgPool) {
    let (c, _points) = setup(db).await;
    let cart = c.cart(None).await;
    let view = c.view(&cart).await;
    let methods = view["shipping_methods"].as_array().unwrap();
    let dpd = methods.iter().find(|m| m["id"] == json!(c.point)).unwrap();
    assert_eq!(dpd["has_point_list"], true);
    assert_eq!(dpd["needs_pickup_point"], true);

    let asked = format!("method_id={}&country=CZ&q=praha", c.point);
    let (status, found) = c.search(&cart, &asked).await;
    assert_eq!(
        (status, &found["total"]),
        (StatusCode::OK, &json!(3)),
        "{found}"
    );
    let path = format!(
        "/admin/v1/orders/pickup-points?market_id={}&{asked}",
        c.phone.shop.cz
    );
    let (_, same, _) = c.phone.admin(crate::common::Call::get(&path)).await;
    assert_eq!(same, found, "staff see the same");

    let chose = c.choose(&cart, BOX).await;
    assert_eq!(chose.0, StatusCode::OK, "{}", chose.1);
    let paid = c.pay(&cart, "cod").await;
    assert_eq!(
        paid.0,
        StatusCode::OK,
        "a box takes cash paid online: {}",
        paid.1
    );
    let placed = c.place(&cart, "k").await;
    assert_eq!(placed.0, StatusCode::CREATED, "{}", placed.1);
    let stored = json!({"id": BOX, "name": "DPD Pickup Box", "street": "Zkušební 12",
        "city": "Praha", "zip": "11000", "country": "CZ", "takes_cash": true});
    assert_eq!(c.stored().await, stored, "DPD's words, not the browser's");

    let taken = c.take(&c.phone_order(BOX, "cod"), "p").await;
    assert_eq!(taken.0, StatusCode::CREATED, "{}", taken.1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_closed_point_of_dpd_is_refused_and_an_outage_costs_only_the_cash(db: PgPool) {
    let (c, points) = setup(db).await;
    let cart = c.cart(None).await;
    assert_eq!(
        code(&c.choose(&cart, "CZ1").await),
        (422, "pickup_point_gone")
    );
    let chose = c.choose(&cart, NO_CASH).await;
    assert_eq!(payment(&chose.1, "cod")["selectable"], false, "{}", chose.1);
    assert_eq!(
        code(&c.pay(&cart, "cod").await),
        (422, "cod_not_at_this_point")
    );

    c.choose(&cart, SHOP).await;
    assert_eq!(c.pay(&cart, "bank_transfer").await.0, StatusCode::OK);
    points.closes(SHOP);
    assert_eq!(code(&c.place(&cart, "k").await), (409, "pickup_point_gone"));
    let order = c.phone_order(SHOP, "bank_transfer");
    assert_eq!(code(&c.take(&order, "p").await), (422, "pickup_point_gone"));
    assert_eq!(c.orders().await, 0);

    points.fails();
    let chose = c.choose(&cart, BOX).await;
    assert_eq!(chose.0, StatusCode::OK, "{}", chose.1);
    assert_eq!(
        code(&c.pay(&cart, "cod").await),
        (422, "cod_not_at_this_point")
    );
    assert_eq!(c.place(&cart, "k").await.0, StatusCode::CREATED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_slovak_point_of_dpd_is_chosen_and_ordered(db: PgPool) {
    let (c, _points) = setup(db).await;
    c.delivers_to_slovakia_too().await;
    let cart = c.cart(None).await;
    let home = json!({"billing": {"name": "Jana Nováková", "street": "Dlhá 12",
                      "city": "Košice", "postal_code": "040 01", "country": "SK"}});
    assert_eq!(c.put(&cart, "addresses", home).await.0, StatusCode::OK);
    let mut point = gls_points::chosen(SLOVAK);
    point["country"] = json!("SK");
    let choice = json!({"method_id": c.point, "pickup_point": point});
    let slovak = c.put(&cart, "shipping", choice).await;
    assert_eq!(slovak.0, StatusCode::OK, "{}", slovak.1);
    assert_eq!(c.pay(&cart, "bank_transfer").await.0, StatusCode::OK);
    let placed = c.place(&cart, "k").await;
    assert_eq!(placed.0, StatusCode::CREATED, "{}", placed.1);
    let stored = c.stored().await;
    assert_eq!([&stored["id"], &stored["country"]], [SLOVAK, "SK"]);
}
