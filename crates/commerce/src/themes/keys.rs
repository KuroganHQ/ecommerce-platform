//! Secrets of the theme pipeline, derived from one platform secret (`THEME_SECRET`) with
//! domain separation:
//! - preview tokens (A21): HMAC-SHA256 bound to tenant + revision + expiry (at most 1 h);
//! - the per-tenant `ASTRO_KEY` (follow-up WP6): Astro encrypts server-island props with it and
//!   embeds it in the tenant's own bundle, so a fixed key per tenant makes builds reproducible
//!   without sharing a key between tenants.

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use uuid::Uuid;

use crate::home::Shown;

/// A21: preview links live at most one hour.
pub const PREVIEW_TTL_SECS: i64 = 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewGrant {
    pub revision: Uuid,
    pub home: Shown,
}

const PAGES_OF_COMPONENTS: [&str; 4] = [
    "components-0",
    "components-1",
    "components-2",
    "components-3",
];

fn home_label(home: Shown) -> Option<&'static str> {
    match home {
        Shown::Live => None,
        Shown::DraftOrLive => Some("draft"),
        Shown::Limits => Some("limits"),
        Shown::Components { page } => PAGES_OF_COMPONENTS.get(usize::from(page)).copied(),
    }
}

/// Not `Debug`: holds the secret.
#[derive(Clone)]
pub struct ThemeKeys {
    secret: Vec<u8>,
}

impl ThemeKeys {
    /// `secret` must be at least 32 bytes (checked by the config loader).
    pub fn new(secret: &[u8]) -> Self {
        Self {
            secret: secret.to_vec(),
        }
    }

