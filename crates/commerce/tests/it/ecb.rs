use std::sync::{Arc, Mutex};

use axum::extract::{Path, RawQuery};
use axum::http::StatusCode;
use chrono::NaiveDate;
use commerce::invoicing::ecb;
use commerce::money::Currency;
use sqlx::PgPool;

fn d(m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, m, day).unwrap()
}

const CHRISTMAS: &str =
    "KEY,FREQ,CURRENCY,CURRENCY_DENOM,EXR_TYPE,EXR_SUFFIX,TIME_PERIOD,OBS_VALUE\r
EXR.D.CZK.EUR.SP00.A,D,CZK,EUR,SP00,A,2026-12-23,24.47\r
EXR.D.CZK.EUR.SP00.A,D,CZK,EUR,SP00,A,2026-12-24,24.493\r
EXR.D.CZK.EUR.SP00.A,D,CZK,EUR,SP00,A,2026-12-25,NaN\r
";

type Asked = Arc<Mutex<Vec<String>>>;

async fn ecb_answers(status: StatusCode, body: &'static str) -> (String, Asked) {
    let asked = Asked::default();
    let seen = asked.clone();
    let app = axum::Router::new().route(
        "/EXR/{series}",
        axum::routing::get(
            move |Path(series): Path<String>, RawQuery(query): RawQuery| {
                seen.lock()
                    .unwrap()
                    .push(format!("{series}?{}", query.unwrap_or_default()));
                async move { (status, body) }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/EXR", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, asked)
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_tax_point_after_a_holiday_takes_the_last_rate_published_before_it(db: PgPool) {
    let db = testkit::runtime_pool(&db, 2).await;
    let http = reqwest::Client::new();
    let (url, asked) = ecb_answers(StatusCode::OK, CHRISTMAS).await;
    let monday = ecb::rate_for(&db, &http, &url, Currency::Czk, d(12, 28))
        .await
        .unwrap();
    assert_eq!(
        (monday.currency, monday.fixing_date, monday.rate_micro),
        (Currency::Czk, d(12, 24), 24_493_000)
    );
    assert_eq!(
        *asked.lock().unwrap(),
        [
            "D.CZK.EUR.SP00.A?startPeriod=2026-12-14&endPeriod=2026-12-27\
             &detail=dataonly&format=csvdata"
        ]
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_rate_of_the_tax_point_day_itself_is_never_used(db: PgPool) {
    let db = testkit::runtime_pool(&db, 2).await;
    let http = reqwest::Client::new();
    let (url, asked) = ecb_answers(StatusCode::OK, CHRISTMAS).await;
    let rate = async |day| {
        let rate = ecb::rate_for(&db, &http, &url, Currency::Czk, day)
            .await
            .unwrap();
        (rate.fixing_date, rate.rate_micro)
    };
    assert_eq!(rate(d(12, 24)).await, (d(12, 23), 24_470_000));
    assert_eq!(rate(d(12, 24)).await, (d(12, 23), 24_470_000));
    assert_eq!(asked.lock().unwrap().len(), 1, "the stored rate is reused");
}

#[sqlx::test(migrations = "../../migrations")]
async fn no_rate_or_an_unreadable_answer_is_unavailable(db: PgPool) {
    let db = testkit::runtime_pool(&db, 2).await;
    let http = reqwest::Client::new();
    for (status, body) in [
        (StatusCode::NOT_FOUND, "No results found."),
        (StatusCode::OK, "<html>maintenance</html>"),
        (StatusCode::OK, "TIME_PERIOD,OBS_VALUE\n2026-12-24,-1\n"),
        (StatusCode::OK, "TIME_PERIOD,OBS_VALUE\n2026-12-24,0\n"),
        (StatusCode::OK, "TIME_PERIOD,OBS_VALUE\n"),
    ] {
        let (url, _) = ecb_answers(status, body).await;
        let error = ecb::rate_for(&db, &http, &url, Currency::Czk, d(12, 28))
            .await
            .unwrap_err();
        assert!(
            matches!(error, platform::Error::Unavailable(_)),
            "{body}: {error}"
        );
    }
}
