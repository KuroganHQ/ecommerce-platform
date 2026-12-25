use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::Path;
use axum::http::StatusCode;
use commerce::pickup_points::{
    Found, ListedPoint, Lookup, OpeningTime, PickupPoints, PointKind, Timing,
};
use platform::Error;
use serde_json::{Value, json};

const CZ: &str = include_str!("pickup_points/cz.json");
const SK: &str = include_str!("pickup_points/sk.json");
const HU: &str = include_str!("pickup_points/hu.json");

struct Server {
    url: String,
    asked: Arc<AtomicUsize>,
    answer: Arc<Mutex<Answer>>,
}

#[derive(Clone)]
struct Answer {
    status: StatusCode,
    body: Option<String>,
    delay: Duration,
}

impl Server {
    async fn start() -> Self {
        let asked = Arc::new(AtomicUsize::new(0));
        let answer = Arc::new(Mutex::new(Answer {
            status: StatusCode::OK,
            body: None,
            delay: Duration::ZERO,
        }));
        let (count, now) = (asked.clone(), answer.clone());
        let handler = |Path(file): Path<String>| async move {
            count.fetch_add(1, Ordering::SeqCst);
            let a = now.lock().unwrap().clone();
            tokio::time::sleep(a.delay).await;
            let own = match file.as_str() {
                "cz.json" => CZ,
                "sk.json" => SK,
                "hu.json" => HU,
                _ => return (StatusCode::NOT_FOUND, String::new()),
            };
            (a.status, a.body.unwrap_or_else(|| own.to_owned()))
        };
        let router = axum::Router::new().route("/{file}", axum::routing::get(handler));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/COUNTRY.json", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { url, asked, answer }
    }

