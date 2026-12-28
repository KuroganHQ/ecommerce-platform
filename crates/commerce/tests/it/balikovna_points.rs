use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use commerce::pickup_points::{ListedPoint, Lookup, PickupPoints, PointKind, Timing};

const LIST: &str = include_str!("pickup_points/balikovny.xml");

struct Post {
    body: Option<String>,
    asked: usize,
}

type Shared = Arc<Mutex<Post>>;

async fn serve(body: &str, timing: Timing) -> (PickupPoints, Shared) {
    let post = Arc::new(Mutex::new(Post {
        body: Some(body.to_owned()),
        asked: 0,
    }));
    let shared = post.clone();
    let list = move || async move {
        let mut post = shared.lock().unwrap();
        post.asked += 1;
        post.body.clone().ok_or(StatusCode::BAD_GATEWAY)
    };
    let router = axum::Router::new().route("/balikovny.xml", axum::routing::get(list));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/balikovny.xml", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let points = PickupPoints::balikovna(&reqwest::Client::new(), &url, timing);
    (points, post)
}

async fn only(points: &PickupPoints, query: &str) -> ListedPoint {
    let mut found = points.search("CZ", query).await.unwrap().points;
    assert_eq!(found.len(), 1, "{query}: {found:?}");
    found.remove(0)
}

type Days<'a> = (u8, u8, Vec<(&'a str, &'a str)>);

fn hours(point: &ListedPoint) -> Vec<Days<'_>> {
    point
        .hours
        .iter()
        .map(|h| {
            let times = h.times.iter().map(|t| (t.from.as_str(), t.to.as_str()));
            (h.first_day, h.last_day, times.collect())
        })
        .collect()
}

#[tokio::test]
async fn lists_post_offices_partners_and_boxes_in_our_words() {
    let (points, post) = serve(LIST, Timing::balikovna()).await;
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
    assert_eq!(
        hours(&partner),
        [
            (1, 5, vec![("08:00", "12:00"), ("13:00", "18:00")]),
            (
                6,
                6,
                vec![("09:00", "12:00"), ("13:00", "16:00"), ("18:00", "18:15")]
            ),
        ]
    );

    let in_box = only(&points, "cestlice").await;
    assert_eq!(
        (in_box.place.street.as_str(), in_box.kind),
        ("Obchodní", PointKind::Box)
    );
    assert_eq!(
        hours(&in_box),
        [(1, 7, vec![("00:00", "24:00")])],
        "non-stop"
    );
    assert_eq!(only(&points, "101 00").await, partner, "by its address");
    assert!(points.search("SK", "kosice").await.is_err());
    assert_eq!(post.lock().unwrap().asked, 1);
}

#[tokio::test]
async fn a_point_missing_in_the_list_is_gone_and_an_outage_proves_nothing() {
    let (points, post) = serve(LIST, Timing::balikovna()).await;
    assert!(matches!(points.find("CZ", "10002").await, Lookup::Known(_)));
    assert_eq!(points.find("CZ", "99999").await, Lookup::Gone);
    assert_eq!(points.find("SK", "10002").await, Lookup::Gone);
    assert_eq!(
        post.lock().unwrap().asked,
        1,
        "the list is long, one is enough"
    );

    let (points, post) = serve(LIST, Timing::balikovna()).await;
    post.lock().unwrap().body = None;
    assert_eq!(points.find("CZ", "10002").await, Lookup::Unchecked);
}

#[tokio::test]
async fn another_file_or_half_of_one_is_not_a_list() {
    for body in [
        "<html><body>Captcha</body></html>",
        &LIST[..LIST.len() / 2],
        "",
    ] {
        let (points, _) = serve(body, Timing::balikovna()).await;
        assert!(points.search("CZ", "praha").await.is_err(), "{body:.40}");
    }
}

#[tokio::test]
async fn the_long_list_fits_and_an_endless_one_does_not() {
    let padded = |mb: usize| {
        let padding = format!("<!--{}-->\n    <row>", "x".repeat(mb * 1024 * 1024));
        LIST.replacen("<row>", &padding, 1)
    };
    let (points, _) = serve(&padded(40), Timing::balikovna()).await;
    only(&points, "praha vzorova").await;
    let (points, _) = serve(&padded(65), Timing::balikovna()).await;
    assert!(points.search("CZ", "praha").await.is_err());
}
