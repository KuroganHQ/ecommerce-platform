use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::StatusCode;
use axum::response::IntoResponse;
use commerce::carriers::Carriers;
use object_store::ObjectStoreExt;
use platform::crypto::SecretBox;
use serde_json::{Value, json};
use sha2::{Digest, Sha512};
use sqlx::PgPool;
use tokio::sync::Notify;

use crate::common::*;
use crate::{gls_points, manual_orders, order_edits};

const PREPARE: &str = "PrepareLabels";
const PRINT: &str = "GetPrintedLabels";
const DELETE: &str = "DeleteLabels";
const STATUSES: &str = "GetParcelStatuses";

#[derive(Clone)]
enum Next {
    Lost,
    Held(Arc<Notify>),
    Refused(i64),
}

#[derive(Default)]
struct Parcel {
    reference: String,
    number: Option<i64>,
}

#[derive(Default)]
struct Gls {
    parcels: BTreeMap<i64, Parcel>,
    next: HashMap<&'static str, Next>,
    calls: Vec<(String, Value)>,
    last_id: i64,
    statuses: Value,
}

impl Gls {
    fn answer(&mut self, method: &str, body: &Value) -> Value {
        let id = body["ParcelIdList"][0].as_i64().unwrap_or_default();
        let error = |code: i64| json!([{"ErrorCode": code, "ErrorDescription": "Jana Nováková"}]);
        match method {
            "GetDeliveryPoints" => json!({"ErrorCode": 0, "IsChanged": false, "Data": null}),
            PREPARE => {
                let parcel = &body["ParcelList"][0];
                if parcel["ClientNumber"] != 100_000_001 {
                    return json!({"ParcelInfoList": [], "PrepareLabelsError": error(27)});
                }
                if parcel["Content"].as_str().is_none_or(str::is_empty) {
                    return json!({"ParcelInfoList": [], "PrepareLabelsError": error(33)});
                }
                self.last_id += 1;
                let reference = parcel["ClientReference"].as_str().unwrap().to_owned();
                let info = json!({"ClientReference": reference, "ParcelId": self.last_id});
                let new = Parcel {
                    reference,
                    number: None,
                };
                self.parcels.insert(self.last_id, new);
                json!({"ParcelInfoList": [info], "PrepareLabelsError": []})
            }
            PRINT => match self.parcels.get_mut(&id) {
                None => json!({"Labels": null, "GetPrintedLabelsErrorList": error(4)}),
                Some(p) if p.number.is_some() => {
                    json!({"Labels": null, "GetPrintedLabelsErrorList": error(18)})
                }
                Some(p) => {
                    p.number = Some(50_000_000_000 + id);
                    json!({"Labels": format!("%PDF {id}").as_bytes(), "GetPrintedLabelsErrorList": [],
                           "PrintDataInfoList": [{"ParcelId": id, "ParcelNumber": p.number}]})
                }
            },
            DELETE => match self.parcels.remove(&id) {
                None => json!({"SuccessfullyDeletedList": [], "DeleteLabelsErrorList": error(4)}),
                Some(_) => json!({"SuccessfullyDeletedList": [{"ParcelId": id}],
                                  "DeleteLabelsErrorList": []}),
            },
            STATUSES => json!({"ParcelNumber": body["ParcelNumber"], "GetParcelStatusErrors": [],
                               "ParcelStatusList": self.statuses}),
            other => panic!("{other} is not a method we call"),
        }
    }
}

type Shared = Arc<Mutex<Gls>>;

