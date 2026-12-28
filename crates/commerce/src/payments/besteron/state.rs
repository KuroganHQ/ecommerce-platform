use chrono::{DateTime, Duration, Utc};
use serde_json::Value;

use super::connection::LIVES_FOR;
use crate::payments::tatrapay::state::State;

pub(super) const TIMEOUTED: &str = "Timeouted";
const WITH_A_CARD: [&str; 3] = ["CARD", "APPLEPAY", "GOOGLEPAY"];
const CLOCKS_DIFFER_BY: Duration = Duration::minutes(1);

/// A card that waits for confirmation is a customer still busy; a transfer is money on its way.
pub(crate) fn state(transaction: &Value, now: DateTime<Utc>) -> State {
    let text = |field: &str| transaction[field].as_str().unwrap_or_default();
    match text("status") {
        "Completed" => State::Paid,
        "Invalid" | "Canceled" | "Error" | TIMEOUTED => State::Refused,
        "ManualAttentionRequired" => State::Authorised,
        "WaitingForConfirmation" => match text("selectedPaymentMethod") {
            "" => State::Waiting,
            method if WITH_A_CARD.contains(&method) => State::Waiting,
            _ => State::Authorised,
        },
        "Created" => {
            let started = DateTime::parse_from_rfc3339(text("createdAt"));
            let link_is_dead = started.is_ok_and(|at| at + LIVES_FOR + CLOCKS_DIFFER_BY < now);
            if link_is_dead {
                State::Waiting
            } else {
                State::New
            }
        }
        _ => State::Waiting,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn each_documented_status_has_its_meaning() {
        let now = Utc::now();
        let seen = |status: &str, method: Value, minutes: i64| {
            let created = (now - Duration::minutes(minutes)).to_rfc3339();
            let said =
                json!({"status": status, "selectedPaymentMethod": method, "createdAt": created});
            state(&said, now)
        };
        for (status, method, expected) in [
            ("Completed", json!("CARD"), State::Paid),
            ("Invalid", Value::Null, State::Refused),
            ("Canceled", json!("TATRSKBX"), State::Refused),
            ("Error", json!("TATRSKBX"), State::Refused),
            ("Timeouted", Value::Null, State::Refused),
            (
                "WaitingForConfirmation",
                json!("TATRSKBX"),
                State::Authorised,
            ),
            ("WaitingForConfirmation", json!("QRPAY"), State::Authorised),
            ("WaitingForConfirmation", json!("CARD"), State::Waiting),
            ("WaitingForConfirmation", json!("APPLEPAY"), State::Waiting),
            ("WaitingForConfirmation", Value::Null, State::Waiting),
            ("ManualAttentionRequired", json!("CARD"), State::Authorised),
            ("Closed", Value::Null, State::Waiting),
            ("WaitingForCompletion", json!("CARD"), State::Waiting),
            ("SomethingNew", Value::Null, State::Waiting),
        ] {
            assert_eq!(
                seen(status, method.clone(), 1),
                expected,
                "{status} {method}"
            );
        }
        assert_eq!(seen("Created", Value::Null, 14), State::New);
        assert_eq!(seen("Created", Value::Null, 17), State::Waiting);
    }
}
