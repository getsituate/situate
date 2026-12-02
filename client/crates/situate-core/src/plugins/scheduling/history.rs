use super::store::{self, Progress, Run, Stream, Trigger};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};
use uuid::Uuid;

const PAGE_SIZE: u64 = 20;

#[derive(Default, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Positions {
    #[serde(rename = "positions")]
    scheduled: BTreeMap<Uuid, u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    manual_positions: BTreeMap<Uuid, u64>,
}

impl Positions {
    pub fn is_empty(&self) -> bool {
        self.scheduled.is_empty() && self.manual_positions.is_empty()
    }

    pub fn streams(&self) -> impl Iterator<Item = Stream> {
        self.scheduled
            .keys()
            .copied()
            .map(Stream::scheduled)
            .chain(self.manual_positions.keys().copied().map(Stream::manual))
    }

    fn get(&self, stream: Stream) -> u64 {
        match stream.trigger {
            Trigger::Scheduled => &self.scheduled,
            Trigger::Manual => &self.manual_positions,
        }
        .get(&stream.device)
        .copied()
        .unwrap_or(0)
    }

    fn insert(&mut self, stream: Stream, end: u64) {
        match stream.trigger {
            Trigger::Scheduled => &mut self.scheduled,
            Trigger::Manual => &mut self.manual_positions,
        }
        .insert(stream.device, end);
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub device: Uuid,
    pub position: u64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub manual: bool,
    #[serde(flatten)]
    pub run: Run,
}

#[derive(Debug)]
pub struct Page {
    pub runs: Vec<Entry>,
    pub latest: Vec<Entry>,
    pub older: Positions,
}

fn entry(stream: Stream, position: u64, run: Run) -> Entry {
    Entry {
        device: stream.device,
        position,
        manual: stream.trigger == Trigger::Manual,
        run,
    }
}

pub fn page(
    root: &Path,
    plugin: &str,
    schedule: &str,
    progress: &BTreeMap<Stream, Progress>,
    before: Option<&Positions>,
) -> Result<Page, String> {
    let mut tails = Vec::new();
    for (&stream, state) in progress {
        let end = match before {
            Some(positions) => positions.get(stream),
            None => state.run_count()?,
        };
        if end != 0 {
            let runs = store::run_tail(
                root,
                plugin,
                schedule,
                stream,
                state,
                end.saturating_sub(PAGE_SIZE)..end,
            )?;
            tails.push((stream, end, runs));
        }
    }
    let latest = if before.is_none() {
        [Trigger::Scheduled, Trigger::Manual]
            .into_iter()
            .filter_map(|trigger| {
                tails
                    .iter()
                    .filter(|(stream, _, _)| stream.trigger == trigger)
                    .filter_map(|(stream, end, runs)| Some((*stream, *end, runs.last()?)))
                    .max_by_key(|(stream, _, run)| (run.due, *stream))
                    .map(|(stream, end, run)| entry(stream, end - 1, run.clone()))
            })
            .collect()
    } else {
        Vec::new()
    };
    let mut runs = Vec::new();
    // Consume each stream in recording order so a clock change cannot jump over its unreturned entries.
    while (runs.len() as u64) < PAGE_SIZE {
        let Some((stream, end, pending)) = tails
            .iter_mut()
            .filter(|(_, _, pending)| !pending.is_empty())
            .max_by_key(|(stream, _, pending)| (pending.last().map(|run| run.due), *stream))
        else {
            break;
        };
        let run = pending.pop().expect("nonempty device tail");
        *end -= 1;
        runs.push(entry(*stream, *end, run));
    }
    let mut older = Positions::default();
    for (stream, end, _) in tails {
        if end != 0 {
            older.insert(stream, end);
        }
    }
    Ok(Page {
        runs,
        latest,
        older,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::Status;

    fn run(due: i64) -> Run {
        Run {
            due,
            status: Status::Completed,
            conversation: None,
        }
    }

    #[test]
    fn one_page_merges_devices_and_keeps_duplicate_due_times() {
        let root = tempfile::tempdir().unwrap();
        let a = Uuid::from_u128(1);
        let b = Uuid::from_u128(2);
        let mut first = Progress::default();
        let mut second = Progress::default();
        for due in 1..=14 {
            first.advance(Uuid::nil(), run(due * 2));
            second.advance(Uuid::nil(), run(due * 2 - 1));
        }
        second.advance(Uuid::nil(), run(28));
        let mut manual = Progress::default();
        manual.runs.extend([run(5), run(28), run(29)]);
        let progress = BTreeMap::from([
            (Stream::scheduled(a), first),
            (Stream::scheduled(b), second),
            (Stream::manual(b), manual),
        ]);
        let latest = page(root.path(), "sample", "daily", &progress, None).unwrap();
        assert_eq!(latest.runs.len(), 20);
        assert_eq!(
            (
                latest.runs[1].device,
                latest.runs[2].device,
                latest.runs[3].device
            ),
            (b, b, a)
        );
        assert!(latest.runs[1].manual);
        assert!(!latest.runs[2].manual);
        assert_eq!(latest.older.get(Stream::manual(b)), 1);
        assert_eq!(
            latest
                .runs
                .iter()
                .map(|entry| entry.run.due)
                .collect::<Vec<_>>(),
            [vec![29, 28, 28], (12..=28).rev().collect()].concat()
        );
        let older = page(
            root.path(),
            "sample",
            "daily",
            &progress,
            Some(&latest.older),
        )
        .unwrap();
        assert_eq!(
            older
                .runs
                .iter()
                .map(|entry| entry.run.due)
                .collect::<Vec<_>>(),
            [
                (5..12).rev().collect::<Vec<_>>(),
                vec![5],
                (1..5).rev().collect()
            ]
            .concat()
        );
        assert!(older.older.is_empty());
    }

    #[test]
    fn latest_outcome_for_each_trigger_is_available_even_outside_the_first_page() {
        let root = tempfile::tempdir().unwrap();
        let device = Uuid::nil();
        let mut scheduled = Progress::default();
        scheduled.runs.extend((2..=22).map(run));
        let mut manual = Progress::default();
        manual.runs.push(Run {
            status: Status::Unknown,
            ..run(1)
        });
        let streams = BTreeMap::from([
            (Stream::scheduled(device), scheduled),
            (Stream::manual(device), manual),
        ]);
        let first = page(root.path(), "sample", "daily", &streams, None).unwrap();
        assert_eq!(first.runs.len(), 20);
        assert!(first.runs.iter().all(|entry| !entry.manual));
        assert_eq!(first.latest[0].run.due, 22);
        assert!(first.latest[1].manual);
        assert_eq!(first.latest[1].run.status, Status::Unknown);
        let older = page(root.path(), "sample", "daily", &streams, Some(&first.older)).unwrap();
        assert!(older.latest.is_empty());
        assert!(older.runs[1].manual);
    }

    #[test]
    fn continues_through_an_archive_created_after_the_first_page() {
        let root = tempfile::tempdir().unwrap();
        let plugin = "sample";
        let schedule = "daily";
        let device = Uuid::new_v4();
        let stream = Stream::scheduled(device);
        let folder = root.path().join(".situate/plugins").join(plugin);
        std::fs::create_dir_all(&folder).unwrap();
        store::save_schedules(root.path(), plugin, &BTreeMap::new()).unwrap();
        let mut state = Progress::default();
        for due in 1..=512 {
            state.advance(Uuid::nil(), run(due));
        }
        store::save_progress(root.path(), plugin, schedule, stream, &state).unwrap();
        let mut progress = BTreeMap::from([(
            stream,
            store::progress(root.path(), plugin, schedule, stream).unwrap(),
        )]);
        let mut batch = page(root.path(), plugin, schedule, &progress, None).unwrap();
        let mut seen = Vec::new();

        state.advance(Uuid::nil(), run(513));
        store::save_progress(root.path(), plugin, schedule, stream, &state).unwrap();
        progress.insert(
            stream,
            store::progress(root.path(), plugin, schedule, stream).unwrap(),
        );
        let archive = folder.join(format!(
            ".runtime/schedule-runs/archive/daily-{device}.json.0.json"
        ));
        let original = std::fs::read(&archive).unwrap();
        loop {
            assert!(batch.runs.len() <= 20);
            seen.extend(batch.runs.into_iter().map(|entry| entry.run.due));
            if batch.older.is_empty() {
                break;
            }
            batch = page(root.path(), plugin, schedule, &progress, Some(&batch.older)).unwrap();
        }
        assert_eq!(seen, (1..=512).rev().collect::<Vec<_>>());
        assert_eq!(std::fs::read(&archive).unwrap(), original);

        std::fs::write(&archive, "unreadable").unwrap();
        assert!(page(root.path(), plugin, schedule, &progress, None).is_ok());
        assert!(
            page(
                root.path(),
                plugin,
                schedule,
                &progress,
                Some(&Positions {
                    scheduled: BTreeMap::from([(device, 256)]),
                    ..Positions::default()
                })
            )
            .is_err()
        );
        assert_eq!(std::fs::read_to_string(&archive).unwrap(), "unreadable");
    }
}
