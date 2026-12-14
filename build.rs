use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// `VERSION` 파일이 없을 때만 쓰는 기본값.
const DEFAULT_VERSION: &str = "0.10.0";

fn main() {
    // 버전은 `VERSION` 파일 **하나**에 보관한다(git 에 커밋되어 모든 OS 빌드가 같은 값을 쓴다).
    //   첫 자리 : 손으로 정한다(`scripts/bump_version.sh major`).
    //   가운데   : push 할 때 `scripts/release_push.sh` 가 올린다.
    //   마지막   : **릴리스 빌드**(`scripts/build_release.sh`)가 한 번 올리고 커밋한다.
    //
    // 여기서는 번호를 **올리지 않는다**. 빌드 스크립트는 `cargo check` 로도 실행되므로
    // 여기서 파일을 고치면 검사만 해도 버전이 바뀌고, 작업 복사본마다 같은 번호를 따로
    // 발급해 서로 다른 바이너리에 같은 번호가 붙는다. 발급은 릴리스 스크립트 한 곳에서만.
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let version_file = manifest.join("VERSION");

    let version = fs::read_to_string(&version_file)
        .map(|s| s.trim().to_string())
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_VERSION.to_string());
    let (_, _, patch) = parse_version(&version).unwrap_or((0, 10, 0));

    // 여러 타깃을 한 번에 빌드할 때는 호출자가 NDIR_BUILD_NUM 으로 번호를 고정한다.
    let patch = std::env::var("NDIR_BUILD_NUM")
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(patch);

    // 빌드 시각도 고정할 수 있다(같은 릴리스의 타깃들이 같은 스탬프를 갖게).
    let secs: u64 = std::env::var("NDIR_BUILD_EPOCH")
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0)
        });
    println!("cargo:rustc-env=NDIR_BUILD_NUM={patch}");
    println!("cargo:rustc-env=NDIR_BUILD_EPOCH={secs}");
    // VERSION 이 바뀌면(릴리스 스크립트가 커밋한 새 번호) 다시 빌드해야 한다.
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=VERSION");
    println!("cargo:rerun-if-env-changed=NDIR_BUILD_NUM");
    println!("cargo:rerun-if-env-changed=NDIR_BUILD_EPOCH");
}

/// `MAJOR.MINOR.PATCH` 를 푼다. 형식이 아니면 None.
fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let mut parts = text.trim().split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}
