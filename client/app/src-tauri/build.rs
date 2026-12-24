mod google_build;

use std::time::Instant;

fn report_native_phase(release: bool, phase: &str, arch: &str, started: Instant) {
    // Cargo hides ordinary build-script output on success.
    if release {
        println!(
            "cargo:warning={{\"phase\":\"{phase}\",\"arch\":\"{arch}\",\"elapsedMs\":{}}}",
            started.elapsed().as_millis()
        );
    }
}

fn build_ios_dictation() {
    use std::{path::Path, process::Command};

    let target = std::env::var("TARGET").expect("Rust target is required");
    let (arch, sdk, suffix) = match target.as_str() {
        "aarch64-apple-ios" => ("arm64", "iphoneos", ""),
        "aarch64-apple-ios-sim" => ("arm64", "iphonesimulator", "-simulator"),
        "x86_64-apple-ios" => ("x86_64", "iphonesimulator", "-simulator"),
        _ => panic!("Unsupported iOS dictation target: {target}"),
    };
    for input in [
        "tauri.conf.json",
        "dictation/Package.swift",
        "dictation/Package.resolved",
        "dictation/Sources",
    ] {
        println!("cargo:rerun-if-changed={input}");
    }
    let config: serde_json::Value =
        serde_json::from_str(include_str!("tauri.conf.json")).expect("Invalid Tauri configuration");
    let minimum = config["bundle"]["iOS"]["minimumSystemVersion"]
        .as_str()
        .expect("iOS minimum system version is required");
    let triple = format!("{arch}-apple-ios{minimum}{suffix}");
    let sdk_path = Command::new("xcrun")
        .args(["--sdk", sdk, "--show-sdk-path"])
        .output()
        .expect("An iOS SDK is required");
    assert!(sdk_path.status.success(), "Could not locate {sdk}");
    let sdk_path = String::from_utf8(sdk_path.stdout).unwrap();
    let scratch = format!("dictation/.build/{target}");
    let args = [
        "build",
        "--package-path",
        "dictation",
        "--scratch-path",
        &scratch,
        "--triple",
        &triple,
        "--sdk",
        sdk_path.trim(),
        "--disable-automatic-resolution",
        "-c",
        "release",
        "--product",
        "SituateDictation",
    ];
    // SwiftPM compiles the manifest for macOS even when its product targets iOS.
    let mut swift = Command::new("swift");
    swift.env_remove("SDKROOT").args(args);
    let status = swift.status().expect("Swift 6.2 or later is required");
    assert!(
        status.success(),
        "Could not build the iOS dictation runtime"
    );
    let output = swift
        .arg("--show-bin-path")
        .output()
        .expect("Could not locate the iOS dictation runtime");
    assert!(output.status.success());
    let directory = String::from_utf8(output.stdout).unwrap();
    let directory = directory.trim();
    assert!(Path::new(directory).join("libSituateDictation.a").is_file());
    println!("cargo:rustc-link-search=native={directory}");
    println!("cargo:rustc-link-lib=static=SituateDictation");
    println!("cargo:rustc-link-lib=dylib=c++");
    for framework in [
        "AVFAudio",
        "AVFoundation",
        "CoreML",
        "Accelerate",
        "Network",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}

fn embed_user_guides() {
    use std::{fmt::Write, fs, path::PathBuf};

    let root = "../src/user-guide/content";
    for input in ["catalog.json", "articles", "de"] {
        println!("cargo:rerun-if-changed={root}/{input}");
    }
    let catalog: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(format!("{root}/catalog.json")).unwrap())
            .expect("Invalid user guide catalog");
    let mut articles = String::from("&[\n");
    for chapter in catalog["chapters"].as_array().unwrap() {
        for group in chapter["groups"].as_array().unwrap() {
            for id in group["articles"].as_array().unwrap() {
                let id = id.as_str().unwrap();
                assert!(
                    id.starts_with(|c: char| c.is_ascii_lowercase())
                        && id
                            .bytes()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'),
                    "Invalid user guide ID: {id}"
                );
                for (language, directory) in [("en", "articles"), ("de", "de")] {
                    let path = format!("{root}/{directory}/{id}.adoc");
                    if language == "de" && !fs::exists(&path).unwrap() {
                        continue;
                    }
                    writeln!(articles, "({id:?}, {language:?}, include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/\", {path:?}))),").unwrap();
                }
            }
        }
    }
    articles.push(']');
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("user_guides.rs"), articles).expect("Could not embed user guides");
}

