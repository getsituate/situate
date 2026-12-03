use std::{env, fs, io::Write, path::PathBuf, process::Command};

const ID: &str = "SITUATE_GOOGLE_TEST_CLIENT_ID";
const SECRET: &str = "SITUATE_GOOGLE_TEST_CLIENT_SECRET";
const LEGACY_ID: &str = "SITUATE_GMAIL_TEST_CLIENT_ID";
const LEGACY_SECRET: &str = "SITUATE_GMAIL_TEST_CLIENT_SECRET";
const INPUT: &str = "SITUATE_GOOGLE_BUILD_INPUT";
const IOS_ID: &str = "SITUATE_GOOGLE_IOS_TEST_CLIENT_ID";

pub fn write_config() {
    for key in [
        "CI",
        "GITHUB_ACTIONS",
        ID,
        SECRET,
        LEGACY_ID,
        LEGACY_SECRET,
        INPUT,
        IOS_ID,
    ] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    let pair = if matches!(
        env::var("CARGO_CFG_TARGET_OS").as_deref(),
        Ok("macos" | "windows")
    ) {
        let [id, secret] = build_inputs();
        if id.is_empty() && secret.is_empty() {
            None
        } else {
            assert!(
                id.strip_suffix(".apps.googleusercontent.com")
                    .is_some_and(valid)
                    && id.len() <= 256
                    && valid(&secret),
                "Set both SITUATE_GOOGLE_TEST_CLIENT_ID and SITUATE_GOOGLE_TEST_CLIENT_SECRET to valid Google desktop OAuth client values."
            );
            Some((id, secret))
        }
    } else {
        None
    };
    let directory = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
    let mut options = fs::OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(directory.join("google-oauth-config.rs"))
        .expect("Cannot open Google build configuration output");
    writeln!(file, "{pair:?}").expect("Cannot write Google build configuration");
}

fn valid(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn build_inputs() -> [String; 2] {
    if let Some(input) = env::var_os(INPUT) {
        let path = PathBuf::from(input);
        println!("cargo:rerun-if-changed={}", path.display());
        let bytes = fs::read(path).expect("Cannot read Google release build inputs");
        return decode(&bytes);
    }
    let read = |key| match env::var(key) {
        Ok(value) => Some(value),
        Err(env::VarError::NotPresent) => None,
        Err(env::VarError::NotUnicode(_)) => panic!("Google build input must be UTF-8: {key}"),
    };
    let hosted = matches!(env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
    let configured =
        |value: &Option<String>| value.as_ref().is_some_and(|v| !hosted || !v.is_empty());
    let mut inputs = [read(ID), read(SECRET)];
    if !inputs.iter().any(configured) {
        inputs = [read(LEGACY_ID), read(LEGACY_SECRET)];
    }
    if hosted
        || env::var_os("CI").is_some_and(|value| !value.is_empty())
        || inputs.iter().all(Option::is_some)
    {
        return inputs.map(Option::unwrap_or_default);
    }
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let dotenv = repository.join(".env");
    println!("cargo:rerun-if-changed={}", dotenv.display());
    if matches!(fs::symlink_metadata(&dotenv), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
    {
        return inputs.map(Option::unwrap_or_default);
    }
    let script = repository.join("client/scripts/google-build-inputs.mjs");
    println!("cargo:rerun-if-changed={}", script.display());
    println!(
        "cargo:rerun-if-changed={}",
        repository
            .join("client/scripts/private-dotenv.mjs")
            .display()
    );
    let output = Command::new("node")
        .env_clear()
        .envs(
            [
                "PATH",
                "HOME",
                "VOLTA_HOME",
                ID,
                SECRET,
                LEGACY_ID,
                LEGACY_SECRET,
            ]
            .into_iter()
            .filter_map(|key| env::var_os(key).map(|value| (key, value))),
        )
        .arg(script)
        .output()
        .expect("Google build inputs require the repository's Volta-managed Node.js");
    assert!(
        output.status.success(),
        "Cannot read Google build inputs from the repository-root .env. Check its access and permissions (0600)."
    );
    decode(&output.stdout)
}

fn decode(bytes: &[u8]) -> [String; 2] {
    serde_json::from_slice(bytes).unwrap_or_else(|_| panic!("Invalid Google build input format"))
}
