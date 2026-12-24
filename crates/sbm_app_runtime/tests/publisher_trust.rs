//! A publisher that signed once goes on signing with the same key, over every
//! plugin of its own.

use std::collections::BTreeMap;
use std::path::PathBuf;

use aws_lc_rs::signature::{KeyPair, ML_DSA_87_SIGNING, PqdsaKeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::json;
use sha2::{Digest, Sha256};
use tempfile::tempdir;

use sbm_app_runtime::engine::build_engine;
use sbm_app_runtime::manager::{ManagerError, PluginManager};
use sbm_app_runtime::sign::{PUBLISHER_KEY_PREFIX, SIGNATURE_FILE, listing};

fn probe_wasm() -> Vec<u8> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = root.join("target/app-guests");
    let status = std::process::Command::new(env!("CARGO"))
        .args(["build", "--release", "--target", "wasm32-wasip2", "--manifest-path"])
        .arg(root.join("monitor/tests/apps/probe/Cargo.toml"))
        .arg("--target-dir")
        .arg(&target)
        .env_remove("RUSTFLAGS")
        .status()
        .expect("cargo");
    assert!(status.success(), "building the probe needs `rustup target add wasm32-wasip2`");
    std::fs::read(target.join("wasm32-wasip2/release/sbm_app_probe.wasm")).unwrap()
}