    fn points(&self, timing: Timing) -> PickupPoints {
        PickupPoints::new(&reqwest::Client::new(), &self.url, timing)
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    fn fails(&self) {
        self.answer.lock().unwrap().status = StatusCode::BAD_GATEWAY;
    }

    fn slow(&self, delay: Duration) {
        self.answer.lock().unwrap().delay = delay;
    }

    fn serves(&self, items: &[Value]) {
        let mut a = self.answer.lock().unwrap();
        a.status = StatusCode::OK;
        a.body = Some(json!({ "items": items }).to_string());
    }
}

fn record(n: usize) -> Value {
    json!({
        "id": format!("SK05801-PLOCKER{n:03}"),
        "name": "GLS Parcel Box",
        "contact": {
            "countryCode": "SK", "postalCode": "05801", "city": "Poprad",
            "address": format!("Vzorová {n}"),
        },
        "hours": [],
        "features": ["delivery"],
        "type": "parcel-locker",
    })
}

fn with(mut record: Value, pointer: &str, value: Value) -> Value {
    *record.pointer_mut(pointer).unwrap() = value;
    record
}

fn ids(found: &Found) -> Vec<&str> {
    found.points.iter().map(|p| p.place.id.as_str()).collect()
}

fn towns(found: &Found) -> Vec<&str> {
    found.points.iter().map(|p| p.place.city.as_str()).collect()
}

fn id_of(lookup: &Lookup) -> Option<&str> {
    match lookup {
        Lookup::Known(p) => Some(&p.place.id),
        Lookup::Gone | Lookup::Unchecked => None,
    }
}

const ALWAYS_OLD: Timing = Timing {
    renew_after: Duration::ZERO,
    refuse_within: Duration::ZERO,
    retry_after: Duration::ZERO,
    timeout: Duration::from_secs(5),
};

#[tokio::test]
async fn finds_a_town_without_its_accents() {
    let points = Server::start().await.points(Timing::default());
    for q in ["Kosice", "košice", " KOŠICE "] {
        let found = points.search("SK", q).await.unwrap();
        assert_eq!(towns(&found), ["Košice"; 3], "{q}");
        assert_eq!((found.total, found.nearby), (3, false), "{q}");
    }
    let found = points.search("HU", "gyor").await.unwrap();
    assert_eq!(towns(&found), ["GYŐR"; 2]);
    let found = points.search("SK", "kosice trolejb").await.unwrap();
    assert_eq!(ids(&found), ["SK04001-PARCELLOC008"]);
    let none = points.search("SK", "Praha").await.unwrap();
    assert_eq!((none.total, none.points.len()), (0, 0));
}

#[tokio::test]
async fn a_short_word_is_found_only_whole() {
    let points = Server::start().await.points(Timing::default());
    let found = points.search("CZ", "Praha 4").await.unwrap();
    assert_eq!(ids(&found), ["CZ14000-PLOCKER003"]);
    let found = points.search("CZ", "As").await.unwrap();
    assert_eq!(towns(&found), ["Aš"; 2]);
    let found = points.search("HU", "budapest xi").await.unwrap();
    assert_eq!(towns(&found), ["BUDAPEST XI. KER."; 2]);
}

#[tokio::test]
async fn finds_by_postcode_and_offers_the_nearest() {
    let points = Server::start().await.points(Timing::default());
    for q in ["04001", "040 01", "040 01 Košice", "Kosice 04001"] {
        let found = points.search("SK", q).await.unwrap();
        assert_eq!(found.points[0].place.zip, "04001", "{q}");
        assert!(!found.nearby, "{q}");
    }
    let found = points.search("SK", "04001").await.unwrap();
    let zips: Vec<_> = found.points.iter().map(|p| p.place.zip.as_str()).collect();
    assert_eq!(zips, ["04001", "04001", "04012"]);

    let found = points.search("CZ", "252 43").await.unwrap();
    assert_eq!(towns(&found), ["Jesenice"; 2]);
    assert!(found.nearby);
    let found = points.search("HU", "1118").await.unwrap();
    let zips: Vec<_> = found.points.iter().map(|p| p.place.zip.as_str()).collect();
    assert_eq!(zips, ["1117", "1112", "1101"]);
    assert!(found.nearby);
    assert_eq!(points.search("CZ", "99999").await.unwrap().total, 0);
}

#[tokio::test]
async fn answers_twenty_points_and_the_number_of_all() {
    let server = Server::start().await;
    server.serves(&(1..=25).map(record).collect::<Vec<_>>());
    let points = server.points(Timing::default());
    let found = points.search("SK", "poprad").await.unwrap();
    assert_eq!((found.total, found.points.len()), (25, 20));
}

#[tokio::test]
async fn a_point_has_its_kind_hours_and_whether_it_takes_cash() {
    let points = Server::start().await.points(Timing::default());
    let Lookup::Known(ListedPoint {
        place, kind, hours, ..
    }) = points.find("CZ", "CZ10000-PSHOP901").await
    else {
        panic!("not found");
    };
    assert_eq!(
        [
            place.name,
            place.street,
            place.zip,
            place.city,
            place.country
        ],
        ["Vzorová trafika", "Vzorová 45", "10000", "Praha", "CZ"]
    );
    assert_eq!((kind, place.takes_cash), (PointKind::Shop, Some(true)));
    let hours: Vec<_> = hours
        .iter()
        .map(|h| (h.first_day, h.last_day, h.times.clone()))
        .collect();
    let time = |from: &str, to: &str| OpeningTime {
        from: from.to_owned(),
        to: to.to_owned(),
    };
    assert_eq!(
        hours,
        [
            (1, 5, vec![time("09:15", "13:15"), time("14:15", "17:15")]),
            (6, 6, vec![time("09:00", "12:00")]),
        ]
    );
    let found = points.search("SK", "Medzev").await.unwrap();
    let open = &found.points[0];
    assert_eq!(
        (open.kind, open.place.takes_cash),
        (PointKind::Box, Some(false))
    );
    assert_eq!(open.hours.len(), 1);
    assert_eq!(open.hours[0].times, [time("00:00", "24:00")]);
}

#[tokio::test]
async fn leaves_out_what_cannot_take_a_parcel_or_is_not_a_point() {
    let server = Server::start().await;
    let mut broken = record(2);
    broken["lockerSaturation"] = json!("outOfOrder");
    server.serves(&[
        record(1),
        broken,
        with(record(3), "/features", json!(["pickup"])),
        with(record(4), "/name", json!("")),
        with(record(5), "/name", json!("Box\u{7}")),
        with(record(6), "/id", json!("a/../b")),
        with(record(7), "/contact/address", json!("x".repeat(201))),
        with(record(8), "/contact/countryCode", json!("CZ")),
        with(record(9), "/contact", json!(null)),
        with(
            record(10),
            "/hours",
            json!([[1, "soon", "late"], [9, "08:00", "12:00"], "?"]),
        ),
        with(record(11), "/contact/postalCode", json!("07")),
        json!("not a point"),
    ]);
    let points = server.points(Timing::default());
    let found = points.search("SK", "Poprad").await.unwrap();
    let kept = [
        "SK05801-PLOCKER001",
        "SK05801-PLOCKER010",
        "SK05801-PLOCKER011",
    ];
    assert_eq!(ids(&found), kept);
    assert!(found.points[1].hours.is_empty());
    assert_eq!(points.search("SK", "07").await.unwrap().total, 1);
    assert_eq!(points.search("SK", "08").await.unwrap().total, 0);
}

#[tokio::test]
async fn refuses_a_search_it_cannot_answer() {
    let server = Server::start().await;
    let points = server.points(Timing::default());
    for (country, q) in [("SK", "k"), ("SK", " k "), ("PL", "Lodz")] {
        let refused = points.search(country, q).await;
        assert!(matches!(refused, Err(Error::Validation { .. })), "{q}");
    }
    let long = "k".repeat(61);
    let refused = points.search("SK", &long).await;
    assert!(matches!(refused, Err(Error::Validation { .. })));
    assert_eq!(points.find("PL", "KRA010").await, Lookup::Gone);
    assert_eq!(server.asked(), 0);
}

#[tokio::test]
async fn many_first_searches_ask_a_slow_server_once() {
    let server = Server::start().await;
    server.slow(Duration::from_millis(300));
    let points = Arc::new(server.points(Timing::default()));
    let searches: Vec<_> = (0..10)
        .map(|_| {
            let points = points.clone();
            tokio::spawn(async move { points.search("SK", "Kosice").await })
        })
        .collect();
    for s in searches {
        assert_eq!(s.await.unwrap().unwrap().total, 3);
    }
    assert_eq!(server.asked(), 1);
    points.search("HU", "Gyor").await.unwrap();
    assert_eq!(server.asked(), 2, "each country has its own list");
}

#[tokio::test]
async fn an_old_list_answers_while_a_slow_server_is_asked_once() {
    let server = Server::start().await;
    let points = server.points(Timing {
        renew_after: Duration::from_millis(400),
        ..Timing::default()
    });
    points.search("SK", "Kosice").await.unwrap();
    tokio::time::sleep(Duration::from_millis(450)).await;
    server.slow(Duration::from_millis(300));
    server.serves(&(1..=6).map(record).collect::<Vec<_>>());

    let asked = std::time::Instant::now();
    for _ in 0..10 {
        let found = points.search("SK", "Kosice").await.unwrap();
        assert_eq!(found.total, 3);
    }
    assert!(asked.elapsed() < Duration::from_millis(250));
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(server.asked(), 2);
    assert_eq!(points.search("SK", "Poprad").await.unwrap().total, 6);
}

#[tokio::test]
async fn an_old_list_stays_while_the_server_fails() {
    let server = Server::start().await;
    let points = server.points(Timing {
        renew_after: Duration::ZERO,
        ..Timing::default()
    });
    points.search("SK", "Kosice").await.unwrap();
    server.fails();
    for _ in 0..5 {
        let found = points.search("SK", "Kosice").await.unwrap();
        assert_eq!(found.total, 3);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        server.asked(),
        2,
        "one failed try until the retry time ends"
    );
}

#[tokio::test]
async fn without_a_list_the_search_says_so_and_waits_before_the_next_try() {
    let server = Server::start().await;
    server.fails();
    let points = server.points(Timing {
        retry_after: Duration::from_secs(1),
        ..Timing::default()
    });
    for _ in 0..3 {
        let failed = points.search("SK", "Kosice").await;
        assert!(matches!(failed, Err(Error::Unavailable(_))));
    }
    assert_eq!(server.asked(), 1);
    server.answer.lock().unwrap().status = StatusCode::OK;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(points.search("SK", "Kosice").await.unwrap().total, 3);
}

#[tokio::test]
async fn an_empty_or_much_shorter_list_does_not_replace_the_one_held() {
    let server = Server::start().await;
    let points = server.points(ALWAYS_OLD);
    server.serves(&(1..=10).map(record).collect::<Vec<_>>());
    points.search("SK", "Poprad").await.unwrap();
    for short in [0, 1, 4] {
        server.serves(&(1..=short).map(record).collect::<Vec<_>>());
        let kept = points.find("SK", "SK05801-PLOCKER010").await;
        assert_eq!(id_of(&kept), Some("SK05801-PLOCKER010"), "{short}");
        assert_eq!(
            points.find("SK", "SK05801-PLOCKER011").await,
            Lookup::Unchecked
        );
    }
    server.serves(&(1..=5).map(record).collect::<Vec<_>>());
    let gone = points.find("SK", "SK05801-PLOCKER010").await;
    assert_eq!(gone, Lookup::Gone, "half of the list is a list");

    let empty = Server::start().await;
    empty.serves(&[]);
    let first = empty.points(Timing::default()).search("SK", "Poprad").await;
    assert!(matches!(first, Err(Error::Unavailable(_))));
}

#[tokio::test]
async fn a_point_is_refused_only_by_a_young_list() {
    let server = Server::start().await;
    let points = server.points(Timing {
        refuse_within: Duration::from_secs(1),
        ..Timing::default()
    });
    server.serves(&(1..=3).map(record).collect::<Vec<_>>());
    let (old, new) = ("SK05801-PLOCKER003", "SK05801-PLOCKER004");
    assert_eq!(id_of(&points.find("SK", old).await), Some(old));
    server.serves(&[record(1), record(2), record(4)]);
    assert_eq!(points.find("SK", new).await, Lookup::Gone);
    assert_eq!(server.asked(), 1);

    tokio::time::sleep(Duration::from_millis(1100)).await;
    assert_eq!(id_of(&points.find("SK", new).await), Some(new));
    assert_eq!(points.find("SK", old).await, Lookup::Gone);
    assert_eq!(server.asked(), 2);
}

#[tokio::test]
async fn a_failing_or_silent_server_refuses_no_point() {
    let server = Server::start().await;
    let points = server.points(Timing {
        timeout: Duration::from_millis(200),
        ..ALWAYS_OLD
    });
    let id = "SK04425-PLOCKER001";
    assert_eq!(id_of(&points.find("SK", id).await), Some(id));
    server.fails();
    assert_eq!(id_of(&points.find("SK", id).await), Some(id));
    assert_eq!(points.find("SK", "unknown").await, Lookup::Unchecked);
    server.serves(&[]);
    server.slow(Duration::from_secs(30));
    let asked = std::time::Instant::now();
    assert_eq!(points.find("HU", "unknown").await, Lookup::Unchecked);
    assert!(asked.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn searches_that_are_given_up_ask_the_server_once() {
    let server = Server::start().await;
    server.slow(Duration::from_millis(500));
    let points = server.points(Timing::default());
    for typed in ["Ko", "Kos", "Kosi", "Kosic"] {
        let given_up =
            tokio::time::timeout(Duration::from_millis(50), points.search("SK", typed)).await;
        assert!(given_up.is_err(), "{typed}");
    }
    assert_eq!(points.search("SK", "Kosice").await.unwrap().total, 3);
    assert_eq!(server.asked(), 1);
}

#[tokio::test]
async fn searches_over_an_old_list_do_not_pile_up_work() {
    let server = Server::start().await;
    let points = server.points(Timing {
        renew_after: Duration::ZERO,
        ..Timing::default()
    });
    points.search("SK", "Kosice").await.unwrap();
    server.slow(Duration::from_millis(300));
    server.fails();
    let tasks = || {
        tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks()
    };
    for state in ["loading", "waiting for the next try"] {
        let before = tasks();
        for _ in 0..40 {
            points.search("SK", "Kosice").await.unwrap();
        }
        assert!(tasks() <= before + 1, "{state}: {before} to {}", tasks());
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(server.asked(), 2);
}

#[tokio::test]
async fn a_house_number_with_a_slash_is_found_by_each_part() {
    let server = Server::start().await;
    let address = json!("Vzorová 771/61");
    server.serves(&[with(record(1), "/contact/address", address), record(2)]);
    let points = server.points(Timing::default());
    for q in [
        "poprad vzorova 61",
        "vzorova 771",
        "Vzorová 771/61",
        "058 01 Poprad 771/61",
    ] {
        let found = points.search("SK", q).await.unwrap();
        assert_eq!(ids(&found), ["SK05801-PLOCKER001"], "{q}");
    }
}

#[tokio::test]
async fn reads_a_break_in_both_orders_gls_writes() {
    let server = Server::start().await;
    let rows = json!([
        [1, "08:00", "16:30", "11:30", "13:00"],
        [2, "08:00", "11:30", "13:00", "16:30"],
        [3, "12:00", "17:00", "12:00", "12:15"],
        [4, "09:00", "02:00"],
        [5, "00:00", "00:00"],
        [6, "08:00", "12:00", "13:00"],
    ]);
    server.serves(&[with(record(1), "/hours", rows)]);
    let points = server.points(Timing::default());
    let found = points.search("SK", "Poprad").await.unwrap();
    let hours: Vec<_> = found.points[0]
        .hours
        .iter()
        .map(|h| {
            let times: Vec<_> = h
                .times
                .iter()
                .map(|t| format!("{}-{}", t.from, t.to))
                .collect();
            (h.first_day, h.last_day, times.join(" "))
        })
        .collect();
    assert_eq!(
        hours,
        [
            (1, 2, "08:00-11:30 13:00-16:30".to_owned()),
            (3, 3, "12:00-17:00".to_owned()),
            (4, 4, "09:00-02:00".to_owned()),
        ]
    );
}