fn main() {
    google_build::write_config();
    embed_user_guides();
    println!("cargo:rerun-if-env-changed=SITUATE_MODELS_DEV_RELEASE_INPUT");
    println!("cargo:rerun-if-env-changed=SITUATE_POSTHOG_TOKEN");
    if let Ok(token) = std::env::var("SITUATE_POSTHOG_TOKEN") {
        assert!(
            token.is_empty()
                || token.strip_prefix("phc_").is_some_and(|value| {
                    (20..=200).contains(&value.len())
                        && value.bytes().all(|byte| byte.is_ascii_alphanumeric())
                }),
            "SITUATE_POSTHOG_TOKEN must be a public PostHog project token"
        );
    }
    let snapshot = std::env::var_os("SITUATE_MODELS_DEV_RELEASE_INPUT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("../src/ai/models-dev.snapshot.json"));
    let snapshot = snapshot
        .canonicalize()
        .expect("Models.dev snapshot is required");
    println!("cargo:rerun-if-changed={}", snapshot.display());
    println!(
        "cargo:rustc-env=SITUATE_MODELS_SNAPSHOT={}",
        snapshot.display()
    );
    for key in [
        "SITUATE_DISTRIBUTION",
        "SITUATE_SYNC_SERVICE_NAMESPACE",
        "SITUATE_DICTATION_MODEL_SOURCE",
        "SITUATE_UPDATER_PUBLIC_KEY",
        "SITUATE_UPDATER_ENDPOINT",
    ] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    if let Some(source) = std::env::var_os("SITUATE_DICTATION_MODEL_SOURCE") {
        assert!(
            std::env::var("PROFILE").as_deref() != Ok("release"),
            "SITUATE_DICTATION_MODEL_SOURCE is only supported in development builds"
        );
        assert!(
            std::path::Path::new(&source).is_absolute(),
            "SITUATE_DICTATION_MODEL_SOURCE must be an absolute directory path"
        );
        assert!(
            source.to_str().is_some_and(|value| !value.contains('\0')),
            "SITUATE_DICTATION_MODEL_SOURCE must be valid UTF-8 without NUL bytes"
        );
    }
    let target_os = std::env::var("CARGO_CFG_TARGET_OS");
    println!("cargo:rustc-check-cfg=cfg(sync_smoke)");
    if matches!(target_os.as_deref(), Ok("macos" | "windows"))
        && std::env::var_os("CARGO_FEATURE_NATIVE_SMOKE").is_some()
    {
        println!("cargo:rustc-cfg=sync_smoke");
    }
    println!(
        "cargo:rustc-check-cfg=cfg(ios_shell_preview, ios_shell_device_smoke, ios_shell_worker)"
    );
    let simulator_shell = std::env::var_os("CARGO_FEATURE_IOS_SHELL_PREVIEW").is_some();
    let device_shell = std::env::var_os("CARGO_FEATURE_IOS_SHELL_DEVICE_SMOKE").is_some();
    let worker_shell = std::env::var_os("CARGO_FEATURE_IOS_SHELL_WORKER_PREVIEW").is_some();
    let beta_shell = std::env::var_os("CARGO_FEATURE_IOS_SHELL_WORKER_BETA").is_some();
    if target_os.as_deref() == Ok("ios")
        && (simulator_shell || device_shell || worker_shell || beta_shell)
    {
        let abi = std::env::var("CARGO_CFG_TARGET_ABI");
        let profile = std::env::var("PROFILE");
        let native_smoke = std::env::var_os("CARGO_FEATURE_NATIVE_SMOKE").is_some();
        println!("cargo:rerun-if-env-changed=SITUATE_IOS_SHELL_BETA");
        assert!(
            simulator_shell as u8 + device_shell as u8 + worker_shell as u8 + beta_shell as u8 == 1
                && if beta_shell {
                    profile.as_deref() == Ok("release")
                        && abi.as_deref() == Ok("")
                        && !native_smoke
                        && std::env::var("SITUATE_IOS_SHELL_BETA").as_deref()
                            == Ok("app-store-connect")
                } else if device_shell {
                    profile.as_deref() == Ok("debug") && abi.as_deref() == Ok("") && !native_smoke
                } else {
                    profile.as_deref() == Ok("debug") && abi.as_deref() == Ok("sim")
                },
            "Select exactly one iOS shell variant for its test or App Store Connect build"
        );
        if device_shell {
            println!("cargo:rustc-cfg=ios_shell_device_smoke");
        }
        println!("cargo:rustc-cfg=ios_shell_preview");
        let bridge = if worker_shell || beta_shell {
            println!("cargo:rustc-cfg=ios_shell_worker");
            "ios-shell/worker-host.m"
        } else {
            "ios-shell/bridge.m"
        };
        println!("cargo:rerun-if-changed={bridge}");
        println!("cargo:rustc-link-lib=framework=Foundation");
        cc::Build::new()
            .file(bridge)
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .compile("situate_ios_shell_bridge");
    }
    let direct_release = std::env::var("SITUATE_DISTRIBUTION").as_deref() == Ok("direct")
        && std::env::var("PROFILE").as_deref() == Ok("release");
    let direct_macos_release = direct_release && target_os.as_deref() == Ok("macos");
    println!("cargo:rustc-check-cfg=cfg(hosted_sync)");
    let testflight = target_os.as_deref() == Ok("ios") && beta_shell;
    if (direct_macos_release || testflight)
        && std::env::var_os("CARGO_FEATURE_NATIVE_SMOKE").is_none()
    {
        assert!(
            std::env::var("SITUATE_SYNC_SERVICE_NAMESPACE").is_ok_and(|value| {
                value.len() == 64
                    && value
                        .bytes()
                        .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            }),
            "Hosted sync requires SITUATE_SYNC_SERVICE_NAMESPACE (64 lowercase hex digits)"
        );
        println!("cargo:rustc-cfg=hosted_sync");
    }
    if direct_release && matches!(target_os.as_deref(), Ok("macos" | "windows")) {
        assert!(
            std::env::var("SITUATE_UPDATER_PUBLIC_KEY").is_ok_and(|v| !v.trim().is_empty()),
            "Direct releases require SITUATE_UPDATER_PUBLIC_KEY"
        );
        assert!(
            std::env::var("SITUATE_UPDATER_ENDPOINT")
                .ok()
                .and_then(|v| url::Url::parse(&v).ok())
                .is_some_and(|url| {
                    url.scheme() == "https"
                        && url.host_str().is_some()
                        && url.username().is_empty()
                        && url.password().is_none()
                        && url.fragment().is_none()
                }),
            "Direct releases require an explicit HTTPS SITUATE_UPDATER_ENDPOINT"
        );
    }
    let dictation_arch = match std::env::var("TARGET").as_deref() {
        Ok("aarch64-apple-darwin") => Some("arm64"),
        Ok("x86_64-apple-darwin") => Some("x86_64"),
        _ => None,
    };
    if let Some(arch) = dictation_arch {
        println!("cargo:rerun-if-changed=dictation/Media");
        std::fs::create_dir_all("dictation/.build/media").unwrap();
        let started = Instant::now();
        let status = std::process::Command::new("clang")
            .args([
                "-dynamiclib",
                "-fobjc-arc",
                "-arch",
                "arm64",
                "-arch",
                "x86_64",
                "-mmacosx-version-min=14.0",
                "-framework",
                "Foundation",
                "-Wl,-install_name,@rpath/libSituateMedia.dylib",
                "dictation/Media/SystemMedia.m",
                "-o",
                "dictation/.build/media/libSituateMedia.dylib",
            ])
            .status()
            .expect("Clang is required for system media integration");
        assert!(status.success(), "Could not build system media integration");
        report_native_phase(direct_macos_release, "release-media-clang", arch, started);
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        // Tauri's resource manifest only reaches binaries, not the library test harness.
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
        );
        tauri_build::try_build(
            tauri_build::Attributes::new()
                .windows_attributes(tauri_build::WindowsAttributes::new_without_app_manifest()),
        )
        .expect("Could not prepare the Tauri build");
    } else {
        tauri_build::build();
    }
    if target_os.as_deref() == Ok("ios") {
        println!("cargo:rerun-if-changed=src/display-division.m");
        cc::Build::new()
            .file("src/display-division.m")
            .flag("-fobjc-arc")
            .compile("situate_display_division");
        build_ios_dictation();
    }
    if let Some(arch) = dictation_arch {
        println!("cargo:rerun-if-changed=dictation/Package.swift");
        println!("cargo:rerun-if-changed=dictation/Package.resolved");
        println!("cargo:rerun-if-changed=dictation/Sources");
        // SwiftPM's Xcode build system uses the same product path for both architectures.
        let scratch = format!("dictation/.build/{arch}");
        let args = [
            "build",
            "--package-path",
            "dictation",
            "--scratch-path",
            &scratch,
            "--arch",
            arch,
            "--disable-automatic-resolution",
            "-c",
            "release",
            "--product",
            "SituateDictation",
        ];
        let started = Instant::now();
        let status = std::process::Command::new("swift")
            .args(args)
            .status()
            .expect("Swift 6.2 or later is required");
        assert!(status.success(), "Could not build the dictation runtime");
        report_native_phase(direct_macos_release, "release-swift-build", arch, started);
        let started = Instant::now();
        let output = std::process::Command::new("swift")
            .args(args)
            .arg("--show-bin-path")
            .output()
            .expect("Could not locate the dictation runtime");
        assert!(output.status.success());
        report_native_phase(
            direct_macos_release,
            "release-swift-bin-path",
            arch,
            started,
        );
        println!(
            "cargo:rustc-link-search=native={}",
            String::from_utf8(output.stdout).unwrap().trim()
        );
        println!("cargo:rustc-link-lib=static=SituateDictation");
        let developer = std::process::Command::new("xcode-select")
            .arg("-p")
            .output()
            .expect("Xcode is required");
        assert!(developer.status.success());
        let developer = String::from_utf8(developer.stdout).unwrap();
        println!(
            "cargo:rustc-link-search=native={}/Toolchains/XcodeDefault.xctoolchain/usr/lib/swift/macosx",
            developer.trim()
        );
        println!("cargo:rustc-link-search=native=/usr/lib/swift");
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
        println!("cargo:rustc-link-lib=dylib=c++");
        for framework in ["AppKit", "AVFoundation", "CoreML", "Accelerate", "Network"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
}
