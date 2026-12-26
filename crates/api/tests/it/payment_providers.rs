use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use commerce::checkout::Settings;
use commerce::payments::{self, MethodKind, Payments, events};
use commerce::storefront::PublicUrls;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;
use crate::order_edits::{Ctx, Trouble, last_attempt, line_id, setup_shop};
use crate::payments::signed;
use crate::payu_payments::KEY;
use crate::tatrapay_stand_in::PAYING;
use crate::waiting_order_edits::change_of;

pub(crate) const CONFLICT: StatusCode = StatusCode::CONFLICT;
pub(crate) const SILENT: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

#[derive(Clone, Copy)]
pub(crate) enum StandIn {
    Stripe,
    Payu,
    Tatrapay,
    Paypal,
    Besteron,
    Gopay,
}

#[derive(Clone, Copy)]
pub(crate) enum News {
    Paid,
    Declined,
    Refund(Uuid, &'static str),
}

#[derive(Clone, Copy)]
pub(crate) enum Cancelling {
    Down,
    Slow,
    WithoutAnswer,
}

pub(crate) const DONE: &str = "succeeded";
pub(crate) const ACCEPTED: &str = "pending";
pub(crate) const REFUSED: &str = "failed";
pub(crate) const NOTHING: &str = "";

impl StandIn {
    fn of(method: MethodKind) -> Option<Self> {
        match method {
            MethodKind::Stripe => Some(Self::Stripe),
            MethodKind::Payu => Some(Self::Payu),
            MethodKind::Tatrapay => Some(Self::Tatrapay),
            MethodKind::Paypal => Some(Self::Paypal),
            MethodKind::Besteron => Some(Self::Besteron),
            MethodKind::Gopay => Some(Self::Gopay),
            MethodKind::BankTransfer | MethodKind::Cod | MethodKind::Fake => None,
        }
    }

    pub(crate) fn all() -> impl Iterator<Item = (&'static str, Self)> {
        MethodKind::ALL.into_iter().filter_map(|m| {
            let stand_in = Self::of(m);
            assert_eq!(stand_in.is_some(), m.provider().is_some(), "{m:?}");
            Some((m.as_str(), stand_in?))
        })
    }

    pub(crate) fn that_name_the_amount() -> impl Iterator<Item = (&'static str, Self)> {
        Self::that_cancel().filter(|(_, provider)| !matches!(provider, Self::Tatrapay))
    }

    /// Without PayPal, whose payment ends without a call: nothing is paid until we take it.
    pub(crate) fn that_cancel() -> impl Iterator<Item = (&'static str, Self)> {
        Self::all().filter(|(_, provider)| !matches!(provider, Self::Paypal))
    }

    fn that_refund() -> impl Iterator<Item = (&'static str, Self)> {
        Self::all().filter(|(_, p)| !matches!(p, Self::Tatrapay | Self::Besteron))
    }

    /// Without PayPal: who agrees after the deadline is not charged.
    fn that_charge_after_the_deadline() -> impl Iterator<Item = (&'static str, Self)> {
        Self::that_refund().filter(|(_, provider)| !matches!(provider, Self::Paypal))
    }

    fn that_report_refunds_made_there() -> impl Iterator<Item = (&'static str, Self)> {
        Self::all().filter(|(_, provider)| matches!(provider, Self::Stripe))
    }

    pub(crate) async fn shop(self, db: &PgPool, method: &str) -> Ctx {
        let shop = method.replace('_', "-");
        let mut c = setup_shop(db.clone(), &shop, &format!("acct_{method}")).await;
        match self {
            Self::Stripe => {}
            Self::Payu => c.has_payu(&["czk"]).await,
            Self::Tatrapay => c.has_tatrapay().await,
            Self::Paypal => c.has_paypal().await,
            Self::Besteron => c.has_besteron().await,
            Self::Gopay => c.has_gopay().await,
        }
        c.offers(method, true).await;
        self.answers_refunds_with(&c, DONE);
        c
    }

    pub(crate) fn answers_refunds_with(self, c: &Ctx, answer: &'static str) {
        match self {
            Self::Stripe => *c.stripe.refunds_are.lock().unwrap() = answer,
            Self::Payu => {
                *c.payu.refunds_are.lock().unwrap() = match answer {
                    DONE => "FINALIZED",
                    ACCEPTED => "PENDING",
                    REFUSED => "REFUND_DISABLED",
                    other => other,
                }
            }
            Self::Tatrapay | Self::Besteron => {}
            Self::Gopay => {
                *c.gopay.refunds_are.lock().unwrap() = match answer {
                    DONE => "SUCCESS",
                    ACCEPTED => "REQUESTED",
                    REFUSED => "409",
                    other => other,
                }
            }
            Self::Paypal => {
                *c.paypal.refunds_are.lock().unwrap() = match answer {
                    DONE => "COMPLETED",
                    ACCEPTED => "PENDING",
                    REFUSED => "REFUND_NOT_ALLOWED",
                    other => other,
                }
            }
        }
    }

    fn refusals(self) -> &'static [&'static str] {
        match self {
            Self::Stripe => &[
                "failed", "canceled", "400", "401", "402", "403", "404", "422",
            ],
            Self::Payu => &[
                "CANCELED",
                "AMOUNT_TO_BIG",
                "AMOUNT_TO_SMALL",
                "REMAINING_TRANS_AMOUNT_TOO_SMALL",
                "PAID",
                "NO_BALANCE",
                "REFUND_DISABLED",
                "REFUND_TO_OFTEN",
                "TRANS_NOT_ENDED",
                "TRANS_BILLING_ENTRIES_NOT_COMPLETED",
                "TRANS_TOO_OLD",
            ],
            Self::Tatrapay | Self::Besteron => &[],
            Self::Gopay => &["FAILED", "400", "409"],
            Self::Paypal => &[
                "FAILED",
                "CAPTURE_FULLY_REFUNDED",
                "MAX_NUMBER_OF_REFUNDS_EXCEEDED",
                "PARTIAL_REFUND_NOT_ALLOWED",
                "PAYEE_ACCOUNT_LOCKED_OR_CLOSED",
                "PAYEE_ACCOUNT_RESTRICTED",
                "REFUND_AMOUNT_EXCEEDED",
                "REFUND_CAPTURE_CURRENCY_MISMATCH",
                "REFUND_FAILED_INSUFFICIENT_FUNDS",
                "REFUND_NOT_ALLOWED",
                "REFUND_TIME_LIMIT_EXCEEDED",
                "TRANSACTION_DISPUTED",
            ],
        }
    }

