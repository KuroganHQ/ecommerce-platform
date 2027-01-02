use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::{Json, Router, routing::get};
use commerce::domain_checks::{self, Checker, RecordStatus};
use commerce::feeds::export;
use commerce::markets::{self, NewMarket, TaxMode};
use commerce::storefront::{self, PublicUrls};
use commerce::tenancy::{self, DomainState, NewTenant, ShopDomain};
use platform::Error;
use platform::config::DomainConfig;
use platform::db::tenant_tx;
use platform::http::SafeClient;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const HOST: &str = "www.lnen.example";
const TARGET: &str = "shops.platform.test";
const OWNER: &str = "user-owner";

#[derive(Default)]
struct Internet {
    dns: HashMap<(String, u16), Vec<(u16, String)>>,
    certificates: Vec<String>,
    down: bool,
    servfail: bool,
}

#[derive(Clone, Default)]
struct Net(Arc<Mutex<Internet>>);

impl Net {
    fn set(&self, name: &str, query: u16, answers: &[(u16, &str)]) {
        let answers = answers.iter().map(|(k, d)| (*k, (*d).to_owned())).collect();
        self.0
            .lock()
            .unwrap()
            .dns
            .insert((name.to_owned(), query), answers);
    }

    fn alias(&self, name: &str) {
        self.set(name, 1, &[(5, &format!("{TARGET}.")), (1, "192.0.2.10")]);
    }
}

async fn dns(
    State(net): State<Net>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    let net = net.0.lock().unwrap();
    if net.down {
        return Err(StatusCode::BAD_GATEWAY);
    }
    let key = (q["name"].clone(), q["type"].parse().unwrap());
    let answers: Vec<Value> = net
        .dns
        .get(&key)
        .into_iter()
        .flatten()
        .map(|(kind, data)| json!({ "name": q["name"], "type": kind, "TTL": 60, "data": data }))
        .collect();
    if net.servfail {
        return Ok(Json(json!({ "Status": 2 })));
    }
    Ok(Json(json!({ "Status": 0, "Answer": answers })))
}

async fn certificate(
    State(net): State<Net>,
    Query(q): Query<HashMap<String, String>>,
) -> StatusCode {
    match net.0.lock().unwrap().certificates.contains(&q["host"]) {
        true => StatusCode::OK,
        false => StatusCode::NOT_FOUND,
    }
}

struct Shop {
    owner: PgPool,
    db: PgPool,
    net: Net,
    cfg: DomainConfig,
    checker: Checker,
    tenant: Uuid,
    market: Uuid,
}

impl Shop {
    async fn new(owner: &PgPool) -> Self {
        let db = testkit::runtime_pool(owner, 3).await;
        let created = tenancy::create_tenant(
            &db,
            &NewTenant {
                slug: "alpha",
                name: "Alpha",
                owner_user_id: OWNER,
                owner_email: "owner@example.test",
                signup_user_id: None,
                home: &commerce::markets::CZECHIA,
                shop_domain: "localhost",
                moving_from: None,
                trial: false,
            },
        )
        .await
        .unwrap();
        let net = Net::default();
        net.set(TARGET, 1, &[(1, "192.0.2.10")]);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://localhost:{}", listener.local_addr().unwrap().port());
        let app = Router::new()
            .route("/dns", get(dns))
            .route("/certificate", get(certificate))
            .with_state(net.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let cfg = DomainConfig {
            shop_domain: "localhost".into(),
            cname_target: Some(TARGET.into()),
            apex_addresses: vec![],
            dns_query_url: format!("{base}/dns").parse().unwrap(),
            certificate_check_url: Some(format!("{base}/certificate").parse().unwrap()),
            local_names: false,
        };
        let fetch = SafeClient::new(["localhost".to_owned()]).unwrap();
        Self {
            owner: owner.clone(),
            checker: Checker::new(cfg.clone(), fetch).unwrap(),
            db,
            net,
            cfg,
            tenant: created.tenant_id,
            market: created.market_id,
        }
    }

    async fn add(&self, host: &str) -> tenancy::Domain {
        let mut tx = tenant_tx(&self.db, self.tenant).await.unwrap();
        let d = tenancy::add_market_domain(&mut tx, OWNER, self.market, host, false)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        d
    }

    async fn queued(&self) -> Value {
        sqlx::query_scalar(
            "SELECT payload FROM queue.jobs WHERE kind = 'domains.check' ORDER BY id DESC LIMIT 1",
        )
        .fetch_one(&self.owner)
        .await
        .unwrap()
    }

    async fn check(&self) -> Result<(), Error> {
        let payload = self.queued().await;
        domain_checks::run(&self.db, &self.checker, self.tenant, &payload).await
    }

    async fn check_now(&self, host: &str) -> Result<(), &'static str> {
        let mut tx = tenant_tx(&self.db, self.tenant).await.unwrap();
        domain_checks::check_now(&mut tx, host)
            .await
            .map_err(|e| e.code())?;
        tx.commit().await.unwrap();
        Ok(())
    }

