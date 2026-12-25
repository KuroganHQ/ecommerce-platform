use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    /// Nothing is chosen: the link works and the payment can be cancelled.
    New,
    Waiting,
    Authorised,
    Paid,
    Refused,
}

/// The authorisation can still say "method selected" when the money is on its way, so the status
/// of the transfer counts first. A value we do not know is waiting, never paid or refused.
pub(crate) fn state(answer: &Value) -> State {
    let text = |field: &str| answer.get(field).and_then(Value::as_str);
    match (text("authorizationStatus"), text("status")) {
        (_, Some("ACSC" | "ACCC")) => State::Paid,
        (_, Some("RJCT" | "CANC")) => State::Refused,
        (_, Some("PDNG" | "ACSP" | "ACWP")) | (Some("AUTH_DONE"), _) => State::Authorised,
        (
            Some("AUTH_FAILED" | "EXPIRED" | "CANCELLED_BY_TPP" | "CANCELLED_BY_USER"),
            None | Some("RCVD" | "ACTC"),
        ) => State::Refused,
        (Some("NEW"), None) => State::New,
        _ => State::Waiting,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::State::{Authorised, New, Paid, Refused, Waiting};
    use super::*;

    fn seen(authorisation: &str, status: Option<&str>) -> State {
        let mut answer = json!({ "authorizationStatus": authorisation });
        if let Some(status) = status {
            answer["status"] = json!(status);
        }
        state(&answer)
    }

    #[test]
    fn what_the_sandbox_went_through() {
        const SEL: &str = "PAY_METHOD_SELECTED";
        const DONE: &str = "AUTH_DONE";
        type Step = (&'static str, Option<&'static str>, State);
        let scenarios: [(&str, &[Step]); 9] = [
            (
                "Tatra banka, paid",
                &[
                    ("NEW", None, New),
                    (SEL, Some("RCVD"), Waiting),
                    (DONE, Some("ACCC"), Paid),
                ],
            ),
            (
                "Tatra banka, refused",
                &[(SEL, Some("RCVD"), Waiting), (DONE, Some("RJCT"), Refused)],
            ),
            (
                "Tatra banka, slow",
                &[
                    (SEL, Some("RCVD"), Waiting),
                    (DONE, Some("ACSP"), Authorised),
                    (DONE, Some("ACCC"), Paid),
                ],
            ),
            (
                "Slovenská sporiteľňa, paid",
                &[
                    (SEL, Some("PDNG"), Authorised),
                    (SEL, Some("ACWP"), Authorised),
                    (DONE, Some("ACCC"), Paid),
                ],
            ),
            (
                "Slovenská sporiteľňa, refused",
                &[
                    (SEL, Some("PDNG"), Authorised),
                    (DONE, Some("RJCT"), Refused),
                ],
            ),
            (
                "ČSOB, paid",
                &[
                    (SEL, Some("RCVD"), Waiting),
                    (SEL, Some("ACTC"), Waiting),
                    (DONE, Some("ACSP"), Authorised),
                    (DONE, Some("ACSC"), Paid),
                ],
            ),
            (
                "ČSOB, refused",
                &[
                    (SEL, Some("ACTC"), Waiting),
                    (DONE, Some("ACSP"), Authorised),
                    (DONE, Some("RJCT"), Refused),
                ],
            ),
            (
                "QR, paid",
                &[(SEL, None, Waiting), (DONE, Some("ACCC"), Paid)],
            ),
            (
                "cancelled by us",
                &[("NEW", None, New), ("CANCELLED_BY_TPP", None, Refused)],
            ),
        ];
        for (name, steps) in scenarios {
            for (authorisation, status, expected) in steps {
                assert_eq!(
                    seen(authorisation, *status),
                    *expected,
                    "{name}: {status:?}"
                );
            }
        }
    }

    #[test]
    fn what_only_the_documents_name_and_what_nobody_knows() {
        for authorisation in ["AUTH_FAILED", "EXPIRED", "CANCELLED_BY_USER"] {
            assert_eq!(seen(authorisation, None), Refused);
            assert_eq!(seen(authorisation, Some("ACCC")), Paid, "the money counts");
            assert_eq!(seen(authorisation, Some("ACSP")), Authorised);
            assert_eq!(seen(authorisation, Some("ZZZZ")), Waiting);
        }
        assert_eq!(seen("AUTH_DONE", None), Authorised);
        for (authorisation, status) in [
            ("SOMETHING", None),
            ("PAY_METHOD_SELECTED", Some("ACCP")),
            ("PAY_METHOD_SELECTED", Some("PART")),
            ("NEW", Some("ZZZZ")),
        ] {
            assert_eq!(
                seen(authorisation, status),
                Waiting,
                "{authorisation} {status:?}"
            );
        }
        assert_eq!(state(&Value::Null), Waiting);
        assert_eq!(
            state(&json!({"authorizationStatus": 1, "status": {}})),
            Waiting
        );
    }
}