    fn unclear_answers(self) -> &'static [&'static str] {
        match self {
            Self::Stripe => &["pending", "requires_action", "409", "429", "500", "503", ""],
            Self::Payu => &[
                "PENDING",
                "UNKNOWN_ERROR",
                "REFUND_IDEMPOTENCY_MISMATCH",
                "400",
                "401",
                "403",
                "404",
                "429",
                "500",
                "503",
                "",
            ],
            Self::Tatrapay | Self::Besteron => &[],
            Self::Gopay => &["REQUESTED", "401", "403", "404", "429", "500", "503", ""],
            Self::Paypal => &[
                "PENDING",
                "A_NEW_REASON",
                "400",
                "401",
                "403",
                "404",
                "409",
                "429",
                "500",
                "503",
                "",
            ],
        }
    }

    fn took_the_refund_without_answering(self, c: &Ctx, payment: &str, refund: Uuid, amount: i64) {
        match self {
            Self::Stripe => {
                let mut known = c.stripe.refunds.lock().unwrap();
                known.insert(refund.to_string(), amount);
            }
            Self::Payu => c.payu.took_the_refund(payment, refund, amount, "FINALIZED"),
            Self::Tatrapay | Self::Besteron => {}
            Self::Gopay => c.gopay.has_refunded(payment, amount, "SUCCESS", 0),
            Self::Paypal => c
                .paypal
                .has_refunded(payment, Some(refund), amount, "COMPLETED"),
        }
    }

    fn refunds_sent(self, c: &Ctx) -> Vec<i64> {
        match self {
            Self::Stripe => c.stripe.refunds.lock().unwrap().values().copied().collect(),
            Self::Payu => {
                let refunds = c.payu.refunds.lock().unwrap();
                let amounts = refunds.iter().map(|r| r["amount"].as_str().unwrap());
                amounts.map(|a| a.parse().unwrap()).collect()
            }
            Self::Tatrapay | Self::Besteron => Vec::new(),
            Self::Gopay => {
                let refunds = c.gopay.refunds.lock().unwrap();
                let amounts = refunds.values().flatten();
                amounts.map(|r| r["amount"].as_i64().unwrap()).collect()
            }
            Self::Paypal => {
                let orders: Vec<_> = c.paypal.orders.lock().unwrap().keys().cloned().collect();
                let refunds = orders.iter().flat_map(|id| c.paypal.refunds_of(id));
                let amounts =
                    refunds.map(|r| r["amount"]["value"].as_str().unwrap().replace('.', ""));
                amounts.map(|a| a.parse().unwrap()).collect()
            }
        }
    }

    fn first_starts_that_arrive(self) -> usize {
        match self {
            Self::Stripe => 2,
            Self::Payu | Self::Tatrapay | Self::Paypal | Self::Besteron | Self::Gopay => 1,
        }
    }

    /// Runs `starts` while no start gets its answer before `n` more have arrived.
    async fn answers_after<T>(self, c: &Ctx, n: usize, starts: impl Future<Output = T>) -> T {
        *c.besteron.stays_open.lock().unwrap() = true;
        *c.gopay.stays_open.lock().unwrap() = true;
        let held = match self {
            Self::Stripe => c.stripe.held.write().await,
            Self::Payu => c.payu.held.write().await,
            Self::Tatrapay => c.tatra.held.write().await,
            Self::Paypal => c.paypal.held.write().await,
            Self::Besteron => c.besteron.held.write().await,
            Self::Gopay => c.gopay.held.write().await,
        };
        let all = self.starts(c) + n;
        let answer = async {
            while self.starts(c) < all {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            if !matches!(self, Self::Stripe) {
                let second_start_gets_to_its_wait = Duration::from_millis(500);
                tokio::time::sleep(second_start_gets_to_its_wait).await;
            }
            drop(held);
        };
        tokio::join!(starts, answer).0
    }

    fn payments_made(self, c: &Ctx) -> usize {
        match self {
            Self::Stripe => c.stripe.keys.lock().unwrap().len(),
            Self::Payu => c.payu.orders.lock().unwrap().len(),
            Self::Tatrapay => c.tatra.payments.lock().unwrap().len(),
            Self::Paypal => c.paypal.orders.lock().unwrap().len(),
            Self::Besteron => c.besteron.payments.lock().unwrap().len(),
            Self::Gopay => c.gopay.payments.lock().unwrap().len(),
        }
    }

    pub(crate) fn customer_is_paying(self, c: &Ctx, payment: &str, paying: bool) {
        match self {
            Self::Stripe if paying => c.stripe.becomes(payment, "processing"),
            Self::Stripe => c.stripe.becomes(payment, "requires_payment_method"),
            Self::Payu => c
                .payu
                .becomes(payment, if paying { "PENDING" } else { "NEW" }),
            Self::Tatrapay => c
                .tatra
                .becomes(payment, if paying { PAYING } else { ("NEW", "") }),
            Self::Paypal if paying => c.paypal.is_captured_without_an_answer(payment),
            Self::Paypal => c.paypal.ends(payment, "DECLINED"),
            Self::Besteron if paying => {
                c.besteron
                    .becomes(payment, "WaitingForConfirmation", json!("CARD"));
            }
            Self::Besteron => c.besteron.becomes(payment, "Created", Value::Null),
            Self::Gopay if paying => c.gopay.becomes(payment, "PAYMENT_METHOD_CHOSEN"),
            Self::Gopay => c.gopay.becomes(payment, "CREATED"),
        }
    }

    pub(crate) fn customer_has_paid(self, c: &Ctx, payment: &str) {
        match self {
            Self::Stripe => c.stripe.becomes(payment, "succeeded"),
            Self::Payu => c.payu.becomes(payment, "COMPLETED"),
            Self::Tatrapay => c.tatra.becomes(payment, ("AUTH_DONE", "ACCC")),
            Self::Paypal => c.paypal.ends(payment, "COMPLETED"),
            Self::Besteron => c.besteron.becomes(payment, "Completed", json!("CARD")),
            Self::Gopay => c.gopay.becomes(payment, "PAID"),
        }
    }

    pub(crate) fn starts(self, c: &Ctx) -> usize {
        match self {
            Self::Stripe => *c.stripe.starts.lock().unwrap(),
            Self::Payu => *c.payu.starts.lock().unwrap(),
            Self::Tatrapay => c.tatra.started.lock().unwrap().len(),
            Self::Paypal => c.paypal.sent.lock().unwrap().len(),
            Self::Besteron => c.besteron.started.lock().unwrap().len(),
            Self::Gopay => c.gopay.started.lock().unwrap().len(),
        }
    }

    pub(crate) fn times_asked_to_cancel(self, c: &Ctx) -> usize {
        match self {
            Self::Stripe => *c.stripe.cancels.lock().unwrap(),
            Self::Payu => *c.payu.unexpected_reads.lock().unwrap(),
            Self::Tatrapay => *c.tatra.unexpected_reads.lock().unwrap(),
            Self::Paypal => c.paypal.asked()[0],
            Self::Besteron => *c.besteron.unexpected_reads.lock().unwrap(),
            Self::Gopay => *c.gopay.unexpected_reads.lock().unwrap(),
        }
    }

    pub(crate) async fn after_cancel_before_answer<T>(
        self,
        c: &Ctx,
        payment: &str,
        asks: impl Future<Output = T>,
        meanwhile: impl Future<Output = ()>,
    ) -> T {
        let is_cancelled = || match self {
            Self::Stripe => c.stripe.status(payment) == "canceled",
            Self::Payu => c.payu.status(payment) == "CANCELED",
            Self::Tatrapay => c.tatra.authorisation(payment) == "CANCELLED_BY_TPP",
            Self::Paypal => unreachable!("PayPal cancels nothing"),
            Self::Besteron => c.besteron.status(payment) == "Timeouted",
            Self::Gopay => c.gopay.state(payment) == "TIMEOUTED",
        };
        let release = async {
            for _ in 0..1_000 {
                if is_cancelled() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(is_cancelled());
            Box::pin(meanwhile).await;
        };
        self.hold_answers_until(c, release, asks).await
    }

    pub(crate) fn refuses_to_start(self, c: &Ctx, refuses: bool) {
        match self {
            Self::Stripe => *c.stripe.refused_param.lock().unwrap() = refuses.then_some("amount"),
            Self::Payu => *c.payu.refuses_starts.lock().unwrap() = refuses,
            Self::Tatrapay => *c.tatra.refuses_starts.lock().unwrap() = refuses,
            Self::Paypal => *c.paypal.refuses_starts.lock().unwrap() = refuses,
            Self::Besteron => *c.besteron.refuses_starts.lock().unwrap() = refuses,
            Self::Gopay => *c.gopay.refuses_starts.lock().unwrap() = refuses,
        }
    }

    fn cancels(self, c: &Ctx, how: Cancelling) {
        self.has_trouble(c, Some(how));
    }

    pub(crate) fn has_trouble(self, c: &Ctx, how: Option<Cancelling>) {
        let trouble = match self {
            Self::Stripe => &c.stripe.trouble,
            Self::Payu => &c.payu.trouble,
            Self::Tatrapay => &c.tatra.trouble,
            Self::Paypal => &c.paypal.trouble,
            Self::Besteron => &c.besteron.trouble,
            Self::Gopay => &c.gopay.trouble,
        };
        *trouble.lock().unwrap() = how.map(|how| match how {
            Cancelling::Down => Trouble::Down,
            Cancelling::Slow => Trouble::Slow,
            Cancelling::WithoutAnswer => Trouble::CancelsWithoutAnswer,
        });
    }

    pub(crate) async fn hold_answers_until<T>(
        self,
        c: &Ctx,
        release: impl Future<Output = ()>,
        asks: impl Future<Output = T>,
    ) -> T {
        let held = match self {
            Self::Stripe => c.stripe.held.write().await,
            Self::Payu => c.payu.held.write().await,
            Self::Tatrapay => c.tatra.held.write().await,
            Self::Paypal => c.paypal.held.write().await,
            Self::Besteron => c.besteron.held.write().await,
            Self::Gopay => c.gopay.held.write().await,
        };
        let answer = async {
            release.await;
            drop(held);
        };
        tokio::join!(Box::pin(asks), answer).0
    }

    async fn loses_its_account(self, c: &Ctx, db: &PgPool) {
        let (grant, delete) = match self {
            Self::Stripe => (
                "GRANT DELETE ON stripe_accounts TO app_runtime",
                "DELETE FROM stripe_accounts",
            ),
            Self::Payu | Self::Paypal | Self::Gopay => {
                let module = match self {
                    Self::Payu => "payu",
                    Self::Paypal => "paypal",
                    _ => "gopay",
                };
                c.gopay_has_said_its_last_word().await;
                let account = format!("/admin/v1/modules/{module}/account");
                let gone = Call::delete(&account);
                let (status, body) = c.pay.admin(gone, &c.pay.owner).await;
                assert!(status.is_success(), "{status} {body}");
                return;
            }
            Self::Tatrapay | Self::Besteron => unreachable!("only refunds ask"),
        };
        sqlx::raw_sql(grant).execute(db).await.unwrap();
        let mut tx = c.tx().await;
        let gone = sqlx::query(delete).execute(&mut *tx).await.unwrap();
        assert_eq!(gone.rows_affected(), 1);
        tx.commit().await.unwrap();
    }

    async fn account_is_not_ready(self, c: &Ctx) {
        let sql = match self {
            Self::Stripe => "UPDATE stripe_accounts SET charges_enabled = false",
            Self::Payu | Self::Paypal | Self::Gopay => {
                unreachable!("an account is either there or not")
            }
            Self::Tatrapay | Self::Besteron => unreachable!("only refunds ask"),
        };
        let mut tx = c.tx().await;
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    }

    fn without_key(self, payments: &Payments) -> Payments {
        match self {
            Self::Stripe => Payments {
                stripe: None,
                ..payments.clone()
            },
            Self::Payu => Payments {
                payu: None,
                ..payments.clone()
            },
            Self::Paypal => Payments {
                paypal: None,
                ..payments.clone()
            },
            Self::Gopay => Payments {
                gopay: None,
                ..payments.clone()
            },
            Self::Tatrapay | Self::Besteron => unreachable!("only refunds ask"),
        }
    }

    pub(crate) async fn says(self, c: &Ctx, message: &str, attempt: &Value, news: News) -> Said {
        let mut message = format!("{message} {}", c.pay.shop.tenant);
        let new = match self {
            Self::Stripe => {
                let (payment, amount) = (&attempt["provider_ref"], &attempt["amount_minor"]);
                let (kind, object) = match news {
                    News::Paid | News::Declined => (
                        if matches!(news, News::Paid) {
                            "payment_intent.succeeded"
                        } else {
                            "payment_intent.payment_failed"
                        },
                        json!({"object": "payment_intent", "id": payment, "amount": amount,
                               "currency": "czk", "metadata": {"attempt_id": attempt["id"]}}),
                    ),
                    News::Refund(id, status) => (
                        "refund.updated",
                        json!({"object": "refund", "id": format!("re_{id}"), "amount": 7_900,
                               "payment_intent": payment, "currency": "czk", "status": status,
                               "metadata": {"refund_id": id}}),
                    ),
                };
                let account: String = sqlx::query_scalar("SELECT account_id FROM stripe_accounts")
                    .fetch_one(&mut *c.tx().await)
                    .await
                    .unwrap();
                let event = json!({"id": message, "type": kind, "livemode": false,
                                   "account": account, "data": {"object": object}})
                .to_string();
                let signature = signed(&c.pay, &event);
                let call = Call::post_raw("/webhooks/stripe", event, "application/json");
                let call = call.header("stripe-signature", signature);
                let (status, body, _) = call.send(&c.pay.s).await;
                assert_eq!(status, StatusCode::OK, "{body}");
                body["new"] == json!(true)
            }
            Self::Payu => {
                let (id, key) = (attempt["provider_ref"].as_str().unwrap(), KEY);
                let status = match news {
                    News::Paid => "COMPLETED",
                    News::Declined => "CANCELED",
                    News::Refund(refund, status) => {
                        let status = match status {
                            DONE => "FINALIZED",
                            REFUSED => "CANCELED",
                            _ => "PENDING",
                        };
                        if status != "PENDING" {
                            c.payu.refund_becomes(refund, status);
                        }
                        let event = format!("{}:CZK:{id}:{refund}:{status}", c.pay.shop.tenant);
                        let new = c.payu_says_of_refund(id, &json!(refund), status, key).await;
                        return Said::of(c, &event, new["new"] == json!(true)).await;
                    }
                };
                c.payu.becomes(id, status);
                c.payu.expected_reads.lock().unwrap().push(id.into());
                message = format!("{}:CZK:{id}:{status}", c.pay.shop.tenant);
                c.payu_says(id, status, key).await["new"] == json!(true)
            }
            Self::Tatrapay => {
                let id = attempt["provider_ref"].as_str().unwrap();
                let (word, status) = match news {
                    News::Paid => ("paid", "ACCC"),
                    News::Declined => ("refused", "RJCT"),
                    News::Refund(..) => unreachable!("the bank refunds nothing"),
                };
                c.tatra.becomes(id, ("AUTH_DONE", status));
                message = format!("{id}:{word}");
                let known = "SELECT count(*) FROM platform.provider_events WHERE event_id = $1";
                let known = sqlx::query_scalar::<_, i64>(known).bind(&message);
                let known = known.fetch_one(&c.pay.runtime).await.unwrap();
                if known == 0 {
                    c.tatra.expected_reads.lock().unwrap().push(id.into());
                }
                c.bank_is_asked(attempt["id"].as_str().unwrap().parse().unwrap())
                    .await;
                let (new, event) = (known == 0, Said::recorded(c, &message).await);
                return Said { new, event };
            }
            Self::Paypal => {
                let id = attempt["provider_ref"].as_str().unwrap();
                match news {
                    News::Paid => c.paypal.ends(id, "COMPLETED"),
                    News::Declined => c.paypal.ends(id, "DECLINED"),
                    News::Refund(refund, status) => {
                        let status = match status {
                            DONE => "COMPLETED",
                            REFUSED => "FAILED",
                            _ => "PENDING",
                        };
                        c.paypal.refund_becomes(id, refund, status);
                        let before = c.refund_state(refund).await;
                        c.paypal_writes_of_refunds(attempt).await;
                        let new = c.refund_state(refund).await != before;
                        return Said { new, event: None };
                    }
                }
                let attempt = attempt["id"].as_str().unwrap().parse().unwrap();
                let open = c.paypal_may_still_answer(attempt).await;
                if open {
                    c.paypal.expects_a_question(id);
                }
                c.paypal_writes(attempt, id).await;
                return Said {
                    new: open,
                    event: None,
                };
            }
            Self::Besteron => {
                let id = attempt["provider_ref"].as_str().unwrap();
                let status = match news {
                    News::Paid => "Completed",
                    News::Declined => "Canceled",
                    News::Refund(..) => unreachable!("refunds are made by hand"),
                };
                c.besteron.becomes(id, status, json!("CARD"));
                message = format!("{id}:{status}");
                let new = Said::recorded(c, &message).await.is_none();
                if new {
                    c.besteron.expected_reads.lock().unwrap().push(id.into());
                }
                c.bank_is_asked(attempt["id"].as_str().unwrap().parse().unwrap())
                    .await;
                let event = Said::recorded(c, &message).await;
                return Said { new, event };
            }
            Self::Gopay => {
                let id = attempt["provider_ref"].as_str().unwrap();
                let state = match news {
                    News::Paid => "PAID",
                    News::Declined => "CANCELED",
                    News::Refund(refund, status) => {
                        let state = match status {
                            DONE => "SUCCESS",
                            REFUSED => "FAILED",
                            _ => "REQUESTED",
                        };
                        c.gopay.refund_becomes(id, state);
                        let before = c.refund_state(refund).await;
                        c.gopay_writes(attempt).await;
                        let new = c.refund_state(refund).await != before;
                        return Said { new, event: None };
                    }
                };
                c.gopay.becomes(id, state);
                message = format!("{id}:{state}");
                let new = Said::recorded(c, &message).await.is_none();
                if new {
                    c.gopay.expected_reads.lock().unwrap().push(id.into());
                }
                c.bank_is_asked(attempt["id"].as_str().unwrap().parse().unwrap())
                    .await;
                let event = Said::recorded(c, &message).await;
                return Said { new, event };
            }
        };
        Said::of(c, &message, new).await
    }
}

pub(crate) struct Said {
    pub(crate) new: bool,
    event: Option<Uuid>,
}

impl Said {
    async fn of(c: &Ctx, message: &str, new: bool) -> Self {
        let event = Self::recorded(c, message).await;
        assert!(event.is_some() || !new, "{message}");
        Self { new, event }
    }

    async fn recorded(c: &Ctx, message: &str) -> Option<Uuid> {
        let event = "SELECT id FROM platform.provider_events WHERE event_id = $1";
        let event = sqlx::query_scalar(event).bind(message);
        event.fetch_optional(&c.pay.runtime).await.unwrap()
    }
}

pub(crate) fn payment(order: &Value) -> &Value {
    order["attempts"].as_array().unwrap().last().unwrap()
}

impl Ctx {
    pub(crate) async fn payment_status(&self, id: Uuid) -> Value {
        self.order(id).await["order"]["payment"]["status"].clone()
    }

    pub(crate) async fn return_shipping(&self, id: Uuid) -> (StatusCode, Uuid) {
        let (status, _) = self.refund(id, json!({"shipping": true})).await;
        (status, self.refund_ids(id).await.pop().unwrap())
    }

    async fn sell_two_pieces(&self, method: &str) -> (Uuid, Value) {
        let two = json!({"add": [{"variant_id": self.pay.shop.variants[1], "quantity": 2}]});
        let id = self.sell_with(method, two).await;
        let line = line_id(&self.order(id).await, 1).clone();
        let one = json!({"lines": [{"order_line_id": line, "quantity": 1}]});
        (id, one)
    }

    pub(crate) async fn refund_with_key(
        &self,
        id: Uuid,
        body: &Value,
        key: &str,
    ) -> (StatusCode, Value) {
        let url = format!("/admin/v1/orders/{id}/refunds");
        let call = Call::post(&url, body.clone()).key(key);
        self.pay.admin(call, &self.pay.owner).await
    }

    async fn lost_answer_is_paid_out_once(&self, at: StandIn, id: Uuid, all: i64, button: &str) {
        let refund = self.refund_ids(id).await[0];
        let order = self.order(id).await;
        let sold = payment(&order)["provider_ref"].as_str().unwrap();
        at.took_the_refund_without_answering(self, sold, refund, all);
        at.answers_refunds_with(self, DONE);
        self.as_owner(button, json!({})).await;
        assert_eq!(at.refunds_sent(self), [all], "{button}");
        assert_eq!(self.refund_ids(id).await, [refund], "{button}");
        self.job(refund).await.unwrap();
        assert_eq!(at.refunds_sent(self), [all], "{button}");
        assert_eq!(self.paid_back(id).await, [all], "{button}");
    }

    pub(crate) async fn offers(&self, method: &str, enabled: bool) {
        let market = self.pay.shop.cz;
        let url = format!("/admin/v1/markets/{market}/payment-methods/{method}");
        let call = Call::put(&url, json!({"enabled": enabled}));
        let (status, body) = self.pay.admin(call, &self.pay.owner).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    pub(crate) async fn deadline_passes(&self, id: Uuid) {
        let past =
            "UPDATE orders SET payment_expires_at = now() - interval '1 minute' WHERE id = $1";
        self.sql(past, id).await;
        let (db, cfg) = (&self.pay.runtime, &self.pay.s.checkout.payments);
        let expired = payments::expire_due(db, cfg, &PublicUrls::default(), 100).await;
        assert_eq!(expired.unwrap(), 1);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_provider_that_names_amounts_pays_nothing_without_one(db: PgPool) {
    for (method, provider) in StandIn::that_name_the_amount() {
        let c = provider.shop(&db, method).await;
        let placed = c.place(method).await;
        let mut attempt = payment(&c.order(placed.id).await).clone();
        attempt["amount_minor"] = Value::Null;
        if matches!(provider, StandIn::Payu) {
            let mut orders = c.payu.orders.lock().unwrap();
            let order = orders.get_mut(attempt["provider_ref"].as_str().unwrap());
            order
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove("totalAmount");
        }
        if matches!(provider, StandIn::Besteron) {
            let id = attempt["provider_ref"].as_str().unwrap();
            c.besteron
                .change(id, "paymentIntent", json!({"currencyCode": "CZK"}));
        }
        if matches!(provider, StandIn::Gopay) {
            let id = attempt["provider_ref"].as_str().unwrap();
            c.gopay.change(id, "amount", Value::Null);
        }
        let said = provider.says(&c, "no_amount", &attempt, News::Paid).await;
        c.pay.process_events().await;
        assert_eq!(c.payment_status(placed.id).await, "unpaid", "{method}");
        let refused = "SELECT outcome FROM platform.provider_events WHERE id = $1";
        let refused = sqlx::query_scalar::<_, String>(refused).bind(said.event);
        let refused = refused.fetch_one(&c.pay.runtime).await.unwrap();
        assert_eq!(refused, "rejected", "{method}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refused_refund_fails_without_documents_and_can_be_made_again(db: PgPool) {
    for (method, provider) in StandIn::that_refund() {
        let c = provider.shop(&db, method).await;
        let id = c.sell(method).await;
        provider.answers_refunds_with(&c, REFUSED);
        assert_eq!(c.return_shipping(id).await.0, CONFLICT);
        assert_eq!(c.refunds(id).await, [(7_900, "failed".into())]);
        assert_eq!(c.documents(id).await.len(), 1);
        assert_eq!(c.payment_status(id).await, "paid");
        provider.answers_refunds_with(&c, DONE);
        assert_eq!(c.return_shipping(id).await.0, StatusCode::CREATED);
        assert_eq!(c.paid_back(id).await, [7_900]);
        assert_eq!(c.documents(id).await.len(), 2);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_a_clear_no_fails_a_refund_and_anything_unclear_leaves_it_pending(db: PgPool) {
    for (method, provider) in StandIn::that_refund() {
        let c = provider.shop(&db, method).await;
        let id = c.sell(method).await;
        let attempt = last_attempt(&c.order(id).await);
        let failed = provider.refusals().iter().map(|a| (*a, "failed"));
        let pending = provider.unclear_answers().iter().map(|a| (*a, "pending"));
        for (answer, expected) in failed.chain(pending) {
            provider.answers_refunds_with(&c, answer);
            let (db, tenant) = (&c.pay.runtime, c.pay.shop.tenant);
            let cfg = &c.pay.s.checkout.payments;
            let _ = payments::refund(db, cfg, tenant, attempt, 1, None, "t").await;
            let (_, status) = c.refunds(id).await.pop().unwrap();
            assert_eq!(status, expected, "answer {answer:?}");
            assert_eq!(c.payment_status(id).await, "paid", "answer {answer:?}");
        }
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_without_an_answer_is_not_paid_out_and_is_never_sent_twice(db: PgPool) {
    for (method, provider) in StandIn::that_refund() {
        let c = provider.shop(&db, method).await;
        let id = c.sell(method).await;
        provider.answers_refunds_with(&c, NOTHING);
        let (status, refund) = c.return_shipping(id).await;
        assert_eq!(status, StatusCode::CREATED);
        assert!(c.job(refund).await.is_err());
        assert_eq!(c.refunds(id).await, [(7_900, "pending".into())]);
        assert_eq!(c.documents(id).await.len(), 1);
        assert_eq!(c.told_about_refunds().await, [""; 0]);
        assert_eq!(c.payment_status(id).await, "paid");

        let order = c.order(id).await;
        let sold = payment(&order)["provider_ref"].as_str().unwrap();
        provider.took_the_refund_without_answering(&c, sold, refund, 7_900);
        provider.answers_refunds_with(&c, DONE);
        c.job(refund).await.unwrap();
        c.job(refund).await.unwrap();
        assert_eq!(provider.refunds_sent(&c), [7_900]);
        assert_eq!(c.paid_back(id).await, [7_900]);
        assert_eq!(c.documents(id).await.len(), 2);
        assert_eq!(c.told_about_refunds().await.len(), 1);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn one_decision_returns_one_piece_also_when_the_answer_is_lost(db: PgPool) {
    for (method, provider) in StandIn::that_refund() {
        let c = provider.shop(&db, method).await;
        let (id, one) = c.sell_two_pieces(method).await;
        provider.answers_refunds_with(&c, NOTHING);
        let (status, first) = c.refund_with_key(id, &one, "first").await;
        assert_eq!(status, StatusCode::CREATED, "{method}: {first}");
        assert_eq!(first["refund"]["status"], "pending", "{method}");
        assert_eq!(first["credit_note_id"], Value::Null, "{method}");
        assert_eq!(first["plan"]["amount"]["amount_minor"], 14_900, "{method}");
        let refund: Uuid = first["refund"]["id"].as_str().unwrap().parse().unwrap();
        let order = c.order(id).await;
        let sold = payment(&order)["provider_ref"].as_str().unwrap();
        provider.took_the_refund_without_answering(&c, sold, refund, 14_900);
        assert_eq!(provider.refunds_sent(&c), [14_900], "{method}");

        provider.answers_refunds_with(&c, DONE);
        let (status, again) = c.refund_with_key(id, &one, "first").await;
        assert_eq!((status, &again), (StatusCode::CREATED, &first), "{method}");
        assert_eq!(provider.refunds_sent(&c), [14_900], "{method}");
        assert_eq!(c.refunds(id).await, [(14_900, "pending".into())]);
        assert_eq!(c.documents(id).await.len(), 1, "{method}");

        c.job(refund).await.unwrap();
        let (status, confirmed) = c.refund_with_key(id, &one, "first").await;
        assert_eq!(status, StatusCode::CREATED, "{method}: {confirmed}");
        assert_eq!(confirmed["refund"]["id"], first["refund"]["id"], "{method}");
        assert_eq!(confirmed["refund"]["status"], "succeeded", "{method}");
        assert_eq!(confirmed["plan"], first["plan"], "{method}");
        let credited = c.order(id).await["refunds"][0]["credit_note_id"].clone();
        assert!(credited.is_string(), "{method}");
        assert_eq!(confirmed["credit_note_id"], credited, "{method}");
        assert_eq!(c.refund_ids(id).await, [refund], "{method}");

        let (status, body) = c.refund_with_key(id, &one, "second").await;
        assert_eq!(status, StatusCode::CREATED, "{method}: {body}");
        assert_ne!(body["refund"]["id"], first["refund"]["id"], "{method}");
        assert_eq!(provider.refunds_sent(&c), [14_900; 2], "{method}");
        assert_eq!(c.paid_back(id).await, [29_800], "{method}");
        assert_eq!(c.documents(id).await.len(), 3, "{method}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_key_belongs_to_one_refund_and_a_refused_one_needs_a_new_key(db: PgPool) {
    for (method, provider) in StandIn::that_refund() {
        let c = provider.shop(&db, method).await;
        let (id, one) = c.sell_two_pieces(method).await;
        provider.answers_refunds_with(&c, REFUSED);
        let (status, _) = c.refund_with_key(id, &one, "refused").await;
        assert_eq!(status, CONFLICT, "{method}");
        let (status, body) = c.refund_with_key(id, &one, "refused").await;
        assert_eq!(
            (status, &body["code"]),
            (CONFLICT, &json!("refund_rejected")),
            "{method}"
        );
        assert_eq!(c.refunds(id).await, [(14_900, "failed".into())]);
        provider.answers_refunds_with(&c, DONE);
        let (status, made) = c.refund_with_key(id, &one, "new").await;
        assert_eq!(status, StatusCode::CREATED, "{method}: {made}");
        assert_eq!(made["refund"]["status"], "succeeded", "{method}");

        let (status, body) = c
            .refund_with_key(id, &json!({"shipping": true}), "new")
            .await;
        assert_eq!(
            (status, &body["code"]),
            (CONFLICT, &json!("idempotency_conflict")),
            "{method}"
        );
        assert_eq!(c.paid_back(id).await, [14_900], "{method}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn without_a_key_each_request_is_a_refund_of_its_own(db: PgPool) {
    for (method, provider) in StandIn::that_refund() {
        let c = provider.shop(&db, method).await;
        let (id, one) = c.sell_two_pieces(method).await;
        for _ in 0..2 {
            let (status, body) = c.refund(id, one.clone()).await;
            assert_eq!(status, StatusCode::CREATED, "{method}: {body}");
        }
        assert_eq!(provider.refunds_sent(&c), [14_900; 2], "{method}");
        assert_eq!(c.paid_back(id).await, [29_800], "{method}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_same_refund_asked_twice_at_once_is_made_once(db: PgPool) {
    for (method, provider) in StandIn::that_refund() {
        let c = provider.shop(&db, method).await;
        let (id, one) = c.sell_two_pieces(method).await;
        let asks = || c.refund_with_key(id, &one, "k");
        let ((first, a), (second, b)) = tokio::join!(asks(), asks());
        assert_eq!(
            [first, second],
            [StatusCode::CREATED; 2],
            "{method}: {a} {b}"
        );
        assert_eq!(a["refund"]["id"], b["refund"]["id"], "{method}");
        assert_eq!(provider.refunds_sent(&c), [14_900], "{method}");
        assert_eq!(c.refunds(id).await.len(), 1, "{method}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_withdrawal_without_an_answer_is_paid_out_once(db: PgPool) {
    for (method, provider) in StandIn::that_refund() {
        let c = provider.shop(&db, method).await;
        let id = c.sell(method).await;
        let url = c.withdraw_everything(id).await;
        c.as_owner(&format!("{url}/receive"), json!({})).await;
        let refund_url = format!("{url}/refund");
        provider.answers_refunds_with(&c, NOTHING);
        let (status, body) = c.as_owner(&refund_url, json!({})).await;
        assert_eq!(status, StatusCode::CREATED, "{method}: {body}");
        assert_eq!(body["refund"]["status"], "pending", "{method}");
        c.lost_answer_is_paid_out_once(provider, id, 35_700, &refund_url)
            .await;
        assert_eq!(c.order(id).await["withdrawals"][0]["status"], "refunded");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_late_payment_without_an_answer_is_paid_out_once(db: PgPool) {
    for (method, provider) in StandIn::that_charge_after_the_deadline() {
        let c = provider.shop(&db, method).await;
        let placed = c.place(method).await;
        let attempt = last_attempt(&c.order(placed.id).await);
        c.open_form(&placed, attempt).await;
        c.deadline_passes(placed.id).await;
        let order = c.order(placed.id).await;
        provider.says(&c, "late", payment(&order), News::Paid).await;
        c.pay.process_events().await;
        let url = format!("/admin/v1/orders/{}/exception/refund", placed.id);
        provider.answers_refunds_with(&c, NOTHING);
        let (status, body) = c.as_owner(&url, json!({})).await;
        assert_eq!(status, StatusCode::OK, "{method}: {body}");
        assert_eq!(body[0]["status"], "pending", "{method}");
        c.lost_answer_is_paid_out_once(provider, placed.id, 20_800, &url)
            .await;
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_order_is_cancelled_also_when_its_refund_gets_no_answer(db: PgPool) {
    for (method, provider) in StandIn::that_refund() {
        let c = provider.shop(&db, method).await;
        let id = c.sell(method).await;
        provider.answers_refunds_with(&c, NOTHING);
        let (status, body) = c.cancel(id).await;
        assert_eq!(status, StatusCode::OK, "{method}: {body}");
        assert_eq!(body["refund"]["refund"]["status"], "pending", "{method}");
        assert_eq!(body["refund"]["credit_note_id"], Value::Null, "{method}");
        assert_eq!(c.order(id).await["order"]["status"], "cancelled");
        assert_eq!(c.refunds(id).await, [(35_700, "pending".into())]);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_accepted_refund_is_done_or_failed_when_the_provider_says_so(db: PgPool) {
    for (method, provider) in StandIn::that_refund() {
        let c = provider.shop(&db, method).await;
        let id = c.sell(method).await;
        provider.answers_refunds_with(&c, ACCEPTED);
        let (status, refund) = c.return_shipping(id).await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(c.refunds(id).await, [(7_900, "pending".into())]);
        assert_eq!(c.documents(id).await.len(), 2);
        assert_eq!(c.payment_status(id).await, "paid");
        let order = c.order(id).await;
        let names_its_messages = matches!(provider, StandIn::Stripe);
        for (message, status, shown, new) in [
            ("done", DONE, "partially_refunded", true),
            ("again", DONE, "partially_refunded", names_its_messages),
            ("older", ACCEPTED, "partially_refunded", names_its_messages),
            ("failed", REFUSED, "paid", true),
            ("done late", DONE, "paid", names_its_messages),
        ] {
            let news = News::Refund(refund, status);
            let said = provider.says(&c, message, payment(&order), news).await;
            assert_eq!(said.new, new, "{message}");
            c.pay.process_events().await;
            assert_eq!(c.payment_status(id).await, shown, "{message}");
        }
        assert_eq!(c.refunds(id).await, [(7_900, "failed".into())]);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_first_starts_at_the_same_moment_make_one_payment(db: PgPool) {
    for (method, provider) in StandIn::all() {
        let c = provider.shop(&db, method).await;
        let placed = c.place(method).await;
        let order = c.change(placed.id, c.one_more()).await;
        assert_eq!(payment(&order)["provider_ref"], Value::Null);
        let (attempt, before) = (last_attempt(&order), provider.payments_made(&c));
        let open = || c.open_form(&placed, attempt);
        let both = async { tokio::join!(open(), open()) };
        let (first, second) = {
            let arrive = provider.first_starts_that_arrive();
            provider.answers_after(&c, arrive, both)
        }
        .await;
        assert_eq!(first.0, StatusCode::OK, "{}", first.1);
        assert_eq!(first, second);
        assert_eq!(provider.payments_made(&c), before + 1);
        let started = c.order(placed.id).await;
        assert_ne!(payment(&started)["provider_ref"], Value::Null);
        assert_eq!(open().await, first);
        assert_eq!(c.order(placed.id).await["attempts"], started["attempts"]);
        assert_eq!(provider.payments_made(&c), before + 1);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_same_message_counts_once(db: PgPool) {
    for (method, provider) in StandIn::all() {
        let c = provider.shop(&db, method).await;
        let placed = c.place(method).await;
        let order = c.order(placed.id).await;
        let names_its_messages = matches!(provider, StandIn::Stripe);
        for (message, new) in [
            ("paid", true),
            ("paid", false),
            ("paid again", names_its_messages),
        ] {
            let said = provider.says(&c, message, payment(&order), News::Paid);
            assert_eq!(said.await.new, new, "{message}");
            c.pay.process_events().await;
        }
        let paid = c.order(placed.id).await;
        assert_eq!(paid["order"]["payment"]["status"], "paid");
        assert_eq!(paid["order"]["exception"], Value::Null);
        assert_eq!(paid["attempts"].as_array().unwrap().len(), 1);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn messages_in_the_wrong_order_end_in_the_same_state(db: PgPool) {
    for (method, provider) in StandIn::that_report_refunds_made_there() {
        let c = provider.shop(&db, method).await;
        let placed = c.place(method).await;
        let attempt = last_attempt(&c.order(placed.id).await);
        c.open_form(&placed, attempt).await;
        let order = c.order(placed.id).await;
        let refund = News::Refund(Uuid::now_v7(), DONE);
        let early = provider.says(&c, "refund", payment(&order), refund).await;
        let too_early = events::process_event(
            &c.pay.runtime,
            &c.pay.s.checkout.payments,
            early.event.unwrap(),
        )
        .await;
        assert!(too_early.is_err(), "the job tries again: {too_early:?}");
        assert_eq!(c.payment_status(placed.id).await, "unpaid");

        let paid = provider.says(&c, "paid", payment(&order), News::Paid).await;
        let done = events::process_event(
            &c.pay.runtime,
            &c.pay.s.checkout.payments,
            paid.event.unwrap(),
        )
        .await;
        assert!(done.is_ok(), "{done:?}");
        provider
            .says(&c, "declined", payment(&order), News::Declined)
            .await;
        c.pay.process_events().await;
        assert_eq!(c.payment_status(placed.id).await, "partially_refunded");
        assert_eq!(c.paid_back(placed.id).await, [7_900]);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn money_after_the_deadline_is_a_late_payment_and_goes_back(db: PgPool) {
    for (method, provider) in StandIn::that_charge_after_the_deadline() {
        let c = provider.shop(&db, method).await;
        let placed = c.place(method).await;
        let attempt = last_attempt(&c.order(placed.id).await);
        c.open_form(&placed, attempt).await;
        c.deadline_passes(placed.id).await;
        let order = c.order(placed.id).await;
        provider.says(&c, "late", payment(&order), News::Paid).await;
        c.pay.process_events().await;
        let late = c.order(placed.id).await;
        assert_eq!(late["order"]["exception"], "late_payment");
        assert_eq!(late["order"]["status"], "cancelled");

        provider.answers_refunds_with(&c, DONE);
        let url = format!("/admin/v1/orders/{}/exception/refund", placed.id);
        let (status, body) = c.as_owner(&url, json!({})).await;
        assert!(status.is_success(), "{status} {body}");
        assert_eq!(provider.refunds_sent(&c), [20_800]);
        assert_eq!(c.paid_back(placed.id).await, [20_800]);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_change_is_dropped_only_when_its_payment_is_surely_cancelled(db: PgPool) {
    for (method, provider) in StandIn::that_cancel() {
        let c = provider.shop(&db, method).await;
        let id = c.sell(method).await;
        let asked = c.ask_for_more(id, &c.one_more()).await;
        let edit = change_of(&asked)["id"].clone();
        let (status, body) = c.open_from_email(last_attempt(&asked)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let order = c.order(id).await;
        let reference = payment(&order)["provider_ref"].as_str().unwrap();

        provider.customer_is_paying(&c, reference, true);
        let (status, body) = c.drop_change(id, &edit).await;
        assert_eq!(
            (status, &body["code"]),
            (CONFLICT, &json!("payment_in_progress"))
        );
        provider.customer_is_paying(&c, reference, false);
        provider.cancels(&c, Cancelling::Down);
        assert_eq!(c.drop_change(id, &edit).await.0, SILENT);
        assert_eq!(change_of(&c.order(id).await)["id"], edit);
        provider.cancels(&c, Cancelling::WithoutAnswer);
        assert_eq!(c.drop_change(id, &edit).await.0, StatusCode::NO_CONTENT);
        assert_eq!(change_of(&c.order(id).await), &Value::Null);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_provider_switched_off_or_not_ready_still_serves_old_orders(db: PgPool) {
    for (method, provider) in StandIn::that_refund() {
        let c = provider.shop(&db, method).await;
        let can_be_unready = matches!(provider, StandIn::Stripe);
        for ready in [true, false].into_iter().filter(|r| *r || can_be_unready) {
            let sold = c.sell(method).await;
            let placed = c.place(method).await;
            let attempt = last_attempt(&c.order(placed.id).await);
            c.open_form(&placed, attempt).await;
            let order = c.order(placed.id).await;
            c.offers(method, false).await;
            if !ready {
                provider.account_is_not_ready(&c).await;
            }

            assert_eq!(c.return_shipping(sold).await.0, StatusCode::CREATED);
            assert_eq!(c.paid_back(sold).await, [7_900]);
            let message = format!("declined {ready}");
            let declined = News::Declined;
            provider.says(&c, &message, payment(&order), declined).await;
            c.pay.process_events().await;
            assert_eq!(c.payment_status(placed.id).await, "failed");
            let url = format!("{}/payment-attempts", placed.page);
            let again = Call::post(&url, json!({})).header("x-cart-token", placed.cart.clone());
            let (status, body, _) = c.pay.sf(again).await;
            assert_eq!(status, StatusCode::CREATED, "{body}");
            assert_eq!(body["action"].is_null(), !ready, "{body}");
            c.deadline_passes(placed.id).await;
            assert_eq!(c.order(placed.id).await["order"]["status"], "cancelled");
            c.offers(method, true).await;
        }
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_waits_while_the_provider_has_no_key_or_no_account(db: PgPool) {
    for (method, provider) in StandIn::that_refund() {
        let mut c = provider.shop(&db, method).await;
        let (first, second) = (c.sell(method).await, c.sell(method).await);
        let with_key = c.pay.s.checkout.clone();
        c.pay.s.checkout = Arc::new(Settings {
            payments: provider.without_key(&with_key.payments),
            packeta: None,
        });
        let (status, refund) = c.return_shipping(first).await;
        assert_eq!(status, StatusCode::CREATED);
        assert!(c.job(refund).await.is_err());
        assert_eq!(c.refunds(first).await, [(7_900, "pending".into())]);
        c.pay.s.checkout = with_key;
        c.job(refund).await.unwrap();
        assert_eq!(c.paid_back(first).await, [7_900]);

        provider.loses_its_account(&c, &db).await;
        let (status, refund) = c.return_shipping(second).await;
        assert_eq!(status, StatusCode::CREATED);
        assert!(c.job(refund).await.is_err());
        assert_eq!(c.refunds(second).await, [(7_900, "pending".into())]);
        assert_eq!(provider.refunds_sent(&c), [7_900]);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn each_part_of_a_refund_goes_back_the_way_its_payment_came(db: PgPool) {
    for (method, provider) in StandIn::that_refund() {
        let c = provider.shop(&db, method).await;
        let id = c.sell(method).await;
        let asked = c.ask_for_more(id, &c.one_more()).await;
        c.open_from_email(last_attempt(&asked)).await;
        let order = c.order(id).await;
        let difference = payment(&order);
        provider
            .says(&c, "difference", difference, News::Paid)
            .await;
        c.pay.process_events().await;
        c.sql(
            "UPDATE payment_attempts SET method = 'bank_transfer', variable_symbol = '1',
                 bank_account_id = (SELECT id FROM bank_accounts LIMIT 1)
             WHERE order_id = $1 AND edit_id IS NULL AND status = 'succeeded'",
            id,
        )
        .await;
        c.issue(id).await;

        provider.answers_refunds_with(&c, NOTHING);
        let (status, body) = c.cancel(id).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(c.paid_back(id).await, [35_700, 0]);
        assert_eq!(c.told_about_refunds().await, [""; 0]);
        provider.answers_refunds_with(&c, DONE);
        c.last_refund_was_sent(id, 11).await;
        for refund in c.refund_ids(id).await {
            c.job(refund).await.unwrap();
        }
        assert_eq!(provider.refunds_sent(&c), [14_900]);
        assert_eq!(c.paid_back(id).await, [35_700, 14_900]);
        assert_eq!(c.payment_status(id).await, "refunded");
    }
}

#[test]
fn orders_refunds_and_changes_name_no_payment_provider() {
    let sources = [
        include_str!("../../../commerce/src/checkout.rs"),
        include_str!("../../../commerce/src/order_edits.rs"),
        include_str!("../../../commerce/src/refunds.rs"),
    ];
    let code = sources.iter().flat_map(|source| source.lines());
    let code = code.filter(|line| !line.trim_start().starts_with("//"));
    let named: Vec<&str> = code
        .filter(|line| line.to_lowercase().contains("stripe"))
        .collect();
    assert_eq!(named, [""; 0]);
}
