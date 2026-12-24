use std::{fs::File, io, time::Instant};

/// Starts the current executable with only the pack input and result pipes.
/// The result is provisional until the isolated child exits successfully.
pub trait PackWorkerHost {
    const MODE: &'static str;

    fn is_isolated() -> bool;

    fn run<T>(
        deadline: Instant,
        send: impl FnOnce(File) -> io::Result<()> + Send,
        receive: impl FnOnce(File) -> io::Result<T>,
    ) -> io::Result<T>;
}
