use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn main() {
    // 패치 번호: 빌드할 때마다 1씩 올린다(중간 번호는 릴리스할 때만 수동으로 올린다).
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let counter = manifest.join(".buildnum");
    let prev: u32 = fs::read_to_string(&counter)
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    let next = prev.saturating_add(1);
    let _ = fs::write(&counter, format!("{next}\n"));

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