    fn mac(&self, label: &str) -> Hmac<Sha256> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.secret)
            .unwrap_or_else(|_| unreachable!("HMAC accepts keys of any length"));
        mac.update(label.as_bytes());
        mac.update(b"\0");
        mac
    }

    fn preview_mac(&self, tenant: Uuid, revision: Uuid, expires: i64, home: Shown) -> Hmac<Sha256> {
        let mut mac = self.mac("preview-token:v1");
        mac.update(tenant.as_bytes());
        mac.update(revision.as_bytes());
        mac.update(&expires.to_be_bytes());
        mac.update(home_label(home).unwrap_or_default().as_bytes());
        mac
    }

    /// `<revision uuid>.<expires unix>.<hex HMAC>`; the tenant is bound by the MAC and comes
    /// from the preview host on verification.
    pub fn preview_token(&self, tenant: Uuid, revision: Uuid, expires: i64) -> String {
        self.home_token(tenant, revision, expires, Shown::Live)
    }

    pub fn home_token(&self, tenant: Uuid, revision: Uuid, expires: i64, home: Shown) -> String {
        let tag = self
            .preview_mac(tenant, revision, expires, home)
            .finalize()
            .into_bytes();
        let label = home_label(home).map_or_else(String::new, |label| format!("{label}."));
        format!(
            "{}.{expires}.{label}{}",
            revision.simple(),
            hex::encode(tag)
        )
    }

    /// What a token grants, if it is authentic for `tenant`, not expired and not
    /// valid for longer than [`PREVIEW_TTL_SECS`] (constant-time MAC comparison).
    pub fn verify_preview(&self, tenant: Uuid, token: &str, now: i64) -> Option<PreviewGrant> {
        if token.len() > 128 {
            return None;
        }
        let parts: Vec<&str> = token.split('.').collect();
        let (rev, exp, tag, home) = match parts[..] {
            [rev, exp, tag] => (rev, exp, tag, Shown::Live),
            [rev, exp, label, tag] => {
                let home = [Shown::DraftOrLive, Shown::Limits]
                    .into_iter()
                    .chain((0..=3).map(|page| Shown::Components { page }))
                    .find(|home| home_label(*home) == Some(label))?;
                (rev, exp, tag, home)
            }
            _ => return None,
        };
        if rev.len() != 32 || tag.len() != 64 {
            return None;
        }
        let revision = Uuid::try_parse(rev).ok()?;
        let expires: i64 = exp.parse().ok()?;
        if expires <= now || expires > now + PREVIEW_TTL_SECS {
            return None;
        }
        let tag = hex::decode(tag).ok()?;
        self.preview_mac(tenant, revision, expires, home)
            .verify_slice(&tag)
            .ok()?;
        Some(PreviewGrant { revision, home })
    }

    /// The tenant's 256-bit `ASTRO_KEY` (raw bytes; Astro wants it base64-encoded).
    pub fn astro_key(&self, tenant: Uuid) -> [u8; 32] {
        let mut mac = self.mac("astro-key:v1");
        mac.update(tenant.as_bytes());
        mac.finalize().into_bytes().into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::MAX_COMPONENTS;
    use crate::storefront::home_limits::COMPONENTS_ON_A_PAGE;

    const NOW: i64 = 1_800_000_000;

    #[test]
    fn preview_tokens_are_bound() {
        let keys = ThemeKeys::new(&[7u8; 32]);
        let (t1, t2) = (Uuid::now_v7(), Uuid::now_v7());
        let (r1, r2) = (Uuid::now_v7(), Uuid::now_v7());
        let token = keys.preview_token(t1, r1, NOW + 600);
        let granted = |home| Some(PreviewGrant { revision: r1, home });
        assert_eq!(keys.verify_preview(t1, &token, NOW), granted(Shown::Live));
        let of_draft = keys.home_token(t1, r1, NOW + 600, Shown::DraftOrLive);
        let of_limits = keys.home_token(t1, r1, NOW + 600, Shown::Limits);
        for (token, home) in [(&of_draft, Shown::DraftOrLive), (&of_limits, Shown::Limits)] {
            assert_eq!(keys.verify_preview(t1, token, NOW), granted(home));
        }
        assert_eq!(
            MAX_COMPONENTS.div_ceil(COMPONENTS_ON_A_PAGE),
            PAGES_OF_COMPONENTS.len()
        );
        for page in 0..4 {
            let home = Shown::Components { page };
            let token = keys.home_token(t1, r1, NOW + 600, home);
            assert_eq!(keys.verify_preview(t1, &token, NOW), granted(home));
            let other = token.replacen(&format!("-{page}."), &format!("-{}.", (page + 1) % 4), 1);
            assert_eq!(keys.verify_preview(t1, &other, NOW), None);
        }
        let (head, tag) = token.rsplit_once('.').unwrap();
        for changed in [
            format!("{head}.draft.{tag}"),
            format!("{head}.limits.{tag}"),
            format!("{head}.live.{tag}"),
            of_draft.replacen(".draft.", ".", 1),
            of_draft.replacen(".draft.", ".limits.", 1),
        ] {
            assert_eq!(keys.verify_preview(t1, &changed, NOW), None);
        }
        // Another tenant, expired, too long-lived, tampered, another key.
        assert_eq!(keys.verify_preview(t2, &token, NOW), None);
        assert_eq!(keys.verify_preview(t1, &token, NOW + 600), None);
        let long = keys.preview_token(t1, r1, NOW + PREVIEW_TTL_SECS + 1);
        assert_eq!(keys.verify_preview(t1, &long, NOW), None);
        let swapped = token.replacen(&r1.simple().to_string(), &r2.simple().to_string(), 1);
        assert_eq!(keys.verify_preview(t1, &swapped, NOW), None);
        let later = token.replacen(&(NOW + 600).to_string(), &(NOW + 900).to_string(), 1);
        assert_eq!(keys.verify_preview(t1, &later, NOW), None);
        assert_eq!(
            ThemeKeys::new(&[8u8; 32]).verify_preview(t1, &token, NOW),
            None
        );
        for junk in ["", "a.b.c", "x", &format!("{token}.x")] {
            assert_eq!(keys.verify_preview(t1, junk, NOW), None, "{junk}");
        }
    }

    #[test]
    fn astro_keys_are_stable_per_tenant() {
        let keys = ThemeKeys::new(&[7u8; 32]);
        let (t1, t2) = (Uuid::now_v7(), Uuid::now_v7());
        assert_eq!(keys.astro_key(t1), keys.astro_key(t1));
        assert_ne!(keys.astro_key(t1), keys.astro_key(t2));
        assert_ne!(keys.astro_key(t1), ThemeKeys::new(&[8u8; 32]).astro_key(t1));
    }
}
