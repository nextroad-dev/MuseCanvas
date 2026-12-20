//! Local Ed25519 update-signature verification tests.
//!
//! Uses an ephemeral keypair generated in memory strictly for testing. No production signing key
//! is committed, and nothing is signed for distribution, uploaded, or published.

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use musecanvas_lib::backup::manifest::sha256_bytes;
use musecanvas_lib::backup::updater_check::{
    canonical_update_message, verify_update_package, UpdateArtifactDescriptor,
};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};

fn make_signed_fixture(
    version: &str,
    platform: &str,
    artifact: &[u8],
) -> (Vec<u8>, UpdateArtifactDescriptor) {
    let rng = SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).expect("ephemeral test keygen");
    let keypair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("parse ephemeral key");
    let sha = sha256_bytes(artifact);
    let msg = canonical_update_message(version, platform, &sha);
    let sig = keypair.sign(&msg);
    let descriptor = UpdateArtifactDescriptor {
        version: version.to_owned(),
        platform: platform.to_owned(),
        url: format!("https://updates.example.test/musecanvas/{platform}/{version}.bin"),
        sha256: sha,
        signature_base64: STANDARD.encode(sig.as_ref()),
    };
    (keypair.public_key().as_ref().to_vec(), descriptor)
}

#[test]
fn valid_local_test_ed25519_signature_is_accepted() {
    let artifact = b"synthetic-local-test-installer-payload-v0.2.0";
    let (pub_key, descriptor) = make_signed_fixture("0.2.0", "windows-x86_64", artifact);
    verify_update_package("0.1.0", &descriptor, artifact, &pub_key)
        .expect("valid ephemeral test signature must pass");
}

#[test]
fn rejects_tampered_payload_wrong_key_missing_signature_downgrade_and_insecure_url() {
    let artifact = b"synthetic-local-test-installer-payload-v0.2.0";
    let (pub_key, descriptor) = make_signed_fixture("0.2.0", "windows-x86_64", artifact);

    // 1. Tampered artifact bytes (hash mismatch)
    let mut tampered = artifact.to_vec();
    tampered[0] ^= 0x01;
    assert!(verify_update_package("0.1.0", &descriptor, &tampered, &pub_key).is_err());

    // 2. Tampered artifact with re-computed hash (signature mismatch)
    let mut rehashed = descriptor.clone();
    rehashed.sha256 = sha256_bytes(&tampered);
    assert!(verify_update_package("0.1.0", &rehashed, &tampered, &pub_key).is_err());

    // 3. Wrong public key
    let (other_key, _) = make_signed_fixture("0.2.0", "windows-x86_64", artifact);
    assert!(verify_update_package("0.1.0", &descriptor, artifact, &other_key).is_err());

    // 4. Missing signature
    let mut missing_sig = descriptor.clone();
    missing_sig.signature_base64 = String::new();
    assert!(verify_update_package("0.1.0", &missing_sig, artifact, &pub_key).is_err());

    // 5. Corrupted signature bit
    let mut bad_sig_bytes = STANDARD.decode(&descriptor.signature_base64).unwrap();
    bad_sig_bytes[10] ^= 0x80;
    let mut bad_sig = descriptor.clone();
    bad_sig.signature_base64 = STANDARD.encode(bad_sig_bytes);
    assert!(verify_update_package("0.1.0", &bad_sig, artifact, &pub_key).is_err());

    // 6. Cross-platform replay (signature bound to windows-x86_64)
    let mut wrong_platform = descriptor.clone();
    wrong_platform.platform = "darwin-aarch64".to_owned();
    assert!(verify_update_package("0.1.0", &wrong_platform, artifact, &pub_key).is_err());

    // 7. Version downgrade or same version
    assert!(verify_update_package("0.2.0", &descriptor, artifact, &pub_key).is_err());
    assert!(verify_update_package("0.3.0", &descriptor, artifact, &pub_key).is_err());

    // 8. Insecure HTTP URL or embedded credentials
    let mut http_desc = descriptor.clone();
    http_desc.url = "http://updates.example.test/app.bin".to_owned();
    assert!(verify_update_package("0.1.0", &http_desc, artifact, &pub_key).is_err());

    let mut cred_desc = descriptor;
    cred_desc.url = "https://user:pass@updates.example.test/app.bin".to_owned();
    assert!(verify_update_package("0.1.0", &cred_desc, artifact, &pub_key).is_err());
}
