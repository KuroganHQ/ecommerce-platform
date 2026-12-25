use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::Query;
use axum::http::StatusCode;
use axum::routing::get;
use commerce::pickup_points::{ListedPoint, Lookup, PickupPoints, PointKind, Timing};
use serde_json::{Value, json};

#[derive(Default)]
struct Dpd {
    items: Vec<Value>,
    lists: usize,
    down: bool,
}

type Shared = Arc<Mutex<Dpd>>;

fn point(id: &str, change: &[(&str, Value)]) -> Value {
    let day = |day: u8| {
        json!({"day": day, "dayName": "Den", "openMorning": "08:00", "closeMorning": "12:00",
               "openAfternoon": "13:00", "closeAfternoon": "17:30"})
    };
    let mut hours: Vec<Value> = (1..=7).map(day).collect();
    for closed in &mut hours[5..] {
        for key in [
            "openMorning",
            "closeMorning",
            "openAfternoon",
            "closeAfternoon",
        ] {
            closed[key] = json!("");
        }
    }
    let mut point = json!({
        "id": id, "company": "Vzorové květinářství", "street": "Vzorová", "house_number": "67/3",
        "city": "Praha ", "postcode": "11000",
        "country_id": if id.starts_with("SK") { 703 } else { 203 },
        "phone": "225373373", "email": "info@dpd.cz", "pickup_network_type": "pickup_point",
        "pickup_allowed": 1, "cod_allowed": 1, "cardpayment_allowed": 1, "hours": hours,
    });
    for (key, value) in change {
        point[*key] = value.clone();
    }
    point
}

fn all_day(from: &str) -> Value {
    let day = |day: u8| {
        json!({"day": day, "openMorning": from, "closeMorning": "23:59",
               "openAfternoon": "", "closeAfternoon": ""})
    };
    (1..=7).map(day).collect()
}

fn in_box(id: &str, city: &str, zip: &str) -> Value {
    point(
        id,
        &[
            ("company", json!("DPD Pickup Box")),
            ("city", json!(city)),
            ("postcode", json!(zip)),
            ("pickup_network_type", json!("dpd_box")),
            ("cardpayment_allowed", json!(0)),
            ("hours", all_day("00:01")),
        ],
    )
}

async fn serve(items: Vec<Value>, timing: Timing) -> (PickupPoints, Shared) {
    let dpd = Arc::new(Mutex::new(Dpd {
        items,
        ..Dpd::default()
    }));
    let answer = |dpd: &Dpd, body: Value| {
        let status = if dpd.down {
            StatusCode::BAD_GATEWAY
        } else {
            StatusCode::OK
        };
        (status, body.to_string())
    };
    let (all, one) = (dpd.clone(), dpd.clone());
    let list = move |Query(q): Query<HashMap<String, String>>| async move {
        let mut dpd = all.lock().unwrap();
        dpd.lists += 1;
        let country: u16 = q["country"].parse().unwrap();
        let of = |p: &&Value| p["country_id"] == country;
        let items: Vec<_> = dpd.items.iter().filter(of).collect();
        answer(
            &dpd,
            json!({"status": "ok", "code": 200, "count": items.len(), "data": {"items": items}}),
        )
    };
    let single = move |Query(q): Query<HashMap<String, String>>| async move {
        let dpd = one.lock().unwrap();
        let abroad = q.get("crossboarder").is_some_and(|c| c == "1");
        let mut asked = dpd
            .items
            .iter()
            .filter(|p| abroad || p["country_id"] == 203);
        let found = asked.find(|p| p["id"] == q["id"].as_str());
        let missing = json!({"status": "error", "code": 404, "message": "Parcel shop not found"});
        let body = found.map_or(missing, |p| json!({"status": "ok", "code": 200, "data": p}));
        answer(&dpd, body)
    };
    let router = axum::Router::new()
        .route("/api/get-all", get(list))
        .route("/api/GetParcelShopById", get(single));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/api", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let points = PickupPoints::dpd_cz(&reqwest::Client::new(), &url, timing);
    (points, dpd)
}

async fn only(points: &PickupPoints, country: &str, query: &str) -> ListedPoint {
    let mut found = points.search(country, query).await.unwrap().points;
    assert_eq!(found.len(), 1, "{country} {query}");
    found.remove(0)
}

