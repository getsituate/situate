use std::{env, net::IpAddr, time::Duration};

use postgres::{Client, Config, NoTls, config::Host};
use uuid::Uuid;

pub struct TestDatabase {
    admin: Client,
    name: String,
    url: String,
}

impl TestDatabase {
    pub fn new() -> Self {
        let base = env::var("SITUATE_SYNC_TEST_DATABASE_URL")
            .expect("postgres-tests requires SITUATE_SYNC_TEST_DATABASE_URL for a disposable PostgreSQL server");
        let mut admin = connect(&base);
        let disposable: bool = admin
            .query_one(
                "SELECT current_database() = 'situate_test' AND
                 to_regclass('public.situate_sync_test_runner') IS NOT NULL",
                &[],
            )
            .expect("check the PostgreSQL test runner marker")
            .get(0);
        assert!(
            disposable,
            "use the Docker smoke runner to provision PostgreSQL"
        );
        let name = format!("situate_sync_test_{}", Uuid::new_v4().simple());
        let separator = if base.contains('?') { '&' } else { '?' };
        let url = format!("{base}{separator}dbname={name}");
        let config = loopback_config(&url);
        assert_eq!(config.get_dbname(), Some(name.as_str()));
        admin
            .batch_execute(&format!("CREATE DATABASE {name} TEMPLATE template0"))
            .expect("create isolated test database (the test role needs CREATEDB)");
        Self { admin, name, url }
    }

    pub fn url(&self) -> &str {
        &self.url
    }
}

impl Drop for TestDatabase {
    fn drop(&mut self) {
        let cleanup = self
            .admin
            .batch_execute(&format!("DROP DATABASE {} WITH (FORCE)", self.name));
        if !std::thread::panicking() {
            cleanup.expect("remove isolated test database");
        }
    }
}

pub fn connect(url: &str) -> Client {
    let mut db = loopback_config(url)
        .connect(NoTls)
        .expect("connect to disposable test PostgreSQL");
    db.batch_execute("SET search_path TO account, sync, public")
        .unwrap();
    db
}

fn loopback_config(url: &str) -> Config {
    assert!(
        url.starts_with("postgresql://") || url.starts_with("postgres://"),
        "expected a PostgreSQL test URL"
    );
    let mut config: Config = url.parse().expect("parse PostgreSQL test URL");
    assert!(
        matches!(config.get_hosts(), [Host::Tcp(host)] if host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()))
            && config.get_hostaddrs().is_empty(),
        "PostgreSQL tests require a single numeric loopback host"
    );
    assert!(
        config.get_dbname().is_some(),
        "PostgreSQL test URL must name an administrative database"
    );
    config.connect_timeout(Duration::from_secs(5));
    config
}