async fn stand_in() -> (String, Shared) {
    let gls = Shared::default();
    let shared = gls.clone();
    let handler = move |axum::extract::Path((host, _service, method)): axum::extract::Path<(
        String,
        String,
        String,
    )>,
                        axum::Json(body): axum::Json<Value>| {
        let shared = shared.clone();
        async move {
            let password = json!(Sha512::digest(b"good-password").as_slice());
            if body["Username"] != "shop@example.test" || body["Password"] != password {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            let (answer, next) = {
                let mut gls = shared.lock().unwrap();
                gls.calls.push((format!("{host} {method}"), body.clone()));
                let next = gls.next.remove(method.as_str());
                if let Some(Next::Refused(code)) = next {
                    let list = match method.as_str() {
                        PREPARE => "PrepareLabelsError",
                        PRINT => "GetPrintedLabelsErrorList",
                        _ => "DeleteLabelsErrorList",
                    };
                    let error = json!([{"ErrorCode": code, "ErrorDescription": "Jana Nováková"}]);
                    return axum::Json(json!({ list: error })).into_response();
                }
                (gls.answer(&method, &body), next)
            };
            match next {
                Some(Next::Lost) => return StatusCode::BAD_GATEWAY.into_response(),
                Some(Next::Held(until)) => until.notified().await,
                _ => {}
            }
            axum::Json(answer).into_response()
        }
    };
    let router = axum::Router::new().route(
        "/{host}/{service}/json/{method}",
        axum::routing::post(handler),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (url, gls)
}

struct Ctx {
    db: PgPool,
    phone: manual_orders::Ctx,
    runtime: PgPool,
    owner: String,
    gls: Shared,
}

fn account() -> Value {
    json!({"country": "CZ", "client_number": "100000001", "username": "shop@example.test",
           "password": "good-password", "sender_label": "Demo"})
}

fn carriers(url: &str) -> Carriers {
    let key = Some(Arc::new(SecretBox::new(&[5; 32])));
    let gls = format!("{url}/COUNTRY");
    Carriers::new(
        url.into(),
        url.into(),
        url.into(),
        gls,
        url.into(),
        url.into(),
        key,
    )
    .unwrap()
}

async fn setup(db: PgPool) -> Ctx {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let mut phone = manual_orders::setup(db.clone()).await;
    let (url, gls) = stand_in().await;
    phone.s.carriers = Some(carriers(&url));
    testkit::staff(&runtime, phone.shop.tenant, "owner", "owner").await;
    Ctx {
        db,
        phone,
        runtime,
        owner: sign(&claims("owner")),
        gls,
    }
}

impl Ctx {
    async fn admin(&self, call: Call<'_>) -> (StatusCode, Value) {
        let call = call.token(&self.owner).tenant(self.phone.shop.tenant);
        let (status, body, _) = call.send(&self.phone.s).await;
        (status, body)
    }

    async fn ok(&self, call: Call<'_>) -> Value {
        let (status, body) = self.admin(call).await;
        assert!(status.is_success(), "{status} {body}");
        body
    }

    async fn save(&self, account: Value) -> Value {
        let body = json!({ "settings": account });
        self.ok(Call::put("/admin/v1/modules/gls/account", body))
            .await
    }

    async fn run(&self, sql: &'static str) {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.phone.shop.tenant)
            .await
            .unwrap();
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn company(&self) {
        self.ok(Call::put(
            "/admin/v1/legal-entity",
            json!({"company_name": "Demo s.r.o.", "company_id": "12345678", "street": "Krátká 7/2",
                   "city": "Brno", "postal_code": "602 00", "country": "CZ",
                   "email": "shop@example.test", "phone": "+420 700 000 000", "registry": "",
                   "returns_address": ""}),
        ))
        .await;
    }

    async fn order(&self, key: &str) -> (String, String) {
        let method = json!({"market_id": self.phone.shop.cz, "carrier": "gls_address",
                            "name_i18n": {"cs": "GLS"}, "price_minor": 9900, "cod_allowed": true});
        let method = self
            .ok(Call::post("/admin/v1/shipping-methods", method).key(key))
            .await;
        let mut order = self.phone.order("cod");
        order["shipping"] = json!({ "method_id": method["id"] });
        let (_, preview) = self.phone.preview(&order).await;
        let total = preview["checkout"]["totals"]["total"]["amount_minor"].as_i64();
        let (status, body, _) = self.phone.create(&order, total.unwrap(), key).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        self.run("UPDATE orders SET payment_method = 'bank_transfer'")
            .await;
        let id = body["order_id"].as_str().unwrap().to_owned();
        let path = format!("/admin/v1/orders/{id}/shipment");
        (id, path)
    }

    async fn ready(db: PgPool) -> (Self, String, String) {
        let c = setup(db).await;
        c.save(account()).await;
        let checked = c
            .ok(Call::post("/admin/v1/modules/gls/check", json!({})))
            .await;
        assert_eq!(checked["check"]["result"], "passed");
        c.ok(Call::put(
            "/admin/v1/modules/gls/enabled",
            json!({"enabled": true}),
        ))
        .await;
        c.company().await;
        let (id, path) = c.order("first").await;
        (c, id, path)
    }

    async fn label(&self, path: &str) -> (StatusCode, Value) {
        self.admin(Call::post(path, json!({}))).await
    }

    fn next(&self, method: &'static str, next: Next) {
        self.gls.lock().unwrap().next.insert(method, next);
    }

    fn calls(&self, method: &str) -> usize {
        let gls = self.gls.lock().unwrap();
        gls.calls
            .iter()
            .filter(|(m, _)| m.ends_with(method))
            .count()
    }

    async fn until_called(&self, method: &str, times: usize) {
        for _ in 0..200 {
            if self.calls(method) >= times {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{method} was not called {times} times");
    }

    async fn told(&self, id: &str) -> String {
        let order = self.ok(Call::get(&format!("/admin/v1/orders/{id}"))).await;
        let last = order["shipments"].as_array().unwrap().last().unwrap();
        let word = |key: &str| last[key].as_str().unwrap_or("-").to_owned();
        [word("status"), word("carrier_status"), word("carrier_ref")].join(" ")
    }

    async fn until_waiting(&self, times: i64) {
        for _ in 0..200 {
            let waiting: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_stat_activity
                 WHERE datname = current_database() AND wait_event_type = 'Lock'",
            )
            .fetch_one(&self.db)
            .await
            .unwrap();
            if waiting >= times {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{times} are not waiting for a lock");
    }

    async fn one_label_and_its_parcel(&self, id: &str) -> Value {
        let detail = self.ok(Call::get(&format!("/admin/v1/orders/{id}"))).await;
        let live: Vec<_> = detail["shipments"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["status"] != "cancelled")
            .cloned()
            .collect();
        assert_eq!(live.len(), 1, "{detail}");
        assert_eq!(live[0]["status"], "label_created");
        let printed: Vec<_> = {
            let gls = self.gls.lock().unwrap();
            let printed = gls.parcels.iter().filter(|(_, p)| p.number.is_some());
            printed
                .map(|(id, p)| {
                    let order = detail["order"]["number"].to_string();
                    assert!(p.reference.starts_with(order.trim_matches('"')));
                    (id.to_string(), p.number.unwrap().to_string())
                })
                .collect()
        };
        assert_eq!(printed.len(), 1, "one parcel at GLS");
        assert_eq!(live[0]["carrier_ref"], json!(printed[0].0));
        assert_eq!(live[0]["tracking_number"], json!(printed[0].1));
        let key: String = {
            let mut tx = platform::db::tenant_tx(&self.runtime, self.phone.shop.tenant)
                .await
                .unwrap();
            sqlx::query_scalar("SELECT label_key FROM shipments WHERE status = 'label_created'")
                .fetch_one(&mut *tx)
                .await
                .unwrap()
        };
        let stored = self.phone.s.storage.private.get(&key.into()).await.unwrap();
        assert_eq!(
            stored.bytes().await.unwrap(),
            format!("%PDF {}", printed[0].0),
            "the stored PDF is of that parcel"
        );
        live[0].clone()
    }
}

fn code(answer: &(StatusCode, Value)) -> (u16, &str) {
    let (status, body) = answer;
    (status.as_u16(), body["code"].as_str().unwrap_or_default())
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shop_sets_gls_up_checks_it_and_ships_to_an_address(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    let list = c.ok(Call::get("/admin/v1/modules")).await;
    let items = list["items"].as_array().unwrap();
    let gls = items.iter().find(|m| m["key"] == "gls").unwrap();
    assert_eq!(gls["services"], json!(["gls_address", "gls_point"]));
    assert_eq!(gls["countries"], json!(["CZ", "SK", "HU"]));
    assert_eq!(gls["fields"][0]["kind"], "country");
    let mut shown = account();
    shown.as_object_mut().unwrap().remove("password");
    assert_eq!(gls["settings"], shown);
    assert!(!list.to_string().contains("good-password"));

    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    let live = c.one_label_and_its_parcel(&id).await;
    assert_eq!(
        live["tracking_url"],
        "https://gls-group.com/CZ/cs/sledovani-zasilek/?match=50000000001"
    );
    let gls = c.gls.lock().unwrap();
    let (method, sent) = gls
        .calls
        .iter()
        .find(|(m, _)| m.ends_with(PREPARE))
        .unwrap();
    assert_eq!(
        method, "cz PrepareLabels",
        "the host of the account's country"
    );
    let parcel = &sent["ParcelList"][0];
    assert_eq!(parcel["PickupAddress"]["Name"], "Demo");
    assert_eq!(parcel["PickupAddress"]["Street"], "Krátká");
    assert_eq!(parcel["PickupAddress"]["HouseNumber"], "7");
    assert_eq!(parcel["PickupAddress"]["HouseNumberInfo"], "/2");
    assert_eq!(parcel["DeliveryAddress"]["Name"], "Jana Nováková");
    assert_eq!(parcel["DeliveryAddress"]["HouseNumber"], "12");
    assert_eq!(parcel["ServiceList"], json!([]));
    assert!(parcel["CODAmount"].is_null());
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_check_tells_a_refused_login_from_a_silent_gls(db: PgPool) {
    let mut c = setup(db).await;
    let check = || Call::post("/admin/v1/modules/gls/check", json!({}));
    let mut wrong = account();
    wrong["password"] = json!("wrong-password");
    c.save(wrong).await;
    assert_eq!(c.ok(check()).await["check"]["result"], "refused");
    c.save(account()).await;
    assert_eq!(c.ok(check()).await["check"]["result"], "passed");
    let nowhere = || "http://127.0.0.1:1".to_owned();
    let secrets = Some(Arc::new(SecretBox::new(&[5; 32])));
    c.phone.s.carriers = Some(
        commerce::carriers::Carriers::new(
            nowhere(),
            nowhere(),
            nowhere(),
            nowhere(),
            nowhere(),
            nowhere(),
            secrets,
        )
        .unwrap(),
    );
    assert_eq!(c.ok(check()).await["check"]["result"], "unreachable");
    for (field, value) in [
        ("country", "PL"),
        ("client_number", "12a"),
        ("username", ""),
        ("password", " "),
    ] {
        let mut account = account();
        account[field] = json!(value);
        if field == "password" {
            c.ok(Call::delete("/admin/v1/modules/gls/account")).await;
        }
        let body = json!({ "settings": account });
        let answer = c
            .admin(Call::put("/admin/v1/modules/gls/account", body))
            .await;
        assert_eq!(code(&answer), (422, "invalid_carrier_account"), "{field}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn what_gls_cannot_take_is_refused_and_can_be_put_right(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.run("UPDATE legal_entities SET data = data - 'city'")
        .await;
    assert_eq!(code(&c.label(&path).await), (422, "sender_address_missing"));
    c.company().await;
    c.run("UPDATE order_addresses SET country = 'AT'").await;
    assert_eq!(code(&c.label(&path).await), (422, "carrier_rejected"));
    c.run("UPDATE order_addresses SET country = 'CZ'").await;
    assert_eq!(c.calls(PREPARE), 0, "nothing of that reached GLS");

    c.next(PREPARE, Next::Refused(13));
    let refused = c.label(&path).await;
    assert_eq!(code(&refused), (422, "parcel_address_refused"));
    assert!(
        !refused.1.to_string().contains("Nováková"),
        "the text of GLS may name the customer"
    );
    assert_eq!(c.label(&path).await.0, StatusCode::CREATED);
    c.one_label_and_its_parcel(&id).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_lost_answer_never_leaves_two_labels_or_a_dead_one(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    for method in [PREPARE, PRINT, DELETE] {
        c.next(method, Next::Lost);
        assert_eq!(code(&c.label(&path).await), (409, "label_not_loaded"));
    }
    let detail = c.ok(Call::get(&format!("/admin/v1/orders/{id}"))).await;
    assert_eq!(detail["actions"]["create_label"], true);
    assert_eq!(detail["shipments"][0]["carrier_status"], "label_not_loaded");
    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    c.one_label_and_its_parcel(&id).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_label_gls_will_not_give_back_is_never_doubled(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.next(PRINT, Next::Lost);
    c.label(&path).await;
    c.next(DELETE, Next::Refused(6));
    let stuck = c.label(&path).await;
    assert_eq!(code(&stuck), (409, "label_lost_at_carrier"));
    assert_eq!(stuck.1["field"], "1", "the parcel to delete");
    assert_eq!(c.told(&id).await, "creating label_lost_at_carrier 1");
    c.next(DELETE, Next::Refused(6));
    let many = json!({"kind": "labels", "order_ids": [id]});
    let many = c.ok(Call::post("/admin/v1/documents", many)).await;
    let failure = &many["failures"][0];
    assert_eq!(failure["code"], "label_lost_at_carrier");
    assert_eq!(failure["field"], "1");
    assert_eq!(c.calls(PREPARE), 1, "no second parcel on a guess");
    c.next(DELETE, Next::Refused(6));
    let cancelled = c.admin(Call::delete(&path)).await;
    assert_eq!(code(&cancelled), (409, "parcel_left_at_carrier"));
    assert_eq!(cancelled.1["field"], "1");
    assert_eq!(c.told(&id).await, "cancelled parcel_left_at_carrier 1");
    let again = c.label(&path).await;
    assert_eq!(again.0, StatusCode::CREATED, "{}", again.1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn one_run_at_a_time_works_on_a_label(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    let gate = Arc::new(Notify::new());
    c.next(PRINT, Next::Held(gate.clone()));
    let others = async {
        c.until_called(PRINT, 1).await;
        let second = c.label(&path).await;
        let many = json!({"kind": "labels", "order_ids": [id]});
        let many = c.ok(Call::post("/admin/v1/documents", many)).await;
        gate.notify_one();
        (second, many)
    };
    let (first, (second, many)) = tokio::join!(c.label(&path), others);
    assert_eq!(first.0, StatusCode::CREATED, "{}", first.1);
    assert_eq!(code(&second), (409, "label_in_progress"));
    assert_eq!(many["failures"][0]["order_id"], json!(id));
    assert_eq!((c.calls(PRINT), c.calls(DELETE)), (1, 0));
    c.one_label_and_its_parcel(&id).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_run_that_lost_its_claim_stores_nothing(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    let [first_print, delete, second_print] = [(); 3].map(|()| Arc::new(Notify::new()));
    c.next(PRINT, Next::Held(first_print.clone()));
    let later = async {
        c.until_called(PRINT, 1).await;
        c.run("UPDATE shipments SET updated_at = updated_at - interval '61 seconds'")
            .await;
        c.next(DELETE, Next::Held(delete.clone()));
        let release = async {
            c.until_called(DELETE, 1).await;
            c.next(PRINT, Next::Held(second_print.clone()));
            delete.notify_one();
            c.until_called(PRINT, 3).await;
            first_print.notify_one();
        };
        tokio::join!(c.label(&path), release).0
    };
    let first = async {
        let answer = c.label(&path).await;
        second_print.notify_one();
        answer
    };
    let (first, second) = tokio::join!(first, later);
    assert_eq!(code(&first).0, 409, "{}", first.1);
    assert_eq!(second.0, StatusCode::CREATED, "{}", second.1);
    c.one_label_and_its_parcel(&id).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn cancelling_takes_the_parcel_back_at_gls(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.label(&path).await;
    c.ok(Call::delete(&path)).await;
    assert!(c.gls.lock().unwrap().parcels.is_empty());

    let gate = Arc::new(Notify::new());
    c.next(PRINT, Next::Held(gate.clone()));
    let cancel = async {
        c.until_called(PRINT, 2).await;
        c.next(DELETE, Next::Lost);
        let cancelled = c.admin(Call::delete(&path)).await;
        gate.notify_one();
        cancelled
    };
    let (made, cancelled) = tokio::join!(c.label(&path), cancel);
    assert_eq!(code(&cancelled), (409, "parcel_left_at_carrier"));
    assert_eq!(code(&made), (409, "label_cancelled"));
    assert!(c.gls.lock().unwrap().parcels.is_empty(), "taken back");
    assert_eq!(c.told(&id).await, "cancelled - 2", "nothing left to do");
    let detail = c.ok(Call::get(&format!("/admin/v1/orders/{id}"))).await;
    assert_eq!(detail["actions"]["create_label"], true);

    c.label(&path).await;
    c.one_label_and_its_parcel(&id).await;
    c.run("UPDATE orders SET payment_method = 'cod'").await;
    let cancel = format!("/admin/v1/orders/{id}/cancel");
    c.ok(Call::post(&cancel, json!({}))).await;
    assert!(c.gls.lock().unwrap().parcels.is_empty(), "with its order");
}

#[sqlx::test(migrations = "../../migrations")]
async fn gls_is_not_sold_where_it_does_not_deliver(db: PgPool) {
    let (c, _, _) = Ctx::ready(db).await;
    c.run("UPDATE markets SET country_codes = '{CZ,AT}'").await;
    let methods = c.ok(Call::get("/admin/v1/shipping-methods")).await;
    let methods = methods["items"].as_array().unwrap();
    let gls = methods.iter().find(|m| m["carrier"] == "gls_address");
    let mut order = c.phone.order("cod");
    order["shipping"] = json!({"method_id": gls.unwrap()["id"]});
    let offers = |checkout: &Value| checkout.to_string().contains("gls_address");
    let (_, home) = c.phone.preview(&order).await;
    assert!(offers(&home), "{home}");
    let total = home["checkout"]["totals"]["total"]["amount_minor"].as_i64();

    order["addresses"]["billing"]["country"] = json!("AT");
    order["addresses"]["billing"]["postal_code"] = json!("1010");
    let (_, abroad) = c.phone.preview(&order).await;
    assert!(!offers(&abroad), "{abroad}");
    let (status, body, _) = c.phone.create(&order, total.unwrap(), "abroad").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn cash_is_sold_only_where_gls_collects_the_money_of_the_market(db: PgPool) {
    let (c, _, _) = Ctx::ready(db).await;
    c.run("UPDATE markets SET country_codes = '{CZ,SK}'").await;
    let list = c.ok(Call::get("/admin/v1/shipping-methods")).await;
    let list = list["items"].as_array().unwrap();
    let gls = list.iter().find(|m| m["carrier"] == "gls_address").unwrap();
    let to = |country: &str| {
        let mut order = c.phone.order("cod");
        order["shipping"] = json!({"method_id": gls["id"]});
        order["addresses"]["billing"]["country"] = json!(country);
        order
    };
    let mut totals = Vec::new();
    for (country, sold) in [("CZ", true), ("SK", false)] {
        let mut order = to(country);
        order.as_object_mut().unwrap().remove("payment");
        let (status, shown) = c.phone.preview(&order).await;
        assert_eq!(status, StatusCode::OK, "{shown}");
        let checkout = &shown["checkout"];
        for m in checkout["shipping_methods"].as_array().unwrap() {
            let expected = sold || m["carrier"] != "gls_address";
            assert_eq!(m["cod_allowed"], expected, "{country}: {m}");
        }
        let ways = checkout["payment_methods"].as_array().unwrap();
        let cod = ways.iter().find(|p| p["kind"] == "cod").unwrap();
        assert_eq!(cod["selectable"], sold, "{country}");
        totals.push(
            checkout["totals"]["total"]["amount_minor"]
                .as_i64()
                .unwrap(),
        );
    }
    let (status, body, _) = c.phone.create(&to("SK"), totals[1], "slovak").await;
    assert_eq!(code(&(status, body)), (422, "cod_not_allowed"));
    let (status, body, _) = c.phone.create(&to("CZ"), totals[0], "czech").await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_label_finished_while_its_order_is_cancelled_is_taken_back(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    let gate = Arc::new(Notify::new());
    c.next(PREPARE, Next::Held(gate.clone()));
    let cancel = async {
        c.until_called(PREPARE, 1).await;
        c.run("UPDATE orders SET payment_method = 'cod'").await;
        let mut busy = platform::db::tenant_tx(&c.runtime, c.phone.shop.tenant)
            .await
            .unwrap();
        sqlx::query("SELECT 1 FROM orders FOR UPDATE")
            .execute(&mut *busy)
            .await
            .unwrap();
        let release = async {
            c.until_waiting(1).await;
            gate.notify_one();
            c.until_waiting(2).await;
            busy.commit().await.unwrap();
        };
        let cancel = format!("/admin/v1/orders/{id}/cancel");
        let call = Call::post(&cancel, json!({}));
        tokio::join!(c.admin(call), release).0
    };
    let (made, cancelled) = tokio::join!(c.label(&path), cancel);
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    assert_eq!(cancelled.0, StatusCode::OK, "{}", cancelled.1);
    assert!(c.gls.lock().unwrap().parcels.is_empty(), "taken back");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_parcel_that_stays_at_gls_is_always_told(db: PgPool) {
    let (c, _, path) = Ctx::ready(db).await;
    let gate = Arc::new(Notify::new());
    c.next(PRINT, Next::Held(gate.clone()));
    let cancel = async {
        c.until_called(PRINT, 1).await;
        c.next(DELETE, Next::Refused(6));
        let cancelled = c.admin(Call::delete(&path)).await;
        c.next(DELETE, Next::Refused(6));
        gate.notify_one();
        cancelled
    };
    let (made, cancelled) = tokio::join!(c.label(&path), cancel);
    assert_eq!(code(&cancelled), (409, "parcel_left_at_carrier"));
    assert_eq!(code(&made), (409, "parcel_left_at_carrier"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_label_cancelled_without_the_account_tells_of_its_parcel(db: PgPool) {
    let (c, _, path) = Ctx::ready(db).await;
    c.label(&path).await;
    c.ok(Call::delete("/admin/v1/modules/gls/account")).await;
    let cancelled = c.admin(Call::delete(&path)).await;
    assert_eq!(code(&cancelled), (409, "parcel_left_at_carrier"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_parcel_goes_back_even_when_the_refund_is_refused(db: PgPool) {
    let mut c = order_edits::setup(db).await;
    let (url, gls) = stand_in().await;
    c.pay.s.carriers = Some(carriers(&url));
    let settings = json!({ "settings": account() });
    let save = Call::put("/admin/v1/modules/gls/account", settings);
    let (status, body) = c.pay.admin(save, &c.pay.owner).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let id = c.sell("stripe").await;
    c.issue(id).await;
    let parcel =
        "INSERT INTO shipments (tenant_id, order_id, carrier, status, carrier_ref, created_by)
         SELECT tenant_id, id, 'gls_address', 'creating', '7', 't' FROM orders WHERE id = $1";
    c.sql(parcel, id).await;
    gls.lock().unwrap().parcels.insert(7, Parcel::default());
    *c.stripe.refunds_are.lock().unwrap() = "failed";
    assert_eq!(code(&c.cancel(id).await), (409, "refund_rejected"));
    assert!(gls.lock().unwrap().parcels.is_empty(), "taken back");

    let id = c.sell("stripe").await;
    c.issue(id).await;
    c.sql(parcel, id).await;
    *c.stripe.refunds_are.lock().unwrap() = "failed";
    gls.lock().unwrap().next.insert(DELETE, Next::Refused(6));
    assert_eq!(code(&c.cancel(id).await), (409, "refund_rejected"));
    let kept = c.order(id).await["shipments"][0].clone();
    assert_eq!(kept["carrier_status"], "parcel_left_at_carrier");
    assert_eq!(kept["carrier_ref"], "7");
}

impl Ctx {
    async fn between(&self, call: Call<'_>, change: &'static str) -> (StatusCode, Value) {
        let mut busy = platform::db::tenant_tx(&self.runtime, self.phone.shop.tenant)
            .await
            .unwrap();
        let lock = "SELECT 1 FROM shipments WHERE status = 'creating' FOR UPDATE";
        sqlx::query(lock).execute(&mut *busy).await.unwrap();
        let change = async {
            self.until_waiting(1).await;
            sqlx::query(change).execute(&mut *busy).await.unwrap();
            busy.commit().await.unwrap();
        };
        tokio::join!(self.admin(call), change).0
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_second_run_takes_over_the_parcel_the_first_one_left(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    let gate = Arc::new(Notify::new());
    c.next(PREPARE, Next::Held(gate.clone()));
    let second = async {
        c.until_called(PREPARE, 1).await;
        c.gls.lock().unwrap().parcels.get_mut(&1).unwrap().number = Some(50_000_000_001);
        c.run("UPDATE shipments SET updated_at = updated_at - interval '61 seconds'")
            .await;
        let left = "UPDATE shipments SET carrier_ref = '1', carrier_status = 'label_not_loaded'";
        let made = c.between(Call::post(&path, json!({})), left).await;
        gate.notify_one();
        made
    };
    let (first, second) = tokio::join!(c.label(&path), second);
    assert_eq!(code(&first), (409, "label_in_progress"));
    assert_eq!(second.0, StatusCode::CREATED, "{}", second.1);
    c.one_label_and_its_parcel(&id).await;
    assert_eq!(c.gls.lock().unwrap().parcels.len(), 1, "the first is gone");
}

#[sqlx::test(migrations = "../../migrations")]
async fn cancelling_takes_back_a_parcel_noted_at_the_last_moment(db: PgPool) {
    let (c, _, path) = Ctx::ready(db).await;
    c.run(
        "INSERT INTO shipments (tenant_id, order_id, carrier, status, created_by)
         SELECT tenant_id, id, 'gls_address', 'creating', 't' FROM orders",
    )
    .await;
    c.gls.lock().unwrap().parcels.insert(1, Parcel::default());
    let noted = "UPDATE shipments SET carrier_ref = '1'";
    let cancelled = c.between(Call::delete(&path), noted).await;
    assert_eq!(cancelled.0, StatusCode::NO_CONTENT, "{}", cancelled.1);
    assert!(c.gls.lock().unwrap().parcels.is_empty(), "taken back");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_parcel_known_only_after_the_cancellation_is_named(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    let gate = Arc::new(Notify::new());
    c.next(PREPARE, Next::Held(gate.clone()));
    let cancel = async {
        c.until_called(PREPARE, 1).await;
        c.ok(Call::delete(&path)).await;
        c.next(DELETE, Next::Refused(6));
        gate.notify_one();
    };
    let (made, ()) = tokio::join!(c.label(&path), cancel);
    assert_eq!(code(&made), (409, "parcel_left_at_carrier"));
    assert_eq!(c.told(&id).await, "cancelled parcel_left_at_carrier 1");
}

impl Ctx {
    async fn track(&self, statuses: Value) -> Value {
        self.gls.lock().unwrap().statuses = statuses;
        self.run("UPDATE shipments SET tracked_at = NULL").await;
        let s = &self.phone.s;
        commerce::fulfillment::track_due(
            &self.runtime,
            s.carriers.as_ref().unwrap(),
            &s.public_urls,
            10,
        )
        .await
        .unwrap();
        let orders = self.ok(Call::get("/admin/v1/orders")).await;
        let id = orders["items"][0]["id"].as_str().unwrap().to_owned();
        self.ok(Call::get(&format!("/admin/v1/orders/{id}"))).await
    }
}

fn status(at: i64, code: &str, text: &str) -> Value {
    json!({"StatusDate": format!("/Date({at}000+0100)/"), "StatusCode": code,
           "StatusDescription": text, "StatusInfo": "Jana Nováková", "DepotCity": "Praha"})
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_parcel_moves_by_its_latest_status_at_gls(db: PgPool) {
    let (c, _, path) = Ctx::ready(db).await;
    c.label(&path).await;
    let entered = status(1_798_000_000, "51", "Data vložena");
    let handed = status(1_798_000_100, "1", "Předáno GLS");
    let done = status(1_798_000_200, "05", "Doručeno");
    let order = c.track(json!([entered])).await;
    assert_eq!(order["order"]["fulfillment_status"], "label_created");
    let order = c.track(json!([handed, entered])).await;
    assert_eq!(order["order"]["fulfillment_status"], "shipped");
    assert_eq!(order["shipments"][0]["carrier_status"], "1 Předáno GLS");
    let order = c.track(json!([entered, done, handed])).await;
    assert_eq!(order["order"]["fulfillment_status"], "delivered");
    assert!(!order["shipments"].to_string().contains("Nováková"));
    let gls = c.gls.lock().unwrap();
    let (method, asked) = gls.calls.last().unwrap();
    assert_eq!(method, "cz GetParcelStatuses");
    assert_eq!(asked["ParcelNumber"], 50_000_000_001_i64);
    assert_eq!(asked["LanguageIsoCode"], "CS");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_parcel_gls_sends_back_is_told_to_staff_once(db: PgPool) {
    let (c, _, path) = Ctx::ready(db).await;
    c.label(&path).await;
    c.track(json!([status(1_798_000_000, "1", "Handed over")]))
        .await;
    let back = json!([status(1_798_000_100, "23", "Returned to sender")]);
    c.track(back.clone()).await;
    let order = c.track(back).await;
    assert_eq!(order["order"]["fulfillment_status"], "shipped");
    let told = order.to_string().matches("\"carrier_exception\"").count();
    assert_eq!(told, 1, "{order}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_returned_parcel_delivered_to_the_sender_is_not_delivered(db: PgPool) {
    let (c, _, path) = Ctx::ready(db).await;
    c.run("UPDATE orders SET payment_method = 'cod'").await;
    c.label(&path).await;
    let handed = status(1_798_000_000, "1", "Předáno GLS");
    c.track(json!([handed])).await;
    let back = status(1_798_000_100, "23", "Vráceno odesílateli");
    let left = status(1_798_000_200, "2", "Opustilo depo");
    let home = status(1_798_000_300, "5", "Doručeno");
    for list in [
        json!([home, left, back, handed]),
        json!([handed, back, left]),
    ] {
        let order = c.track(list).await;
        assert_eq!(order["order"]["fulfillment_status"], "shipped");
        assert_eq!(order["order"]["payment"]["status"], "unpaid");
        assert_eq!(
            order["shipments"][0]["carrier_status"],
            "23 Vráceno odesílateli"
        );
        let told = order.to_string().matches("\"carrier_exception\"").count();
        assert_eq!(told, 1, "{order}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_status_that_comes_after_the_cancellation_wipes_no_note(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.label(&path).await;
    let gate = Arc::new(Notify::new());
    c.next(STATUSES, Next::Held(gate.clone()));
    let cancel = async {
        c.until_called(STATUSES, 1).await;
        c.next(DELETE, Next::Refused(6));
        let cancelled = c.admin(Call::delete(&path)).await;
        assert_eq!(code(&cancelled), (409, "parcel_left_at_carrier"));
        gate.notify_one();
    };
    let back = json!([status(1_798_000_000, "23", "Returned to sender")]);
    let (order, ()) = tokio::join!(c.track(back), cancel);
    assert_eq!(c.told(&id).await, "cancelled parcel_left_at_carrier 1");
    assert!(!order.to_string().contains("\"carrier_exception\""));
}

#[sqlx::test(migrations = "../../migrations")]
async fn gls_collects_cash_up_to_its_limit(db: PgPool) {
    let (c, _, path) = Ctx::ready(db).await;
    c.run("UPDATE orders SET payment_method = 'cod', total_minor = 6000100")
        .await;
    let over = c.label(&path).await;
    assert_eq!(code(&over), (422, "cod_over_limit"));
    assert_eq!(over.1["field"], "60 000 CZK");
    c.run("UPDATE orders SET total_minor = 100000, currency = 'EUR'")
        .await;
    assert_eq!(code(&c.label(&path).await), (422, "cod_currency_refused"));
    assert_eq!(c.calls(PREPARE), 0, "nothing of that reached GLS");
    c.run("UPDATE orders SET total_minor = 6000000, currency = 'CZK'")
        .await;
    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    let gls = c.gls.lock().unwrap();
    let parcel = &gls
        .calls
        .iter()
        .find(|(m, _)| m.ends_with(PREPARE))
        .unwrap()
        .1["ParcelList"][0];
    assert_eq!(parcel["CODAmount"].as_f64(), Some(60_000.0));
    assert_eq!(parcel["CODCurrency"], "CZK");
    assert_eq!(parcel["CODReference"], parcel["Content"]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_courier_asks_no_cash_for_an_order_paid_in_the_shop(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.run("UPDATE orders SET payment_method = 'cod'").await;
    let asked = async || {
        let made = c.label(&path).await;
        assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
        c.ok(Call::delete(&path)).await;
        let gls = c.gls.lock().unwrap();
        let mut sent = gls.calls.iter().filter(|(m, _)| m.ends_with(PREPARE));
        let parcel = &sent.next_back().unwrap().1["ParcelList"][0];
        ["CODAmount", "CODCurrency", "CODReference"].map(|key| !parcel[key].is_null())
    };
    assert_eq!(asked().await, [true; 3], "still owed");
    let paid = json!({"tender": "cash", "collector": "merchant"});
    c.ok(Call::post(
        &format!("/admin/v1/orders/{id}/cod/collect"),
        paid,
    ))
    .await;
    assert_eq!(asked().await, [false; 3], "paid");
    c.run("UPDATE orders SET payment_status = 'partially_refunded'")
        .await;
    assert_eq!(asked().await, [false; 3], "partly paid back");
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_can_tell_what_gls_wants_corrected(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    for (number, told, field) in [
        (13, "parcel_address_refused", None),
        (14, "carrier_login_refused", None),
        (23, "parcel_address_refused", None),
        (27, "client_number_refused", None),
        (31, "carrier_too_busy", None),
        (48, "cod_currency_refused", None),
        (39, "carrier_refused", Some("39")),
    ] {
        c.next(PREPARE, Next::Refused(number));
        let refused = c.label(&path).await;
        assert_eq!(code(&refused), (422, told));
        assert_eq!(refused.1["field"].as_str(), field);
        assert!(!refused.1.to_string().contains("Nováková"));
        let detail = c.ok(Call::get(&format!("/admin/v1/orders/{id}"))).await;
        let shown = detail["shipments"].as_array().unwrap().last().unwrap();
        let kept = [Some(told), field].into_iter().flatten();
        assert_eq!(shown["carrier_status"], kept.collect::<Vec<_>>().join(":"));
    }
}

impl Ctx {
    async fn point_order(&mut self, payment: &str) -> (gls_points::Gls, String) {
        let points = gls_points::Gls::start().await;
        let carriers = self.phone.s.carriers.take().unwrap();
        self.phone.s.carriers = Some(points.listed_in(carriers));
        let method = json!({"market_id": self.phone.shop.cz, "carrier": "gls_point",
                            "name_i18n": {"cs": "GLS"}, "price_minor": 7900, "cod_allowed": true});
        let method = self
            .ok(Call::post("/admin/v1/shipping-methods", method).key("point"))
            .await;
        let mut order = self.phone.order("cod");
        order["shipping"] = json!({"method_id": method["id"],
                                   "pickup_point": gls_points::chosen(gls_points::SHOP)});
        let (_, preview) = self.phone.preview(&order).await;
        let total = preview["checkout"]["totals"]["total"]["amount_minor"].as_i64();
        let (status, body, _) = self.phone.create(&order, total.unwrap(), "point").await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        if payment != "cod" {
            self.run("UPDATE orders SET payment_method = 'bank_transfer'")
                .await;
        }
        let id = body["order_id"].as_str().unwrap();
        (points, format!("/admin/v1/orders/{id}/shipment"))
    }

    fn prepared(&self) -> Value {
        let gls = self.gls.lock().unwrap();
        let last = gls.calls.iter().rfind(|(m, _)| m.ends_with(PREPARE));
        last.unwrap().1["ParcelList"][0].clone()
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_label_goes_to_the_pickup_point(db: PgPool) {
    let (mut c, _, home) = Ctx::ready(db).await;
    assert_eq!(c.label(&home).await.0, StatusCode::CREATED);
    assert_eq!(c.prepared()["ServiceList"], json!([]));

    let (_points, path) = c.point_order("cod").await;
    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    let parcel = c.prepared();
    assert_eq!(
        parcel["ServiceList"],
        json!([{"Code": "PSD", "PSDParameter": {"StringValue": gls_points::SHOP}}])
    );
    assert_eq!(
        parcel["DeliveryAddress"],
        json!({"Name": "Jana Nováková", "ContactName": "Jana Nováková", "Street": "Vzorová",
               "HouseNumber": "45", "HouseNumberInfo": "", "City": "Praha", "ZipCode": "10000",
               "CountryIsoCode": "CZ", "ContactPhone": "+420 777 123 456",
               "ContactEmail": "jana@example.test"})
    );
    assert_eq!(parcel["CODCurrency"], "CZK");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_method_that_now_delivers_home_forgets_the_chosen_point(db: PgPool) {
    let (mut c, _, _) = Ctx::ready(db).await;
    let gls = gls_points::Gls::start().await;
    let carriers = c.phone.s.carriers.take().unwrap();
    c.phone.s.carriers = Some(gls.listed_in(carriers));
    let mut method = json!({"market_id": c.phone.shop.cz, "carrier": "gls_point",
                            "name_i18n": {"cs": "GLS"}, "price_minor": 7900, "cod_allowed": true});
    let made = Call::post("/admin/v1/shipping-methods", method.clone()).key("point");
    let id = c.ok(made).await["id"].as_str().unwrap().to_owned();
    let shop = gls_points::Ctx {
        phone: c.phone,
        runtime: c.runtime.clone(),
        point: id.parse().unwrap(),
        gls,
    };
    let cart = shop.ready(gls_points::SHOP, "cod").await;
    let at_a_box = shop.cart(None).await;
    let chosen = shop.choose(&at_a_box, gls_points::BOX).await;
    assert_eq!(chosen.0, StatusCode::OK, "{}", chosen.1);

    method["carrier"] = json!("gls_address");
    let path = format!("/admin/v1/shipping-methods/{id}");
    let (status, body, _) = Call::put(&path, method)
        .token(&c.owner)
        .tenant(shop.phone.shop.tenant)
        .send(&shop.phone.s)
        .await;
    assert!(status.is_success(), "{body}");
    let placed = shop.place(&cart, "home").await;
    assert_eq!(placed.0, StatusCode::CREATED, "{}", placed.1);

    let order: String = shop
        .one("SELECT id::text FROM orders ORDER BY number DESC LIMIT 1")
        .await;
    let cash = shop.pay(&at_a_box, "cod").await;
    c.phone = shop.phone;
    let made = c.label(&format!("/admin/v1/orders/{order}/shipment")).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    let parcel = c.prepared();
    assert_eq!(parcel["ServiceList"], json!([]));
    assert_eq!(parcel["DeliveryAddress"]["Street"], "Dlouhá");
    assert_eq!(cash.0, StatusCode::OK, "{}", cash.1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_home_order_stored_with_a_point_gets_a_home_label(db: PgPool) {
    let (mut c, _, home) = Ctx::ready(db).await;
    let points = gls_points::Gls::start().await;
    let carriers = c.phone.s.carriers.take().unwrap();
    c.phone.s.carriers = Some(points.listed_in(carriers));
    c.run(
        r#"UPDATE orders SET pickup_point = '{"id": "CZ10000-PSHOP901", "name": "Vzorová trafika",
             "street": "Vzorová 45", "city": "Praha", "zip": "10000", "country": "CZ"}'"#,
    )
    .await;
    let made = c.label(&home).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
    let parcel = c.prepared();
    assert_eq!(parcel["ServiceList"], json!([]));
    assert_eq!(parcel["DeliveryAddress"]["Street"], "Dlouhá");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_corrected_address_keeps_the_phone_for_a_pickup_point(db: PgPool) {
    let (mut c, _, home) = Ctx::ready(db).await;
    let (_points, path) = c.point_order("bank_transfer").await;
    c.run("UPDATE orders SET phone = NULL").await;
    c.run("UPDATE order_addresses SET phone = '+420 777 123 456' WHERE kind = 'billing'")
        .await;
    for (path, phone) in [(path, "+420 777 123 456"), (home, "")] {
        let corrected = json!({"name": "Jana Nová", "street": "Krátká 3", "city": "Praha",
                               "postal_code": "110 00", "country": "CZ"});
        let address = path.replace("/shipment", "/shipping-address");
        let (status, body) = c.admin(Call::put(&address, corrected)).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        let made = c.label(&path).await;
        assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
        let to = &c.prepared()["DeliveryAddress"];
        assert_eq!(
            (&to["Name"], &to["ContactPhone"]),
            (&json!("Jana Nová"), &json!(phone))
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_clicks_make_one_label_for_a_pickup_point(db: PgPool) {
    let (mut c, _, _) = Ctx::ready(db).await;
    let (_points, path) = c.point_order("bank_transfer").await;
    let gate = Arc::new(Notify::new());
    c.next(PRINT, Next::Held(gate.clone()));
    let second = async {
        c.until_called(PRINT, 1).await;
        let second = c.label(&path).await;
        gate.notify_one();
        second
    };
    let (first, second) = tokio::join!(c.label(&path), second);
    assert_eq!(first.0, StatusCode::CREATED, "{}", first.1);
    assert_eq!(second.0, StatusCode::CONFLICT, "{}", second.1);
    assert_eq!(c.calls(PREPARE), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_pickup_point_closed_after_the_order_is_told_before_the_label(db: PgPool) {
    let (mut c, _, _) = Ctx::ready(db).await;
    let (points, path) = c.point_order("bank_transfer").await;
    points.closes(gls_points::SHOP);
    let closed = c.label(&path).await;
    assert_eq!(code(&closed), (422, "pickup_point_closed"));
    assert_eq!(closed.1["field"], "Vzorová trafika, Vzorová 45, Praha");
    assert_eq!(c.calls(PREPARE), 0);
    let id = path.split('/').nth(4).unwrap();
    let kept = "cancelled pickup_point_closed:Vzorová trafika, Vzorová 45, Praha -";
    assert_eq!(c.told(id).await, kept);

    points.fails();
    let made = c.label(&path).await;
    assert_eq!(made.0, StatusCode::CREATED, "GLS decides: {}", made.1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_label_cancelled_while_its_point_is_checked_never_reaches_gls(db: PgPool) {
    let (mut c, _, _) = Ctx::ready(db).await;
    let (points, path) = c.point_order("bank_transfer").await;
    let cancel = c.admin(Call::delete(&path));
    let (made, cancelled) = points.gate.while_asked(c.label(&path), cancel).await;
    assert_eq!(cancelled.0, StatusCode::NO_CONTENT, "{}", cancelled.1);
    assert_eq!(code(&made), (409, "label_cancelled"));
    assert_eq!(c.calls(PREPARE), 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn cash_at_a_hungarian_point_has_a_lower_limit_than_at_home(db: PgPool) {
    let (mut c, _, home) = Ctx::ready(db).await;
    let (_points, path) = c.point_order("cod").await;
    let mut hungarian = account();
    hungarian["country"] = json!("HU");
    c.save(hungarian).await;
    c.run("UPDATE order_addresses SET country = 'HU'").await;
    c.run(
        "UPDATE orders SET payment_method = 'cod', currency = 'HUF', total_minor = 49999600,
             pickup_point = pickup_point || jsonb_build_object('country', 'HU')
         WHERE pickup_point IS NOT NULL",
    )
    .await;
    c.run(
        "UPDATE orders SET payment_method = 'cod', currency = 'HUF', total_minor = 49999600
         WHERE pickup_point IS NULL",
    )
    .await;
    let over = c.label(&path).await;
    assert_eq!(code(&over), (422, "cod_over_limit"));
    assert_eq!(over.1["field"], "499\u{a0}995 HUF");
    let made = c.label(&home).await;
    assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_order_paid_in_the_shop_says_that_the_courier_still_collects(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.run("UPDATE orders SET payment_method = 'cod'").await;
    let told =
        async || c.ok(Call::get(&format!("/admin/v1/orders/{id}"))).await["label_cash"].clone();
    assert_eq!(told().await, Value::Null, "no label yet");
    assert_eq!(c.label(&path).await.0, StatusCode::CREATED);
    let label = told().await;
    let order = c.ok(Call::get(&format!("/admin/v1/orders/{id}"))).await;
    assert_eq!(label["cash"], order["order"]["total"], "{label}");
    assert_eq!(label["too_much"], false, "still owed");
    let paid = json!({"tender": "card", "collector": "merchant"});
    c.ok(Call::post(
        &format!("/admin/v1/orders/{id}/cod/collect"),
        paid,
    ))
    .await;
    assert_eq!(told().await["too_much"], true);
    c.ok(Call::delete(&path)).await;
    assert_eq!(told().await, Value::Null, "cancelled");
    assert_eq!(c.label(&path).await.0, StatusCode::CREATED);
    assert_eq!(told().await, Value::Null, "the new label carries no cash");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_lost_label_is_not_printed_with_the_cash_paid_meanwhile(db: PgPool) {
    let (mut c, _, home) = Ctx::ready(db).await;
    let (_points, point) = c.point_order("cod").await;
    c.run("UPDATE orders SET payment_method = 'cod'").await;
    for path in [home, point] {
        let order = path.trim_end_matches("/shipment");
        c.next(PRINT, Next::Refused(1000));
        assert_ne!(c.label(&path).await.0, StatusCode::CREATED);
        assert!(!c.prepared()["CODAmount"].is_null(), "{path}");
        let paid = json!({"tender": "card", "collector": "merchant"});
        c.ok(Call::post(&format!("{order}/cod/collect"), paid))
            .await;
        let made = c.label(&path).await;
        assert_eq!(made.0, StatusCode::CREATED, "{}", made.1);
        let parcel = c.prepared();
        assert!(parcel["CODAmount"].is_null(), "asks for cash: {parcel}");
        assert_eq!(c.ok(Call::get(order)).await["label_cash"], Value::Null);
    }
}

async fn paid_to(c: &Ctx, id: &str, collector: &str) {
    let path = format!("/admin/v1/orders/{id}/cod/collect");
    let paid = json!({"tender": "card", "collector": collector});
    c.ok(Call::post(&path, paid)).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_parcel_gls_keeps_is_not_printed_with_the_cash_paid_meanwhile(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.run("UPDATE orders SET payment_method = 'cod'").await;
    c.next(PRINT, Next::Refused(1000));
    c.label(&path).await;
    paid_to(&c, &id, "carrier").await;
    c.next(DELETE, Next::Refused(6));
    let kept = c.label(&path).await;
    assert_eq!(code(&kept), (409, "parcel_keeps_cash"));
    assert_eq!(kept.1["field"], "1", "the parcel staff must not use");
    assert_eq!(c.told(&id).await, "creating parcel_keeps_cash 1");
    assert_eq!((c.calls(PREPARE), c.calls(PRINT)), (1, 1));
    c.ok(Call::delete(&path)).await;
    assert_eq!(c.label(&path).await.0, StatusCode::CREATED);
    c.one_label_and_its_parcel(&id).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn cash_on_a_parcel_is_told_until_the_courier_can_no_longer_collect_it(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.run("UPDATE orders SET payment_method = 'cod'").await;
    let told =
        async || c.ok(Call::get(&format!("/admin/v1/orders/{id}"))).await["label_cash"].clone();
    c.label(&path).await;
    c.run("UPDATE shipments SET cod_minor = NULL").await;
    let old = json!({"cash": null, "too_much": false});
    assert_eq!(told().await, old, "an old label of an order still owed");
    paid_to(&c, &id, "merchant").await;
    let old = json!({"cash": null, "too_much": true});
    assert_eq!(told().await, old, "an old label");
    c.run("UPDATE orders SET payment_method = 'bank_transfer'")
        .await;
    assert_eq!(told().await, Value::Null, "never cash on delivery");
    c.run("UPDATE orders SET payment_method = 'cod', payment_status = 'refunded'")
        .await;
    c.run("UPDATE shipments SET cod_minor = 35700").await;
    let ship = format!("/admin/v1/orders/{id}/ship");
    c.ok(Call::post(&ship, json!({}))).await;
    assert_eq!(told().await["too_much"], true, "on its way");
    let deliver = format!("/admin/v1/orders/{id}/deliver");
    c.ok(Call::post(&deliver, json!({}))).await;
    assert_eq!(told().await, Value::Null, "delivered");
}

#[sqlx::test(migrations = "../../migrations")]
async fn cash_the_carrier_reports_as_collected_is_its_own(db: PgPool) {
    let (c, id, path) = Ctx::ready(db).await;
    c.run("UPDATE orders SET payment_method = 'cod'").await;
    c.label(&path).await;
    let order = c.ok(Call::get(&format!("/admin/v1/orders/{id}"))).await;
    assert_eq!(order["label_cash"]["cash"]["amount_minor"], 35_700);
    let number = order["order"]["number"].as_str().unwrap();
    let report = format!("order_number;amount;tender;event\n{number};357,00;card;collected\n");
    let call = Call::post_raw("/admin/v1/cod-reports", report, "text/csv");
    assert_eq!(c.ok(call).await["applied"], 1);
    let order = c.ok(Call::get(&format!("/admin/v1/orders/{id}"))).await;
    assert_eq!(order["order"]["payment"]["status"], "paid");
    assert_eq!(order["label_cash"], Value::Null);
}
