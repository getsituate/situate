use situate_host_api::external::ExternalOpenHost;
use std::{
    ffi::OsStr,
    io,
    process::{Command, Stdio},
};

pub struct Host;

impl ExternalOpenHost for Host {
    fn open(target: &OsStr) -> io::Result<()> {
        launch(Command::new("/usr/bin/open").arg("--").arg(target))
    }

    fn reveal(target: &std::path::Path) -> io::Result<()> {
        launch(Command::new("/usr/bin/open").args(["-R", "--"]).arg(target))
    }
}

fn launch(command: &mut Command) -> io::Result<()> {
    let status = command
        .env_remove("SITUATE_GOOGLE_TEST_CLIENT_ID")
        .env_remove("SITUATE_GOOGLE_TEST_CLIENT_SECRET")
        .env_remove("SITUATE_GMAIL_TEST_CLIENT_ID")
        .env_remove("SITUATE_GMAIL_TEST_CLIENT_SECRET")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(status.to_string()))
    }
}