#[tokio::test]
async fn lists_the_shops_and_boxes_of_both_countries_in_our_words() {
    let items = vec![
        point("CZ10001", &[]),
        in_box("CZ10002", "Brno", "60200"),
        in_box("SK10001", "KOŠICE", "04001"),
        point(
            "CZ10003",
            &[("city", json!("Tábor")), ("pickup_allowed", json!(0))],
        ),
        point(
            "CZ10004",
            &[
                ("city", json!("Zlín")),
                ("house_number", json!("")),
                ("cod_allowed", json!(0)),
            ],
        ),
        json!({"id": "CZ10005", "city": "Tábor"}),
    ];
    let (points, dpd) = serve(items, Timing::dpd_cz()).await;
    let shop = only(&points, "CZ", "praha vzorova").await;
    let place = &shop.place;
    assert_eq!((place.id.as_str(), shop.kind), ("CZ10001", PointKind::Shop));
    assert_eq!(
        (place.name.as_str(), place.street.as_str()),
        ("Vzorové květinářství", "Vzorová 67/3")
    );
    assert_eq!(
        (
            place.city.as_str(),
            place.zip.as_str(),
            place.country.as_str()
        ),
        ("Praha", "11000", "CZ")
    );
    assert_eq!(place.takes_cash, Some(true));
    let [week] = &shop.hours[..] else {
        panic!("{:?}", shop.hours)
    };
    assert_eq!((week.first_day, week.last_day), (1, 5));
    let times: Vec<_> = week
        .times
        .iter()
        .map(|t| (t.from.as_str(), t.to.as_str()))
        .collect();
    assert_eq!(times, [("08:00", "12:00"), ("13:00", "17:30")]);

    for (country, query) in [("CZ", "602 00"), ("SK", "kosice")] {
        let open = only(&points, country, query).await;
        assert_eq!(open.kind, PointKind::Box);
        let [week] = &open.hours[..] else {
            panic!("{:?}", open.hours)
        };
        assert_eq!((week.first_day, week.last_day), (1, 7));
        let day = &week.times[0];
        assert_eq!(
            (day.from.as_str(), day.to.as_str()),
            ("00:00", "24:00"),
            "non-stop"
        );
    }
    let plain = only(&points, "CZ", "zlin").await.place;
    assert_eq!(
        (plain.street.as_str(), plain.takes_cash),
        ("Vzorová", Some(false))
    );
    assert_eq!(
        points.search("CZ", "tabor").await.unwrap().total,
        0,
        "takes no parcels"
    );
    assert!(points.search("HU", "gyor").await.is_err());
    assert_eq!(dpd.lock().unwrap().lists, 2, "each country once");
}

#[tokio::test]
async fn one_point_is_asked_for_itself_and_never_loads_the_list() {
    let items = vec![
        point("CZ10001", &[]),
        point("CZ10003", &[("pickup_allowed", json!(0))]),
        point("SK10001", &[]),
    ];
    let (points, dpd) = serve(items, Timing::dpd_cz()).await;
    let Lookup::Known(known) = points.find("CZ", "CZ10001").await else {
        panic!("not found")
    };
    assert_eq!(known.place.street, "Vzorová 67/3");
    let slovak = points.find("SK", "SK10001").await;
    assert!(matches!(slovak, Lookup::Known(p) if p.place.country == "SK"));
    for (country, id) in [
        ("CZ", "CZ10003"),
        ("CZ", "CZ99999"),
        ("SK", "CZ10001"),
        ("HU", "CZ10001"),
    ] {
        assert_eq!(
            points.find(country, id).await,
            Lookup::Gone,
            "{country} {id}"
        );
    }
    assert_eq!(dpd.lock().unwrap().lists, 0);
}

#[tokio::test]
async fn while_dpd_does_not_answer_a_point_counts_as_the_list_has_it() {
    let (points, dpd) = serve(vec![point("CZ10001", &[])], Timing::dpd_cz()).await;
    dpd.lock().unwrap().down = true;
    assert_eq!(points.find("CZ", "CZ10001").await, Lookup::Unchecked);
    dpd.lock().unwrap().down = false;
    only(&points, "CZ", "praha").await;
    dpd.lock().unwrap().down = true;
    assert!(matches!(
        points.find("CZ", "CZ10001").await,
        Lookup::Known(_)
    ));
    assert_eq!(points.find("CZ", "CZ10009").await, Lookup::Unchecked);
}

#[tokio::test]
async fn the_long_czech_list_fits_and_an_endless_one_does_not() {
    let padded = |mb: usize| {
        let photo = json!("x".repeat(mb * 1024 * 1024));
        vec![point("CZ10001", &[("photo", photo)])]
    };
    let quick = Timing {
        retry_after: Duration::ZERO,
        ..Timing::dpd_cz()
    };
    let (points, _) = serve(padded(21), quick).await;
    only(&points, "CZ", "praha").await;
    let (points, _) = serve(padded(33), quick).await;
    assert!(points.search("CZ", "praha").await.is_err());
}
