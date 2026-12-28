use chrono::{DateTime, Duration, Utc};
use serde_json::Value;

use crate::payments::tatrapay::state::State;

pub(super) const TIMEOUTED: &str = "TIMEOUTED";
const A_CARD_TAKES_AT_MOST: Duration = Duration::hours(1);

/// GoPay does not say how somebody pays. After an hour only a bank transfer, crypto or a deferred
/// payment can still be open, so it counts as money on its way.
pub(super) fn state(
    payment: &Value,
    chosen_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> State {
    match payment["state"].as_str().unwrap_or_default() {
        "PAID" | "PARTIALLY_REFUNDED" | "REFUNDED" => State::Paid,
        "CANCELED" | TIMEOUTED => State::Refused,
        "CREATED" => State::New,
        "PAYMENT_METHOD_CHOSEN" if chosen_at.is_some_and(|at| now - at > A_CARD_TAKES_AT_MOST) => {
            State::Authorised
        }
        _ => State::Waiting,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn each_documented_state_has_its_meaning() {
        let now = Utc::now();
        let ago = |minutes| Some(now - Duration::minutes(minutes));
        for (said, chosen_at, expected) in [
            ("CREATED", None, State::New),
            ("PAYMENT_METHOD_CHOSEN", None, State::Waiting),
            ("PAYMENT_METHOD_CHOSEN", ago(60), State::Waiting),
            ("PAYMENT_METHOD_CHOSEN", ago(61), State::Authorised),
            ("PAID", ago(61), State::Paid),
            ("PARTIALLY_REFUNDED", None, State::Paid),
            ("REFUNDED", None, State::Paid),
            ("CANCELED", None, State::Refused),
            ("TIMEOUTED", ago(61), State::Refused),
            ("AUTHORIZED", ago(61), State::Waiting),
            ("SOMETHING_NEW", ago(61), State::Waiting),
        ] {
            let seen = state(&json!({ "state": said }), chosen_at, now);
            assert_eq!(seen, expected, "{said} {chosen_at:?}");
        }
        assert_eq!(state(&Value::Null, None, now), State::Waiting);
    }
}