    async fn a_minute_later(&self) {
        sqlx::query("UPDATE platform.domains SET checked_at = checked_at - interval '1 minute'")
            .execute(&self.owner)
            .await
            .unwrap();
    }

    async fn get(&self, host: &str) -> ShopDomain {
        let mut tx = tenant_tx(&self.db, self.tenant).await.unwrap();
        tenancy::domains(&mut tx, &self.cfg)
            .await
            .unwrap()
            .into_iter()
            .find(|d| d.hostname == host)
            .unwrap()
    }

    async fn main(&self) -> String {
        let mut tx = tenant_tx(&self.db, self.tenant).await.unwrap();
        let all = tenancy::domains(&mut tx, &self.cfg).await.unwrap();
        all.into_iter().find(|d| d.is_main).unwrap().hostname
    }

    async fn working(&self, host: &str) {
        let d = self.add(host).await;
        self.net.set(
            &d.txt_name(),
            16,
            &[(16, &format!("\"{}\"", d.txt_value()))],
        );
        for name in [host.to_owned(), format!("checkout.{host}")] {
            self.net.alias(&name);
            self.net.0.lock().unwrap().certificates.push(name);
        }
        self.check().await.unwrap();
        assert_eq!(self.get(host).await.state, DomainState::Working);
    }

    async fn make_main(&self, host: &str) -> Result<(), &'static str> {
        let mut tx = tenant_tx(&self.db, self.tenant).await.unwrap();
        tenancy::make_main_domain(&mut tx, OWNER, host)
            .await
            .map_err(|e| e.code())?;
        tx.commit().await.unwrap();
        Ok(())
    }

    async fn remove(&self, host: &str) -> Result<(), &'static str> {
        let mut tx = tenant_tx(&self.db, self.tenant).await.unwrap();
        tenancy::remove_domain(&mut tx, OWNER, host)
            .await
            .map_err(|e| e.code())?;
        tx.commit().await.unwrap();
        Ok(())
    }

    async fn redirect_of(&self, host: &str) -> Option<String> {
        tenancy::resolve_host(&self.db, host)
            .await
            .unwrap()
            .unwrap()
            .redirect_hostname
    }
}

