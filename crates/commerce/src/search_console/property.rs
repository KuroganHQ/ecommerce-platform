use platform::Error;
use platform::db::TenantTx;
use reqwest::Url;

use crate::markets::invalid;
use crate::tenancy::normalize_host;

const DOMAIN: &str = "sc-domain:";
const MAX: usize = 500;

#[derive(Debug, Clone)]
pub(super) struct Host {
    name: String,
    platform: bool,
}

pub(super) async fn hosts(tx: &mut TenantTx) -> Result<Vec<Host>, Error> {
    let hosts = sqlx::query_as!(
        Host,
        r#"SELECT hostname AS name, platform.is_platform_hostname(hostname) AS "platform!"
           FROM platform.domains WHERE tenant_id = $1 AND verified_at IS NOT NULL
           ORDER BY 2, is_primary DESC, hostname"#,
        tx.tenant_id()
    );
    Ok(hosts.fetch_all(&mut **tx).await?)
}

pub(super) fn names(hosts: &[Host]) -> Vec<String> {
    hosts.iter().map(|h| h.name.clone()).collect()
}

pub(super) fn parse(typed: &str) -> Result<String, Error> {
    let typed = typed.trim();
    let wrong = || {
        invalid(
            "invalid_search_console_property",
            "expected an address like https://www.shop.example/ or sc-domain:shop.example",
        )
    };
    let property = if typed.contains("://") {
        let url = Url::parse(typed).map_err(|_| wrong())?;
        let plain = matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none();
        plain.then(|| url.to_string()).ok_or_else(wrong)?
    } else {
        let name = match typed.get(..DOMAIN.len()) {
            Some(start) if start.eq_ignore_ascii_case(DOMAIN) => &typed[DOMAIN.len()..],
            _ => typed,
        };
        format!("{DOMAIN}{}", normalize_host(name).map_err(|_| wrong())?)
    };
    if property.len() > MAX {
        return Err(wrong());
    }
    Ok(property)
}

pub(super) fn covers(property: &str, hosts: &[Host]) -> bool {
    match property.strip_prefix(DOMAIN) {
        Some(domain) => hosts.iter().any(|h| {
            h.name == domain
                || (!h.platform
                    && h.name.ends_with(&format!(".{domain}"))
                    && psl::domain_str(domain).is_some())
        }),
        None => own(property, hosts).is_some(),
    }
}

pub(super) fn own(address: &str, hosts: &[Host]) -> Option<Url> {
    let mut url = Url::parse(address).ok()?;
    let host = url.host_str()?;
    if !matches!(url.scheme(), "http" | "https") || !hosts.iter().any(|h| h.name == host) {
        return None;
    }
    url.set_query(None);
    url.set_fragment(None);
    Some(url)
}

pub(super) fn pages(hosts: &[Host]) -> String {
    let names: Vec<String> = hosts.iter().map(|h| h.name.replace('.', r"\.")).collect();
    format!("^https?://({})(:[0-9]+)?/", names.join("|"))
}
