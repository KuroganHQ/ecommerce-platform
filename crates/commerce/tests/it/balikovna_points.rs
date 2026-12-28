use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use commerce::pickup_points::{ListedPoint, Lookup, PickupPoints, PointKind, Timing};
use testkit::balikovna_list;

const LIST: &str = include_str!("pickup_points/balikovny.csv");

struct Post {
    body: Option<Vec<u8>>,
    asked: usize,
}

type Shared = Arc<Mutex<Post>>;

async fn serve(body: Vec<u8>, timing: Timing) -> (PickupPoints, Shared) {
    let post = Arc::new(Mutex::new(Post {
        body: Some(body),
        asked: 0,
    }));
    let shared = post.clone();
    let list = move || async move {
        let mut post = shared.lock().unwrap();
        post.asked += 1;
        post.body.clone().ok_or(StatusCode::BAD_GATEWAY)
    };
    let router = axum::Router::new().route("/list.zip", axum::routing::get(list));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/list.zip", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let points = PickupPoints::balikovna(&reqwest::Client::new(), &url, timing);
    (points, post)
}

async fn only(points: &PickupPoints, query: &str) -> ListedPoint {
    let mut found = points.search("CZ", query).await.unwrap().points;
    assert_eq!(found.len(), 1, "{query}: {found:?}");
    found.remove(0)
}

#[tokio::test]
async fn lists_post_offices_partners_and_boxes_in_our_words() {
    let (points, post) = serve(balikovna_list(LIST), Timing::balikovna()).await;
    let partner = only(&points, "praha vzorova").await;
    let place = &partner.place;
    assert_eq!(
        [&place.id, &place.name, &place.street],
        ["10002", "Praha 10 Květinářství & dárky", "Vzorová 485/63"]
    );
    assert_eq!(
        [&place.city, &place.zip, &place.country],
        ["Praha", "10100", "CZ"],
        "where the customer goes, not the number the parcel goes by"
    );
    assert_eq!(
        (partner.kind, place.takes_cash),
        (PointKind::Shop, Some(true))
    );
    let in_box = only(&points, "cestlice").await;
    assert_eq!(
        (in_box.place.street.as_str(), in_box.kind),
        ("Obchodní", PointKind::Box)
    );
    for point in [&partner, &in_box] {
        assert!(point.hours.is_empty(), "the file has those of one week");
    }
    assert_eq!(only(&points, "101 00").await, partner, "by its address");
    assert!(points.search("SK", "kosice").await.is_err());
    assert_eq!(post.lock().unwrap().asked, 1);
}

#[tokio::test]
async fn a_point_missing_in_the_list_is_gone_and_an_outage_proves_nothing() {
    let (points, post) = serve(balikovna_list(LIST), Timing::balikovna()).await;
    assert!(matches!(points.find("CZ", "10002").await, Lookup::Known(_)));
    assert_eq!(points.find("CZ", "99999").await, Lookup::Gone);
    assert_eq!(points.find("SK", "10002").await, Lookup::Gone);
    assert_eq!(
        post.lock().unwrap().asked,
        1,
        "the list is long, one is enough"
    );

    let (points, post) = serve(balikovna_list(LIST), Timing::balikovna()).await;
    post.lock().unwrap().body = None;
    assert_eq!(points.find("CZ", "10002").await, Lookup::Unchecked);
}

#[tokio::test]
async fn a_box_in_a_village_without_streets_has_the_village_for_one() {
    let (points, _) = serve(balikovna_list(LIST), Timing::balikovna()).await;
    let place = only(&points, "chlumin").await.place;
    assert_eq!(
        [&place.id, &place.street, &place.zip, &place.city],
        ["27743", "Chlumín", "27743", "Chlumín"]
    );
}

#[tokio::test]
async fn a_point_that_never_opens_or_serves_no_customers_is_not_offered() {
    let (points, _) = serve(balikovna_list(LIST), Timing::balikovna()).await;
    for id in ["10810", "79999"] {
        assert_eq!(points.find("CZ", id).await, Lookup::Gone, "{id}");
    }
}

#[tokio::test]
async fn another_file_or_half_of_one_is_not_a_list() {
    let list = balikovna_list(LIST);
    for body in [
        b"<html><body>Captcha</body></html>".to_vec(),
        list[..list.len() / 2].to_vec(),
        balikovna_list("Sloupec;Jiny\r\n10002;Praha\r\n"),
        Vec::new(),
    ] {
        let (points, _) = serve(body.clone(), Timing::balikovna()).await;
        assert!(points.search("CZ", "praha").await.is_err(), "{body:?}");
    }
}

#[tokio::test]
async fn a_small_file_that_unpacks_to_an_endless_one_is_not_a_list() {
    let padded = |mb: usize| {
        let row = format!("10003;{};;;\r\n", "x".repeat(1024 * 1024));
        balikovna_list(&(LIST.to_owned() + &row.repeat(mb)))
    };
    let (points, _) = serve(padded(20), Timing::balikovna()).await;
    only(&points, "praha vzorova").await;
    let (points, _) = serve(padded(33), Timing::balikovna()).await;
    assert!(points.search("CZ", "praha").await.is_err());
}