fn package(wasm: &[u8], id: &str, version: &str, key: Option<&PqdsaKeyPair>) -> Vec<u8> {
    let (publisher, name) = id.split_once('.').unwrap();
    let manifest = json!({
        "publisher": publisher, "name": name, "version": version, "api": 2, "kind": "wasm",
        "title": "Probe", "permissions": ["process", "root", "network"],
    });
    let mut files = BTreeMap::from([
        ("manifest.json".to_string(), manifest.to_string().into_bytes()),
        ("backend.wasm".to_string(), wasm.to_vec()),
    ]);
    if let Some(pair) = key {
        let mut signature = vec![0; ML_DSA_87_SIGNING.signature_len()];
        pair.sign(&Sha256::digest(listing(&files).as_bytes()), &mut signature).unwrap();
        let key = format!("{PUBLISHER_KEY_PREFIX}{}", STANDARD.encode(pair.public_key().as_ref()));
        let doc = json!({ "key": key, "signature": STANDARD.encode(signature) });
        files.insert(SIGNATURE_FILE.to_string(), doc.to_string().into_bytes());
    }
    let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for (path, data) in &files {
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append_data(&mut header, path, data.as_slice()).unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

#[test]
fn the_first_key_of_a_publisher_is_the_one_it_keeps() {
    let wasm = probe_wasm();
    let (one, other) = (
        PqdsaKeyPair::generate(&ML_DSA_87_SIGNING).unwrap(),
        PqdsaKeyPair::generate(&ML_DSA_87_SIGNING).unwrap(),
    );
    let root = tempdir().unwrap();
    let manager = || {
        PluginManager::with_engine(root.path().to_path_buf(), build_engine(cfg!(feature = "pulley")).unwrap()).unwrap()
    };
    let mgr = manager();
    let install = |mgr: &PluginManager, id: &str, version: &str, key: Option<&PqdsaKeyPair>| {
        mgr.install_fsba(&package(&wasm, id, version, key), "en", true)
    };
    let refused = |r: Result<_, ManagerError>| {
        assert!(matches!(r.map(|_: sbm_app_runtime::manager::PluginSnapshot| ()), Err(ManagerError::PublisherKeyChanged { ref publisher }) if publisher == "acme"));
    };

    // Unsigned until now: signing it is an improvement.
    assert_eq!(install(&mgr, "acme.one", "1.0.0", None).unwrap().publisher_key, None);
    let signed = install(&mgr, "acme.one", "1.1.0", Some(&one)).unwrap();
    assert!(signed.publisher_key.as_deref().is_some_and(|k| k.starts_with(PUBLISHER_KEY_PREFIX)));
    assert_eq!(signed.signer, None, "a publisher's own key is no first-party one");
    // The unsigned one is not to be gone back to.
    assert_eq!(signed.previous_version, None);

    // Kept over a restart, for its updates and for the publisher's other plugins.
    drop(mgr);
    let mgr = manager();
    for (id, key) in [("acme.one", None), ("acme.one", Some(&other)), ("acme.two", None), ("acme.two", Some(&other))] {
        refused(install(&mgr, id, "2.0.0", key));
    }
    let two = install(&mgr, "acme.two", "1.0.0", Some(&one)).unwrap();
    assert_eq!(two.publisher_key, signed.publisher_key);
    // Another publisher is another matter, and so is a directory in development.
    install(&mgr, "else.one", "1.0.0", Some(&other)).unwrap();
    let dev = tempdir().unwrap();
    let manifest = |name: &str| {
        json!({ "publisher": "acme", "name": name, "version": "9.0.0", "api": 2, "kind": "wasm",
                "title": "Dev", "permissions": ["process", "root", "network"] })
        .to_string()
    };
    std::fs::write(dev.path().join("backend.wasm"), &wasm).unwrap();
    std::fs::write(dev.path().join("manifest.json"), manifest("one")).unwrap();
    refused(mgr.mount_dev_dir(dev.path().to_path_buf(), "en", true));
    std::fs::write(dev.path().join("manifest.json"), manifest("three")).unwrap();
    mgr.mount_dev_dir(dev.path().to_path_buf(), "en", true).unwrap();

    // With its plugins gone, the publisher is met for the first time again.
    for id in ["acme.one", "acme.two", "acme.three"] {
        mgr.remove(id).unwrap();
    }
    install(&mgr, "acme.one", "3.0.0", Some(&other)).unwrap();
}

#[test]
fn a_withdrawn_version_is_turned_off_until_it_is_replaced() {
    use sbm_app_runtime::revocation::Revocations;

    let wasm = probe_wasm();
    let root = tempdir().unwrap();
    let mgr = PluginManager::with_engine(root.path().to_path_buf(), build_engine(cfg!(feature = "pulley")).unwrap()).unwrap();
    let install = |id: &str, version: &str| mgr.install_fsba(&package(&wasm, id, version, None), "en", true);
    install("acme.one", "1.0.0").unwrap();
    install("acme.two", "1.0.0").unwrap();
    let list = |issued, versions: &[&str]| {
        Revocations::unsigned(issued, json!([{ "id": "acme.one", "versions": versions, "reason": { "en": "Leaks keys", "zh": "泄露密钥" } }]))
    };

    assert_eq!(mgr.set_revocations(list(2, &["1.0.0"])).unwrap(), ["acme.one"]);
    let off = mgr.get("acme.one", "zh").unwrap();
    assert_eq!((off.enabled, off.revoked.as_deref()), (false, Some("泄露密钥")));
    assert!(mgr.get("acme.two", "en").unwrap().enabled);
    assert!(matches!(mgr.set_enabled("acme.one", true), Err(ManagerError::Revoked { ref reason }) if reason == "Leaks keys"));
    // An older list takes nothing back.
    assert!(mgr.set_revocations(list(1, &["9.9.9"])).unwrap().is_empty());
    assert!(matches!(install("acme.one", "1.0.0"), Err(ManagerError::Revoked { .. })));

    // A version it does not name runs at once; going back to the withdrawn one is refused.
    let fixed = install("acme.one", "1.0.1").unwrap();
    assert_eq!((fixed.enabled, fixed.revoked), (true, None));
    assert!(matches!(mgr.rollback("acme.one", "en"), Err(ManagerError::Revoked { .. })));

    // One turned off by its owner stays off.
    mgr.set_enabled("acme.two", false).unwrap();
    install("acme.two", "1.0.1").unwrap();
    assert!(!mgr.get("acme.two", "en").unwrap().enabled);
}
