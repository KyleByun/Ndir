use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn main() {
    // 버전 규칙: 첫 자리는 손으로, 가운데는 push 할 때, 마지막(패치)은 빌드할 때마다 1.
    // 가운데 자리가 바뀌면 패치를 0 부터 다시 센다(0.11.0 다음 빌드가 0.11.1).
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let counter = manifest.join(".buildnum");
    let seen_version = manifest.join(".buildver");
    let version = (
        std::env::var("CARGO_PKG_VERSION_MAJOR").unwrap_or_default(),
        std::env::var("CARGO_PKG_VERSION_MINOR").unwrap_or_default(),
    );
    let key = format!("{}.{}", version.0, version.1);
    let prev_key = fs::read_to_string(&seen_version).unwrap_or_default();
    let restarted = prev_key.trim() != key;

    let prev: u32 = if restarted {
        0
    } else {
        fs::read_to_string(&counter)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0)
    };
    let next = prev.saturating_add(1);
    let _ = fs::write(&counter, format!("{next}\n"));
    let _ = fs::write(&seen_version, format!("{key}\n"));

    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    println!("cargo:rustc-env=NDIR_BUILD_NUM={next}");
    println!("cargo:rustc-env=NDIR_BUILD_EPOCH={secs}");
    // 소스가 바뀔 때만 빌드 스크립트를 다시 돌린다(.buildnum 자체는 감시하지 않는다).
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=Cargo.toml");
}
