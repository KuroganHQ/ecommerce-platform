use chrono::{DateTime, Utc};
use hmac::{Hmac, KeyInit, Mac};
use platform::Error;
use platform::config::{StripeConfig, StripeMode};
use serde_json::Value;
use sha2::Sha256;
use uuid::Uuid;

use super::events::{succeeded, text};
use crate::payments::provider::Cancel;

/// `Stripe-Signature` timestamps older than this are refused (Stripe's default tolerance).
const TOLERANCE_SECS: i64 = 300;
const EXCLUDED_METHODS: &str = "excluded_payment_method_types";
const API_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// The Stripe API client. Not `Debug`: it holds the secret key and the webhook secret.
#[derive(Clone)]
pub struct Stripe {
    mode: StripeMode,
    api: String,
    secret_key: String,
    publishable_key: Option<String>,
    webhook_secret: Vec<u8>,
    http: reqwest::Client,
}

impl std::fmt::Debug for Stripe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Stripe {{ mode: {:?}, .. }}", self.mode)
    }
}

/// A PaymentIntent as far as checkout cares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentIntent {
    pub id: String,
    pub client_secret: Option<String>,
    pub status: Option<String>,
}

impl PaymentIntent {
    fn of(v: &Value) -> Result<Self, Error> {
        Ok(Self {
            id: Stripe::str_field(v, "id")?,
            client_secret: text(v, "client_secret").map(str::to_owned),
            status: text(v, "status").map(str::to_owned),
        })
    }

    pub(super) fn customer_is_done(&self) -> bool {
        matches!(self.status.as_deref(), Some("processing" | "succeeded"))
    }
}

pub(super) struct Host {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub wallets_active: bool,
}

impl Host {
    fn of(v: &Value) -> Result<Self, Error> {
        let active = |wallet| v.pointer(wallet).and_then(Value::as_str) == Some("active");
        Ok(Self {
            id: Stripe::str_field(v, "id")?,
            name: Stripe::str_field(v, "domain_name")?,
            enabled: v.get("enabled").and_then(Value::as_bool) != Some(false),
            wallets_active: active("/apple_pay/status") && active("/google_pay/status"),
        })
    }
}

struct Refusal {
    error: Error,
    param: Option<String>,
}

impl From<Error> for Refusal {
    fn from(error: Error) -> Self {
        Self { error, param: None }
    }
}

impl Stripe {
    pub fn new(cfg: &StripeConfig, http: reqwest::Client) -> Self {
        Self {
            mode: cfg.mode,
            api: cfg.api_url.as_str().trim_end_matches('/').to_owned(),
            secret_key: cfg.secret_key.clone(),
            publishable_key: cfg.publishable_key.clone(),
            webhook_secret: cfg.webhook_secret.clone().into_bytes(),
            http,
        }
    }

    pub fn mode(&self) -> StripeMode {
        self.mode
    }

    pub fn simulator(&self) -> bool {
        self.mode == StripeMode::Simulator
    }

    /// Events and accounts of this platform carry this livemode flag.
    pub fn livemode(&self) -> bool {
        self.mode == StripeMode::Live
    }

    pub fn publishable_key(&self) -> Option<&str> {
        self.publishable_key.as_deref()
    }

    pub fn with_webhook_secret(&self, secret: &str) -> Self {
        Self {
            webhook_secret: secret.as_bytes().to_vec(),
            ..self.clone()
        }
    }

    pub fn with_api(&self, url: &reqwest::Url) -> Self {
        Self {
            api: url.as_str().trim_end_matches('/').to_owned(),
            ..self.clone()
        }
    }

