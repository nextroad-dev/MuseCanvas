//! Local updater package & Ed25519 signature verification helper.
//!
//! NOTE: Live auto-updating (`tauri-plugin-updater`) requires fetching the plugin crate and
//! supplying real production signing keys via CI/release secrets. Neither is bundled in this
//! offline workspace. This module provides strict cryptographic verification logic (powered by
//! `ring::signature::ED25519`) so release pipelines and local tests can verify valid signatures
//! and reject tampered, wrong-key, downgraded, insecure-URL, or unsigned packages.

use crate::backup::manifest::{is_valid_sha256_hex, sha256_bytes};
use crate::contract::{AppError, AppResult};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use ring::signature::{UnparsedPublicKey, ED25519};
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateArtifactDescriptor {
    pub version: String,
    pub platform: String,
    pub url: String,
    pub sha256: String,
    pub signature_base64: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct SimpleSemver {
    major: u64,
    minor: u64,
    patch: u64,
}

fn parse_semver(raw: &str) -> AppResult<SimpleSemver> {
    let trimmed = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    let core = trimmed.split('-').next().unwrap_or(trimmed);
    let mut parts = core.split('.');
    let major = parts
        .next()
        .ok_or_else(|| AppError::invalid("invalid version string"))?
        .parse::<u64>()
        .map_err(|_| AppError::invalid("invalid major version"))?;
    let minor = parts
        .next()
        .ok_or_else(|| AppError::invalid("invalid version string"))?
        .parse::<u64>()
        .map_err(|_| AppError::invalid("invalid minor version"))?;
    let patch = parts
        .next()
        .ok_or_else(|| AppError::invalid("invalid version string"))?
        .parse::<u64>()
        .map_err(|_| AppError::invalid("invalid patch version"))?;
    if parts.next().is_some() {
        return Err(AppError::invalid("version string has unexpected extra segments"));
    }
    Ok(SimpleSemver {
        major,
        minor,
        patch,
    })
}

/// Canonical domain-separated message covered by the Ed25519 updater signature.
/// Binding version, platform, and artifact SHA-256 prevents replay or cross-platform substitution.
pub fn canonical_update_message(version: &str, platform: &str, artifact_sha256: &str) -> Vec<u8> {
    format!(
        "musecanvas-update-v1\nversion={}\nplatform={}\nsha256={}\n",
        version.trim(),
        platform.trim(),
        artifact_sha256.trim().to_ascii_lowercase()
    )
    .into_bytes()
}

pub fn validate_update_url(raw: &str) -> AppResult<()> {
    let parsed = Url::parse(raw.trim())
        .map_err(|_| AppError::invalid("update URL is invalid"))?;
    if parsed.scheme() != "https" {
        return Err(AppError::invalid("update URL must use HTTPS"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(AppError::invalid("update URL must not contain embedded credentials"));
    }
    if parsed.host_str().is_none_or(str::is_empty) {
        return Err(AppError::invalid("update URL must include a host"));
    }
    Ok(())
}

/// Strictly verifies an update package against an expected Ed25519 public key (32 raw bytes or
/// base64-encoded 32 bytes), rejecting missing/malformed/wrong-key/tampered signatures, hash
/// mismatches, insecure URLs, and version downgrades.
pub fn verify_update_package(
    current_version: &str,
    descriptor: &UpdateArtifactDescriptor,
    artifact_bytes: &[u8],
    public_key_bytes: &[u8],
) -> AppResult<()> {
    if public_key_bytes.len() != 32 {
        return Err(AppError::invalid("updater public key must be 32 bytes (Ed25519)"));
    }
    let current = parse_semver(current_version)?;
    let candidate = parse_semver(&descriptor.version)?;
    if candidate <= current {
        return Err(AppError::invalid(format!(
            "refusing update downgrade or identical version ({current_version} -> {})",
            descriptor.version
        )));
    }
    if descriptor.platform.trim().is_empty() {
        return Err(AppError::invalid("update platform must not be empty"));
    }
    validate_update_url(&descriptor.url)?;
    if !is_valid_sha256_hex(&descriptor.sha256) {
        return Err(AppError::invalid("update artifact SHA-256 is invalid"));
    }
    let actual_sha256 = sha256_bytes(artifact_bytes);
    if !actual_sha256.eq_ignore_ascii_case(&descriptor.sha256) {
        return Err(AppError::invalid("update artifact SHA-256 mismatch"));
    }
    let sig_b64 = descriptor.signature_base64.trim();
    if sig_b64.is_empty() {
        return Err(AppError::invalid("update signature is missing"));
    }
    let sig_bytes = STANDARD
        .decode(sig_b64)
        .map_err(|_| AppError::invalid("update signature is not valid base64"))?;
    if sig_bytes.len() != 64 {
        return Err(AppError::invalid("update Ed25519 signature must be 64 bytes"));
    }
    let msg = canonical_update_message(&descriptor.version, &descriptor.platform, &actual_sha256);
    let verifier = UnparsedPublicKey::new(&ED25519, public_key_bytes);
    verifier
        .verify(&msg, &sig_bytes)
        .map_err(|_| AppError::invalid("update Ed25519 signature verification failed"))
}

pub fn decode_public_key_base64(raw: &str) -> AppResult<Vec<u8>> {
    let bytes = STANDARD
        .decode(raw.trim())
        .map_err(|_| AppError::invalid("updater public key is not valid base64"))?;
    if bytes.len() != 32 {
        return Err(AppError::invalid("updater public key must decode to 32 bytes"));
    }
    Ok(bytes)
}

#[cfg(test)]
mod coverage_gaps {
    use super::*;

    #[test]
    fn semver_url_key_and_signature_validation_errors() {
        assert!(parse_semver("").unwrap_err().message.contains("invalid major"));
        assert!(parse_semver("1").unwrap_err().message.contains("invalid version"));
        assert!(parse_semver("1.x").unwrap_err().message.contains("invalid minor"));
        assert!(parse_semver("1.2").unwrap_err().message.contains("invalid version"));
        assert!(parse_semver("1.2.x").unwrap_err().message.contains("invalid patch"));
        assert!(parse_semver("1.2.3.4")
            .unwrap_err()
            .message
            .contains("extra segments"));
        assert_eq!(
            parse_semver(" v1.2.3-beta ").unwrap(),
            SimpleSemver { major: 1, minor: 2, patch: 3 }
        );

        assert!(validate_update_url("not a url").unwrap_err().message.contains("invalid"));
        assert!(validate_update_url("http://example.com/a")
            .unwrap_err()
            .message
            .contains("HTTPS"));
        assert!(validate_update_url("https://user:pass@example.com/a")
            .unwrap_err()
            .message
            .contains("credentials"));
        validate_update_url("https://example.com/update").unwrap();

        assert!(decode_public_key_base64("!!!").unwrap_err().message.contains("base64"));
        assert!(decode_public_key_base64("AAAA").unwrap_err().message.contains("32 bytes"));
        let key = [7u8; 32];
        assert_eq!(decode_public_key_base64(&STANDARD.encode(key)).unwrap(), key);

        let bytes = b"artifact";
        let sha = sha256_bytes(bytes);
        let base_desc = UpdateArtifactDescriptor {
            version: "2.0.0".into(),
            platform: "linux-x86_64".into(),
            url: "https://example.com/app.bin".into(),
            sha256: sha.clone(),
            signature_base64: STANDARD.encode([0u8; 64]),
        };
        assert!(verify_update_package("1.0.0", &base_desc, bytes, &[1u8; 31])
            .unwrap_err()
            .message
            .contains("32 bytes"));
        assert!(verify_update_package("bad", &base_desc, bytes, &key).is_err());
        let mut d = base_desc.clone();
        d.version = "1.0.0".into();
        assert!(verify_update_package("1.0.0", &d, bytes, &key)
            .unwrap_err()
            .message
            .contains("downgrade"));
        let mut d = base_desc.clone();
        d.platform = "  ".into();
        assert!(verify_update_package("1.0.0", &d, bytes, &key)
            .unwrap_err()
            .message
            .contains("platform"));
        let mut d = base_desc.clone();
        d.url = "http://example.com/app.bin".into();
        assert!(verify_update_package("1.0.0", &d, bytes, &key).is_err());
        let mut d = base_desc.clone();
        d.sha256 = "zz".into();
        assert!(verify_update_package("1.0.0", &d, bytes, &key)
            .unwrap_err()
            .message
            .contains("SHA-256 is invalid"));
        let mut d = base_desc.clone();
        d.sha256 = sha256_bytes(b"other");
        assert!(verify_update_package("1.0.0", &d, bytes, &key)
            .unwrap_err()
            .message
            .contains("mismatch"));
        let mut d = base_desc.clone();
        d.signature_base64 = "  ".into();
        assert!(verify_update_package("1.0.0", &d, bytes, &key)
            .unwrap_err()
            .message
            .contains("missing"));
        let mut d = base_desc.clone();
        d.signature_base64 = "!!!".into();
        assert!(verify_update_package("1.0.0", &d, bytes, &key)
            .unwrap_err()
            .message
            .contains("base64"));
        let mut d = base_desc.clone();
        d.signature_base64 = STANDARD.encode([0u8; 10]);
        assert!(verify_update_package("1.0.0", &d, bytes, &key)
            .unwrap_err()
            .message
            .contains("64 bytes"));
        assert!(verify_update_package("1.0.0", &base_desc, bytes, &key)
            .unwrap_err()
            .message
            .contains("signature verification failed"));
    }
}
