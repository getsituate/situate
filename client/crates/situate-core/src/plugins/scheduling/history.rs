use super::store::{self, Progress, Run};
use serde::Serialize;
use std::{collections::BTreeMap, path::Path};
use uuid::Uuid;

const PAGE_SIZE: u64 = 20;

pub type Positions = BTreeMap<Uuid, u64>;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub device: Uuid,
    pub position: u64,
    #[serde(flatten)]
    pub run: Run,
}

#[derive(Debug)]
pub struct Page {
    pub runs: Vec<Entry>,
    pub older: Positions,
}

pub fn page(
    root: &Path,
    plugin: &str,
    schedule: &str,
    progress: &BTreeMap<Uuid, Progress>,
    before: Option<&Positions>,
) -> Result<Page, String> {
    let mut tails = Vec::new();
    for (&device, state) in progress {
        let end = match before {
            Some(positions) => positions.get(&device).copied().unwrap_or(0),
            None => state.run_count()?,
        };
        if end != 0 {
            let runs = store::run_tail(
                root,
                plugin,
                schedule,
                device,
                state,
                end.saturating_sub(PAGE_SIZE)..end,
            )?;
            tails.push((device, end, runs));
        }
    }
    let mut runs = Vec::new();
    // Consume each device in recording order so a clock change cannot jump over its unreturned entries.
    while (runs.len() as u64) < PAGE_SIZE {
        let Some((device, end, pending)) = tails
            .iter_mut()
            .filter(|(_, _, pending)| !pending.is_empty())
            .max_by_key(|(device, _, pending)| (pending.last().map(|run| run.due), *device))
        else {
            break;
        };
        let run = pending.pop().expect("nonempty device tail");
        *end -= 1;
        runs.push(Entry {
            device: *device,
            position: *end,
            run,
        });
    }
    let older = tails
        .into_iter()
        .filter(|(_, end, _)| *end != 0)
        .map(|(device, end, _)| (device, end))
        .collect();
    Ok(Page { runs, older })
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
        let progress = BTreeMap::from([(a, first), (b, second)]);
        let latest = page(root.path(), "sample", "daily", &progress, None).unwrap();
        assert_eq!(latest.runs.len(), 20);
        assert_eq!((latest.runs[0].device, latest.runs[1].device), (b, a));
        assert_eq!(
            latest
                .runs
                .iter()
                .map(|entry| entry.run.due)
                .collect::<Vec<_>>(),
            [vec![28], (10..=28).rev().collect()].concat()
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
            (1..10).rev().collect::<Vec<_>>()
        );
        assert!(older.older.is_empty());
    }

    #[test]
    fn continues_through_an_archive_created_after_the_first_page() {
        let root = tempfile::tempdir().unwrap();
        let plugin = "sample";
        let schedule = "daily";
        let device = Uuid::new_v4();
        let folder = root.path().join(".situate/plugins").join(plugin);
        std::fs::create_dir_all(&folder).unwrap();
        store::save_schedules(root.path(), plugin, &BTreeMap::new()).unwrap();
        let mut state = Progress::default();
        for due in 1..=512 {
            state.advance(Uuid::nil(), run(due));
        }
        store::save_progress(root.path(), plugin, schedule, device, &state).unwrap();
        let mut progress = BTreeMap::from([(
            device,
            store::progress(root.path(), plugin, schedule, device).unwrap(),
        )]);
        let mut batch = page(root.path(), plugin, schedule, &progress, None).unwrap();
        let mut seen = Vec::new();

        state.advance(Uuid::nil(), run(513));
        store::save_progress(root.path(), plugin, schedule, device, &state).unwrap();
        progress.insert(
            device,
            store::progress(root.path(), plugin, schedule, device).unwrap(),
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
                Some(&BTreeMap::from([(device, 256)]))
            )
            .is_err()
        );
        assert_eq!(std::fs::read_to_string(&archive).unwrap(), "unreadable");
    }
}