    pub(crate) async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        account: Option<&str>,
        idempotency_key: Option<&str>,
        form: &[(String, String)],
    ) -> Result<Value, Error> {
        let answer = self.send(method, path, account, idempotency_key, form);
        answer.await.map_err(|refused| refused.error)
    }

    async fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        account: Option<&str>,
        idempotency_key: Option<&str>,
        form: &[(String, String)],
    ) -> Result<Value, Refusal> {
        let mut req = self
            .http
            .request(method.clone(), format!("{}{path}", self.api))
            .basic_auth(&self.secret_key, None::<&str>)
            .timeout(API_TIMEOUT);
        if let Some(a) = account {
            req = req.header("Stripe-Account", a);
        }
        if let Some(k) = idempotency_key {
            req = req.header("Idempotency-Key", k);
        }
        if method == reqwest::Method::POST {
            req = req.form(form);
        }
        let res = req
            .send()
            .await
            .map_err(|e| Error::Unavailable(format!("stripe: {}", e.without_url())))?;
        let status = res.status();
        let body: Value = res
            .json()
            .await
            .map_err(|e| Error::Unavailable(format!("stripe: {}", e.without_url())))?;
        if !status.is_success() {
            let code = body
                .pointer("/error/code")
                .or_else(|| body.pointer("/error/type"))
                .and_then(Value::as_str)
                .unwrap_or("error");
            tracing::warn!(%status, code, path, "stripe API error");
            // A 4xx (other than a rate limit or an idempotency clash) is a definite refusal;
            // anything else leaves the outcome unknown.
            let definite = status.is_client_error()
                && status != reqwest::StatusCode::TOO_MANY_REQUESTS
                && status != reqwest::StatusCode::CONFLICT;
            let error = if definite {
                Error::Conflict {
                    code: "provider_rejected",
                    detail: format!("stripe: {code}"),
                }
            } else {
                Error::Unavailable(format!("stripe: {code}"))
            };
            let param = body.pointer("/error/param").and_then(Value::as_str);
            let param = param.filter(|_| definite).map(str::to_owned);
            return Err(Refusal { error, param });
        }
        Ok(body)
    }

    pub(crate) fn str_field(v: &Value, field: &str) -> Result<String, Error> {
        v.get(field)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| Error::Unavailable(format!("stripe: response without {field}")))
    }

    /// A PaymentIntent for an attempt on the connected account (A10: the attempt id is the
    /// idempotency key, so a retried init returns the same intent).
    pub async fn create_intent(
        &self,
        account: &str,
        attempt: &IntentRequest,
    ) -> Result<PaymentIntent, Error> {
        let mut form = vec![
            ("amount".to_owned(), attempt.amount_minor.to_string()),
            ("currency".to_owned(), attempt.currency.to_ascii_lowercase()),
            (
                "automatic_payment_methods[enabled]".to_owned(),
                "true".to_owned(),
            ),
            (
                "metadata[attempt_id]".to_owned(),
                attempt.attempt_id.to_string(),
            ),
            (
                "metadata[order_id]".to_owned(),
                attempt.order_id.to_string(),
            ),
            (
                "metadata[tenant_id]".to_owned(),
                attempt.tenant_id.to_string(),
            ),
            ("description".to_owned(), attempt.description.clone()),
        ];
        if attempt.application_fee_minor > 0 {
            form.push((
                "application_fee_amount".to_owned(),
                attempt.application_fee_minor.to_string(),
            ));
        }
        let taken = form.len();
        // SEPA debit confirms after days, long after our order ran out.
        for method in ["sepa_debit", "klarna", "paypal"] {
            form.push((format!("{EXCLUDED_METHODS}[]"), method.to_owned()));
        }
        let key = attempt.attempt_id.to_string();
        let start = async |form: &[(String, String)]| {
            let path = "/v1/payment_intents";
            self.send(reqwest::Method::POST, path, Some(account), Some(&key), form)
                .await
        };
        let answer = match start(&form).await {
            Err(r)
                if r.param
                    .as_deref()
                    .is_some_and(|p| p.starts_with(EXCLUDED_METHODS)) =>
            {
                tracing::warn!("this Stripe API version cannot exclude payment methods");
                start(&form[..taken]).await
            }
            answer => answer,
        };
        PaymentIntent::of(&answer.map_err(|refused| refused.error)?)
    }

    pub(super) async fn cancel_intent(&self, account: &str, id: &str) -> Result<Cancel, Error> {
        let path = format!("/v1/payment_intents/{id}");
        let Err(refused) = self
            .call(
                reqwest::Method::POST,
                &format!("{path}/cancel"),
                Some(account),
                None,
                &[],
            )
            .await
        else {
            return Ok(Cancel::Cancelled);
        };
        let intent = self
            .call(reqwest::Method::GET, &path, Some(account), None, &[])
            .await?;
        match text(&intent, "status") {
            Some("canceled") => return Ok(Cancel::Cancelled),
            Some("succeeded") => {
                let success = succeeded(account, intent);
                return Ok(Cancel::AlreadyPaid { success });
            }
            _ => {}
        }
        match refused {
            Error::Conflict { .. } => Ok(Cancel::TooLate),
            unknown => Err(unknown),
        }
    }

    pub async fn retrieve_intent(&self, account: &str, id: &str) -> Result<PaymentIntent, Error> {
        if !id.starts_with("pi_") || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(Error::Internal("stored PaymentIntent id".into()));
        }
        let v = self
            .call(
                reqwest::Method::GET,
                &format!("/v1/payment_intents/{id}"),
                Some(account),
                None,
                &[],
            )
            .await?;
        PaymentIntent::of(&v)
    }

    /// A connected account for Stripe-hosted onboarding (idempotent per tenant for 24 h).
    pub(super) async fn create_account(
        &self,
        tenant_id: Uuid,
        country: &str,
    ) -> Result<String, Error> {
        let v = self
            .call(
                reqwest::Method::POST,
                "/v1/accounts",
                None,
                Some(&format!("account:{tenant_id}")),
                &[
                    ("type".to_owned(), "standard".to_owned()),
                    ("country".to_owned(), country.to_owned()),
                    ("metadata[tenant_id]".to_owned(), tenant_id.to_string()),
                ],
            )
            .await?;
        Self::str_field(&v, "id")
    }

    pub(super) async fn account_link(
        &self,
        account: &str,
        refresh_url: &str,
        return_url: &str,
    ) -> Result<String, Error> {
        let v = self
            .call(
                reqwest::Method::POST,
                "/v1/account_links",
                None,
                None,
                &[
                    ("account".to_owned(), account.to_owned()),
                    ("refresh_url".to_owned(), refresh_url.to_owned()),
                    ("return_url".to_owned(), return_url.to_owned()),
                    ("type".to_owned(), "account_onboarding".to_owned()),
                ],
            )
            .await?;
        Self::str_field(&v, "url")
    }

    pub(super) async fn retrieve_account(&self, account: &str) -> Result<Value, Error> {
        self.call(
            reqwest::Method::GET,
            &format!("/v1/accounts/{account}"),
            None,
            None,
            &[],
        )
        .await
    }

    pub(super) async fn hosts(&self, account: &str) -> Result<Vec<Host>, Error> {
        let mut hosts = Vec::new();
        let mut path = "/v1/payment_method_domains?limit=100".to_owned();
        for _ in 0..100 {
            let get = reqwest::Method::GET;
            let page = self.call(get, &path, Some(account), None, &[]).await?;
            let data = page.get("data").and_then(Value::as_array);
            for host in data.into_iter().flatten() {
                hosts.push(Host::of(host)?);
            }
            let more = page.get("has_more").and_then(Value::as_bool) == Some(true);
            match data.and_then(|d| text(d.last()?, "id")).filter(|_| more) {
                Some(last) => {
                    path = format!("/v1/payment_method_domains?limit=100&starting_after={last}");
                }
                None => return Ok(hosts),
            }
        }
        Err(Error::Unavailable("stripe: too many hosts".into()))
    }

    pub(super) async fn add_host(&self, account: &str, host: &str) -> Result<Host, Error> {
        let form = [("domain_name".to_owned(), host.to_owned())];
        let (post, path) = (reqwest::Method::POST, "/v1/payment_method_domains");
        Host::of(&self.call(post, path, Some(account), None, &form).await?)
    }

    pub(super) async fn validate_host(&self, account: &str, id: &str) -> Result<Host, Error> {
        let path = format!("/v1/payment_method_domains/{id}/validate");
        let post = reqwest::Method::POST;
        Host::of(&self.call(post, &path, Some(account), None, &[]).await?)
    }

    /// Refunds (part of) a PaymentIntent on the connected account, the application fee
    /// proportionally (A11). `refund_id` is the idempotency key.
    pub async fn refund(
        &self,
        account: &str,
        payment_intent: &str,
        amount_minor: i64,
        refund_id: Uuid,
    ) -> Result<(String, String), Error> {
        let v = self
            .call(
                reqwest::Method::POST,
                "/v1/refunds",
                Some(account),
                Some(&refund_id.to_string()),
                &[
                    ("payment_intent".to_owned(), payment_intent.to_owned()),
                    ("amount".to_owned(), amount_minor.to_string()),
                    ("refund_application_fee".to_owned(), "true".to_owned()),
                    ("metadata[refund_id]".to_owned(), refund_id.to_string()),
                ],
            )
            .await?;
        Ok((Self::str_field(&v, "id")?, Self::str_field(&v, "status")?))
    }

    /// Our refund (by `metadata.refund_id`) among the PaymentIntent's refunds, if Stripe has it.
    pub async fn find_refund(
        &self,
        account: &str,
        payment_intent: &str,
        refund_id: Uuid,
    ) -> Result<Option<(String, String)>, Error> {
        if !payment_intent.starts_with("pi_")
            || !payment_intent
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err(Error::Internal("stored PaymentIntent id".into()));
        }
        let ours = refund_id.to_string();
        // Every page (Stripe lists newest first, 100 per page): absence must be certain before
        // the caller creates the refund again.
        let mut after: Option<String> = None;
        for _ in 0..100 {
            let cursor = after
                .as_deref()
                .map(|a| format!("&starting_after={a}"))
                .unwrap_or_default();
            let list = self
                .call(
                    reqwest::Method::GET,
                    &format!("/v1/refunds?payment_intent={payment_intent}&limit=100{cursor}"),
                    Some(account),
                    None,
                    &[],
                )
                .await?;
            let data = list.get("data").and_then(Value::as_array);
            let found = data
                .into_iter()
                .flatten()
                .find(|r| r.pointer("/metadata/refund_id").and_then(Value::as_str) == Some(&ours));
            if let Some(r) = found {
                return Ok(Some((
                    Self::str_field(r, "id")?,
                    Self::str_field(r, "status")?,
                )));
            }
            let more = list.get("has_more").and_then(Value::as_bool) == Some(true);
            let last = data
                .and_then(|d| d.last())
                .and_then(|r| r.get("id"))
                .and_then(Value::as_str)
                .filter(|id| id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
            match (more, last) {
                (true, Some(id)) => after = Some(id.to_owned()),
                _ => return Ok(None),
            }
        }
        Err(Error::Unavailable("too many refunds to search".into()))
    }

    // -----------------------------------------------------------------------------------
    // Webhook signatures (`Stripe-Signature: t=<unix>,v1=<hex HMAC-SHA256(secret, "t.body")>`)

    fn mac(&self, ts: i64, body: &[u8]) -> Result<Hmac<Sha256>, Error> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.webhook_secret)
            .map_err(|e| Error::Internal(format!("webhook key: {e}")))?;
        mac.update(ts.to_string().as_bytes());
        mac.update(b".");
        mac.update(body);
        Ok(mac)
    }

    /// A `Stripe-Signature` header for `body` (the simulator, tests).
    pub fn sign(&self, body: &[u8], now: DateTime<Utc>) -> Result<String, Error> {
        let ts = now.timestamp();
        Ok(format!(
            "t={ts},v1={}",
            hex::encode(self.mac(ts, body)?.finalize().into_bytes())
        ))
    }

    /// Verifies the header in constant time: any `v1` signature may match (Stripe sends one
    /// per active secret during rotation); the timestamp must be within the tolerance.
    pub fn verify(&self, header: &str, body: &[u8], now: DateTime<Utc>) -> Result<(), Error> {
        let bad = || Error::Unauthorized {
            code: "invalid_signature",
        };
        let mut ts = None;
        let mut sigs = Vec::new();
        for part in header.split(',') {
            match part.trim().split_once('=') {
                Some(("t", v)) => ts = v.parse::<i64>().ok(),
                Some(("v1", v)) => sigs.extend(hex::decode(v).ok()),
                _ => {}
            }
        }
        let ts = ts.ok_or_else(bad)?;
        if sigs.is_empty() || (now.timestamp() - ts).abs() > TOLERANCE_SECS {
            return Err(bad());
        }
        for sig in sigs {
            if self.mac(ts, body)?.verify_slice(&sig).is_ok() {
                return Ok(());
            }
        }
        Err(bad())
    }
}