fn statuses(d: &ShopDomain) -> Vec<(RecordStatus, Vec<String>)> {
    d.records
        .iter()
        .map(|r| (r.status, r.found.clone()))
        .collect()
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_domain_is_checked_until_it_works_and_says_what_is_wrong(owner: PgPool) {
    let shop = Shop::new(&owner).await;
    let checkout = format!("checkout.{HOST}");
    let added = shop.add(HOST).await;
    let d = shop.get(HOST).await;
    assert_eq!(d.state, DomainState::WaitingDns);
    assert!(
        d.records
            .iter()
            .all(|r| r.status == RecordStatus::Unchecked)
    );

    shop.net.set(HOST, 1, &[(1, "198.51.100.7")]);
    shop.net
        .set(&checkout, 1, &[(5, "old.example."), (1, "198.51.100.8")]);
    shop.check().await.unwrap();
    let d = shop.get(HOST).await;
    assert_eq!(d.state, DomainState::WaitingDns);
    assert_eq!(
        statuses(&d),
        [
            (RecordStatus::Missing, vec![]),
            (RecordStatus::Other, vec!["198.51.100.7".into()]),
            (RecordStatus::Other, vec!["old.example".into()]),
        ]
    );
    assert!(d.checked_at.is_some() && d.next_check_at > d.checked_at);

    let value = format!("\"{}\"", added.txt_value());
    shop.net.set(&added.txt_name(), 16, &[(16, &value)]);
    shop.check().await.unwrap();
    let d = shop.get(HOST).await;
    assert_eq!(d.state, DomainState::WaitingDns);
    assert_eq!(d.records[0].status, RecordStatus::Ok);

    shop.net.alias(HOST);
    shop.net.alias(&checkout);
    shop.net.0.lock().unwrap().certificates = vec![HOST.into()];
    shop.check().await.unwrap();
    assert_eq!(shop.get(HOST).await.state, DomainState::WaitingCertificate);

    shop.net.0.lock().unwrap().certificates.push(checkout);
    shop.check().await.unwrap();
    let d = shop.get(HOST).await;
    assert_eq!(d.state, DomainState::Working);
    assert_eq!(d.next_check_at, None, "a working domain is not polled");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_address_without_cname_must_be_only_ours(owner: PgPool) {
    let shop = Shop::new(&owner).await;
    shop.add(HOST).await;
    shop.net.set(HOST, 1, &[(1, "192.0.2.10")]);
    shop.check().await.unwrap();
    assert_eq!(shop.get(HOST).await.records[1].status, RecordStatus::Ok);
    shop.net.set(HOST, 28, &[(28, "2001:db8::7")]);
    shop.check().await.unwrap();
    let r = &shop.get(HOST).await.records[1];
    assert_eq!(r.status, RecordStatus::Other);
    assert!(r.found.contains(&"2001:db8::7".to_owned()));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_failed_lookup_changes_nothing(owner: PgPool) {
    let shop = Shop::new(&owner).await;
    shop.working(HOST).await;
    shop.a_minute_later().await;
    shop.check_now(HOST).await.unwrap();
    for no_answer in [(|net| net.down = true) as fn(&mut Internet), |net| {
        (net.down, net.servfail) = (false, true)
    }] {
        no_answer(&mut shop.net.0.lock().unwrap());
        let checked = shop.check().await.map_err(|e| e.code());
        assert_eq!(checked, Err("service_unavailable"));
        assert_eq!(shop.get(HOST).await.state, DomainState::Working);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn check_now_is_limited_and_replaces_the_queued_check(owner: PgPool) {
    let shop = Shop::new(&owner).await;
    shop.add(HOST).await;
    assert_eq!(shop.check_now(HOST).await, Err("checked_just_now"));
    assert_eq!(shop.check_now("alpha.localhost").await, Err("not_found"));
    assert_eq!(shop.check_now("unknown.example").await, Err("not_found"));

    shop.check().await.unwrap();
    assert_eq!(shop.check_now(HOST).await, Err("checked_just_now"));
    let replaced = shop.queued().await;
    shop.a_minute_later().await;
    assert_eq!(shop.check_now(HOST).await, Ok(()));
    let before = shop.get(HOST).await.checked_at;
    domain_checks::run(&shop.db, &shop.checker, shop.tenant, &replaced)
        .await
        .unwrap();
    assert_eq!(shop.get(HOST).await.checked_at, before);
    shop.check().await.unwrap();
    assert!(shop.get(HOST).await.checked_at > before);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_main_domain_takes_the_redirects_and_the_links(owner: PgPool) {
    let shop = Shop::new(&owner).await;
    shop.add(HOST).await;
    assert_eq!(shop.make_main(HOST).await, Err("domain_not_ready"));
    shop.remove(HOST).await.unwrap();

    shop.working(HOST).await;
    assert_eq!(shop.main().await, "alpha.localhost", "the owner decides");
    assert_eq!(shop.redirect_of("alpha.localhost").await, None);
    assert_eq!(shop.redirect_of(HOST).await, None);

    shop.make_main(HOST).await.unwrap();
    assert_eq!(
        shop.redirect_of("alpha.localhost").await.as_deref(),
        Some(HOST)
    );
    assert_eq!(shop.redirect_of(HOST).await, None);
    let urls = PublicUrls::default();
    let mut tx = tenant_tx(&shop.db, shop.tenant).await.unwrap();
    let feeds = export::list(&mut tx, &urls).await.unwrap().items;
    assert!(!feeds.is_empty());
    assert!(feeds.iter().all(|f| f.url.as_ref().unwrap().contains(HOST)));
    let ctx = storefront::context(&mut tx, &urls, shop.market, None, chrono::Utc::now())
        .await
        .unwrap();
    assert!(ctx.url("/").contains(HOST), "canonical and email links");
    drop(tx);

    shop.net.set(HOST, 1, &[(1, "198.51.100.7")]);
    shop.a_minute_later().await;
    shop.check_now(HOST).await.unwrap();
    shop.check().await.unwrap();
    assert_eq!(shop.redirect_of("alpha.localhost").await, None);
}

#[sqlx::test(migrations = "../../migrations")]
async fn removing_a_domain_never_leaves_the_shop_without_a_main_one(owner: PgPool) {
    let shop = Shop::new(&owner).await;
    let second = "eshop.lnen.example";
    shop.working(HOST).await;
    shop.working(second).await;
    shop.make_main(HOST).await.unwrap();

    assert_eq!(shop.remove(HOST).await, Err("main_domain"));
    assert_eq!(shop.remove("alpha.localhost").await, Err("platform_domain"));
    shop.remove(second).await.unwrap();
    assert!(
        tenancy::resolve_host(&shop.db, second)
            .await
            .unwrap()
            .is_none()
    );
    shop.remove(HOST).await.unwrap();
    assert_eq!(shop.main().await, "alpha.localhost");

    shop.working(HOST).await;
    let mut tx = tenant_tx(&shop.db, shop.tenant).await.unwrap();
    let actions: Vec<String> =
        sqlx::query_scalar("SELECT action FROM audit_log WHERE action LIKE 'domain.%'")
            .fetch_all(&mut *tx)
            .await
            .unwrap();
    for action in ["added", "verified", "made_main", "removed"] {
        assert!(actions.contains(&format!("domain.{action}")), "{action}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_market_without_a_platform_address_keeps_a_main_domain(owner: PgPool) {
    let mut shop = Shop::new(&owner).await;
    let mut tx = tenant_tx(&shop.db, shop.tenant).await.unwrap();
    let sk = NewMarket {
        code: "sk".into(),
        name: "Slovensko".into(),
        country_codes: vec!["SK".into()],
        currency: "EUR".into(),
        default_locale: "sk".into(),
        locales: vec!["sk".into()],
        tax_mode: TaxMode::Gross,
        is_default: false,
    };
    shop.market = markets::create(&mut tx, OWNER, &sk).await.unwrap().id;
    tx.commit().await.unwrap();
    shop.working(HOST).await;
    assert!(shop.get(HOST).await.is_main);

    let waiting = "eshop.lnen.example";
    let d = shop.add(waiting).await;
    let value = format!("\"{}\"", d.txt_value());
    shop.net.set(&d.txt_name(), 16, &[(16, &value)]);
    shop.net.alias(waiting);
    shop.net.alias(&format!("checkout.{waiting}"));
    shop.check().await.unwrap();
    let state = shop.get(waiting).await.state;
    assert_eq!(state, DomainState::WaitingCertificate);

    assert_eq!(shop.remove(HOST).await, Err("main_domain"));
    shop.remove(waiting).await.unwrap();
    shop.add("typed-in.lnen.example").await;
    shop.remove(HOST).await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn names_no_shop_can_use_are_refused(owner: PgPool) {
    let shop = Shop::new(&owner).await;
    for (host, code) in [
        ("192.0.2.1", "invalid_hostname"),
        ("*.lnen.example", "invalid_hostname"),
        ("lnen", "invalid_hostname"),
        ("co.uk", "invalid_hostname"),
        ("checkout.lnen.example", "reserved_hostname"),
        ("preview-1--lnen.example", "reserved_hostname"),
    ] {
        let mut tx = tenant_tx(&shop.db, shop.tenant).await.unwrap();
        let err = tenancy::add_market_domain(&mut tx, OWNER, shop.market, host, false)
            .await
            .unwrap_err();
        assert_eq!(err.code(), code, "{host}");
    }
}

#[sqlx::test(migrations = false)]
async fn the_migration_frees_names_nobody_proved(db: PgPool) {
    testkit::unmigrated(&db).await;
    let migrator = sqlx::migrate!("../../migrations");
    migrator.run_to(20261029002300, &db).await.unwrap();
    let runtime = testkit::runtime_pool(&db, 2).await;
    let (tenant, market) = testkit::tenant(&runtime, "demo").await;
    sqlx::query(
        "INSERT INTO platform.domains (hostname, tenant_id, market_id, is_primary, verified_at)
         VALUES ('demo.localhost', $1, $2, true, now()), ('own.example.cz', $1, $2, false, now()),
                ('typed-in.example.cz', $1, $2, false, NULL),
                ('issued.example.cz', $1, $2, false, NULL)",
    )
    .bind(tenant)
    .bind(market)
    .execute(&db)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE platform.hostname_claims SET platform_issued = true
         WHERE hostname = 'issued.example.cz'",
    )
    .execute(&db)
    .await
    .unwrap();
    migrator.run(&db).await.unwrap();
    let kept = async |query: &'static str| -> Vec<String> {
        sqlx::query_scalar(query).fetch_all(&db).await.unwrap()
    };
    assert_eq!(
        kept("SELECT hostname FROM platform.hostname_claims ORDER BY hostname").await,
        ["demo.localhost", "issued.example.cz", "own.example.cz"]
    );
    assert_eq!(
        kept("SELECT hostname FROM platform.checkout_origins ORDER BY hostname").await,
        ["demo.localhost", "own.example.cz"]
    );
    assert_eq!(kept("SELECT hostname FROM platform.domains").await.len(), 4);
}
