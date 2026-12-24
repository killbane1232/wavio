//! Release identity is compiled into both the UI and GitHub update client.
//! The private signing key is never part of a build job.
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;

pub const VERSION: &str = match option_env!("RUSTIO_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};
pub const REPOSITORY: &str = match option_env!("RUSTIO_REPOSITORY") {
    Some(repo) => repo,
    None => "killbane1232/wavio",
};
const PUBLIC_KEY: &[u8; 44] = include_bytes!("../signing/release-public.der");
const ED25519_SPKI: &[u8] = &[
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

/// Stable tags only. This must agree with the Android versionCode calculation.
pub fn version_code(version: &str) -> Option<u32> {
    let mut parts = version.split('.');
    let mut next = |limit| {
        let s = parts.next()?;
        if s.is_empty()
            || (s.starts_with('0') && s.len() > 1)
            || !s.bytes().all(|c| c.is_ascii_digit())
        {
            return None;
        }
        s.parse::<u32>().ok().filter(|n| *n <= limit)
    };
    let code = next(2099)? * 1_000_000 + next(999)? * 1000 + next(999)?;
    (parts.next().is_none() && code > 0).then_some(code)
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Asset {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub tag: String,
    pub version: String,
    pub repository: String,
    pub assets: Vec<Asset>,
}

pub fn verify(manifest: &[u8], signature: &[u8]) -> Result<Manifest, String> {
    let key = PUBLIC_KEY
        .strip_prefix(ED25519_SPKI)
        .ok_or("Malformed signing identity")?;
    verify_with_key(manifest, signature, key)
}

fn verify_with_key(bytes: &[u8], signature: &[u8], key: &[u8]) -> Result<Manifest, String> {
    UnparsedPublicKey::new(&ED25519, key)
        .verify(bytes, signature)
        .map_err(|_| "Invalid release signature")?;
    let manifest: Manifest =
        serde_json::from_slice(bytes).map_err(|_| "Invalid release manifest")?;
    let version = &manifest.version;
    if version_code(version).is_none()
        || manifest.tag.strip_prefix('v').unwrap_or(&manifest.tag) != version
        || manifest.repository != REPOSITORY
    {
        return Err("Unexpected release identity".into());
    }
    let required: &[&str] = match manifest.assets.len() {
        1 => &["android.apk"],
        2 => &["android.apk", "macos-arm64.zip"],
        _ => return Err("Unexpected release asset count".into()),
    };
    for suffix in required {
        let filename = format!("Rustio-{version}-{suffix}");
        if !manifest.assets.iter().any(|a| {
            a.name == filename
                && a.size > 0
                && a.sha256.len() == 64
                && a.sha256
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        }) {
            return Err("Invalid release asset".into());
        }
    }
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::{
        rand::SystemRandom,
        signature::{Ed25519KeyPair, KeyPair},
    };

    #[test]
    fn version_order_is_numeric_and_android_safe() {
        assert_eq!(version_code("1.6.1"), Some(1_006_001));
        assert!(version_code("1.10.0") > version_code("1.9.999"));
        assert_eq!(version_code("2099.999.999"), Some(2_099_999_999));
        for invalid in [
            "0.0.0", "1.02.0", "v1.0.0", "1.2", "1.2.3.4", "1.0.0-rc", "1.0.+1", "2100.0.0",
            "1.1000.0", "1.0.1000",
        ] {
            assert_eq!(version_code(invalid), None);
        }
        assert!(version_code(VERSION).is_some());
        assert!(PUBLIC_KEY.starts_with(ED25519_SPKI));
    }

    #[test]
    fn checks_identity_and_asset_set_before_offering_an_update() {
        let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(key.as_ref()).unwrap();
        let assets = ["android.apk", "macos-arm64.zip"].map(|suffix| {
            serde_json::json!({
                "name": format!("Rustio-1.10.0-{suffix}"),
                "size": 11,
                "sha256": "a".repeat(64),
            })
        });
        let mut data = serde_json::json!({
            "tag": "v1.10.0",
            "version": "1.10.0",
            "repository": REPOSITORY,
            "assets": assets,
        });
        let body = serde_json::to_vec(&data).unwrap();
        let signature = pair.sign(&body);
        let verify_test =
            |bytes: &[u8], sig: &[u8]| verify_with_key(bytes, sig, pair.public_key().as_ref());
        assert!(verify_test(&body, signature.as_ref()).is_ok());
        assert!(verify(&body, signature.as_ref()).is_err());
        let accepts = |files: &[serde_json::Value]| {
            let mut release = data.clone();
            release["assets"] = serde_json::json!(files);
            let bytes = serde_json::to_vec(&release).unwrap();
            verify_test(&bytes, pair.sign(&bytes).as_ref()).is_ok()
        };
        assert!(accepts(&assets[..1]));
        assert!(!accepts(&assets[1..]));
        assert!(!accepts(&[]));
        assert!(!accepts(&[assets[0].clone(), assets[0].clone()]));
        assert!(!accepts(&[
            assets[0].clone(),
            assets[1].clone(),
            assets[1].clone()
        ]));
        data["assets"][0]["size"] = 12.into();
        assert!(verify_test(&serde_json::to_vec(&data).unwrap(), signature.as_ref()).is_err());
        data["assets"][0]["name"] = "../something.apk".into();
        let body = serde_json::to_vec(&data).unwrap();
        assert!(verify_test(&body, pair.sign(&body).as_ref()).is_err());
    }
}
