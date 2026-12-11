use std::{env, io};

use tracing::{Subscriber, level_filters::LevelFilter};
use tracing_subscriber::{filter::filter_fn, fmt::MakeWriter, prelude::*};

pub(crate) fn init() -> Result<(), &'static str> {
    subscriber(configured_level()?, io::stdout)
        .try_init()
        .map_err(|_| "cannot initialize backend logging")
}

fn configured_level() -> Result<LevelFilter, &'static str> {
    for (name, invalid) in [
        (
            "SITUATE_BACKEND_LOG_LEVEL",
            "invalid SITUATE_BACKEND_LOG_LEVEL",
        ),
        ("SITUATE_SYNC_LOG_LEVEL", "invalid SITUATE_SYNC_LOG_LEVEL"),
    ] {
        match env::var(name) {
            Ok(level) => return level.parse().map_err(|_| invalid),
            Err(env::VarError::NotPresent) => (),
            Err(env::VarError::NotUnicode(_)) => return Err(invalid),
        }
    }
    Ok(LevelFilter::INFO)
}

pub(super) fn subscriber<W>(level: LevelFilter, writer: W) -> impl Subscriber + Send + Sync
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    tracing_subscriber::registry().with(
        tracing_subscriber::fmt::layer()
            .json()
            .flatten_event(true)
            .with_span_list(false)
            .with_writer(writer)
            // Keep request context at WARN, but never turn on dependency diagnostics.
            .with_filter(filter_fn(move |meta| {
                level != LevelFilter::OFF
                    && meta.module_path().is_some_and(|path| {
                        path == "situate_backend" || path.starts_with("situate_backend::")
                    })
                    && (meta.is_span() || *meta.level() <= level)
            })),
    )
}