/// What a PaymentIntent needs.
#[derive(Debug, Clone)]
pub struct IntentRequest {
    pub tenant_id: Uuid,
    pub order_id: Uuid,
    pub attempt_id: Uuid,
    pub amount_minor: i64,
    pub currency: String,
    pub application_fee_minor: i64,
    pub description: String,
}

/// `application_fee_amount = total × bps / 10000` (rounded down, never negative).
pub fn application_fee(total_minor: i64, bps: i32) -> i64 {
    (i128::from(total_minor) * i128::from(bps.clamp(0, 10_000)) / 10_000)
        .try_into()
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn stripe(mode: StripeMode) -> Stripe {
        Stripe::new(
            &StripeConfig {
                mode,
                api_url: "http://localhost:1/".parse().unwrap(),
                secret_key: "sk_test_x".into(),
                publishable_key: None,
                webhook_secret: "whsec_test_secret_123".into(),
            },
            reqwest::Client::new(),
        )
    }

    #[test]
    fn signatures_use_the_stripe_scheme() {
        let s = stripe(StripeMode::Test);
        let now = Utc::now();
        let body = br#"{"id":"evt_1"}"#;
        let header = s.sign(body, now).unwrap();
        // Stripe's documented scheme: HMAC-SHA256(secret, "<t>.<payload>") as hex.
        let mut mac = Hmac::<Sha256>::new_from_slice(b"whsec_test_secret_123").unwrap();
        mac.update(format!("{}.", now.timestamp()).as_bytes());
        mac.update(body);
        let expected = hex::encode(mac.finalize().into_bytes());
        assert_eq!(header, format!("t={},v1={expected}", now.timestamp()));
        assert!(s.verify(&header, body, now).is_ok());
        // Rotation: another v1 first, the valid one second.
        let rotated = format!(
            "t={},v1={},v1={expected},v0=abc",
            now.timestamp(),
            "00".repeat(32)
        );
        assert!(s.verify(&rotated, body, now).is_ok());
        assert!(
            s.verify(&header, br#"{"id":"evt_2"}"#, now).is_err(),
            "tampered"
        );
        assert!(
            s.verify(&header, body, now + Duration::seconds(301))
                .is_err(),
            "stale"
        );
        assert!(
            s.verify(&header, body, now - Duration::seconds(301))
                .is_err(),
            "future"
        );
        let mut other = stripe(StripeMode::Test);
        other.webhook_secret = b"whsec_other".to_vec();
        assert!(other.verify(&header, body, now).is_err(), "wrong secret");
        for junk in [
            "",
            "t=1",
            "v1=00",
            "t=x,v1=zz",
            &format!("t={}", now.timestamp()),
        ] {
            assert!(s.verify(junk, body, now).is_err(), "{junk}");
        }
    }

    #[test]
    fn application_fees() {
        assert_eq!(application_fee(12_345, 0), 0);
        assert_eq!(application_fee(12_345, 150), 185);
        assert_eq!(application_fee(10_000, 10_000), 10_000);
        assert_eq!(application_fee(10_000, 20_000), 10_000, "clamped");
        assert_eq!(application_fee(10_000, -5), 0);
    }

    #[test]
    fn modes() {
        assert!(stripe(StripeMode::Simulator).simulator());
        assert!(!stripe(StripeMode::Test).livemode());
        assert!(stripe(StripeMode::Live).livemode());
    }
}
