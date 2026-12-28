//! Certificate metadata from the actual browser TLS connection, including proxies.
use anyhow::{Context, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use chromiumoxide::{Page, cdp::browser_protocol::network::GetCertificateParams};
use serde_json::{Value, json};
use sha2::{Digest, Sha256, Sha512};
use x509_parser::prelude::*;
fn name(name: &X509Name<'_>) -> Value {
    let mut result = serde_json::Map::new();
    for attr in name.iter_attributes() {
        let oid = attr.attr_type().to_id_string();
        let key = match oid.as_str() {
            "2.5.4.3" => "CN",
            "2.5.4.6" => "C",
            "2.5.4.7" => "L",
            "2.5.4.8" => "ST",
            "2.5.4.10" => "O",
            "2.5.4.11" => "OU",
            "1.2.840.113549.1.9.1" => "emailAddress",
            "0.9.2342.19200300.100.1.25" => "DC",
            "0.9.2342.19200300.100.1.1" => "UID",
            _ => &oid,
        };
        let value = json!(attr.as_str().unwrap_or(""));
        if let Some(previous) = result.get_mut(key) {
            if let Some(values) = previous.as_array_mut() {
                values.push(value)
            } else {
                *previous = json!([previous.clone(), value])
            }
        } else {
            result.insert(key.into(), value);
        }
    }
    Value::Object(result)
}
fn fingerprint(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}
pub fn parse(encoded: &str) -> Result<Value> {
    let der = STANDARD.decode(encoded)?;
    let (_, cert) =
        X509Certificate::from_der(&der).map_err(|e| anyhow::anyhow!("Invalid certificate: {e}"))?;
    let date = |t: ASN1Time| {
        chrono::DateTime::from_timestamp(t.timestamp(), 0)
            .map(|v| v.format("%b %e %H:%M:%S %Y GMT").to_string())
            .unwrap_or_default()
    };
    let sha256 = fingerprint(&Sha256::digest(&der));
    let mut result = json!({"subject":name(cert.subject()),"issuer":name(cert.issuer()),"validFrom":date(cert.validity().not_before),"validTo":date(cert.validity().not_after),"serialNumber":cert.raw_serial().iter().map(|b|format!("{b:02X}")).collect::<String>(),"fingerprint":sha256,"fingerprint256":sha256,"fingerprint512":fingerprint(&Sha512::digest(&der)),"raw":encoded});
    if let Some(san) = cert.subject_alternative_name()? {
        let names = san
            .value
            .general_names
            .iter()
            .filter_map(|n| match n {
                GeneralName::DNSName(s) => Some(format!("DNS:{s}")),
                GeneralName::URI(s) => Some(format!("URI:{s}")),
                GeneralName::RFC822Name(s) => Some(format!("email:{s}")),
                GeneralName::IPAddress(bytes) => match bytes.len() {
                    4 => Some(format!(
                        "IP Address:{}",
                        std::net::Ipv4Addr::from(<[u8; 4]>::try_from(*bytes).unwrap())
                    )),
                    16 => Some(format!(
                        "IP Address:{}",
                        std::net::Ipv6Addr::from(<[u8; 16]>::try_from(*bytes).unwrap())
                    )),
                    _ => None,
                },
                _ => None,
            })
            .collect::<Vec<_>>();
        result["subjectAltName"] = json!(names.join(", "));
    }
    Ok(result)
}
pub async fn capture(page: &Page, url: &str) -> Result<Option<Value>> {
    let url = url::Url::parse(url)?;
    if url.scheme() != "https" {
        return Ok(None);
    }
    let cert = page
        .execute(GetCertificateParams::new(
            url.origin().ascii_serialization(),
        ))
        .await?;
    let encoded = cert
        .result
        .table_names
        .first()
        .context("Browser returned no TLS certificate")?;
    Ok(Some(parse(encoded)?))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_node_certificate_fields() {
        let expected: Value =
            serde_json::from_str(include_str!("../tests/certificates/expected.json")).unwrap();
        assert_eq!(parse(expected["raw"].as_str().unwrap()).unwrap(), expected);
    }
    #[test]
    fn rejects_invalid_der() {
        assert!(parse("YWJj").is_err());
    }
}
