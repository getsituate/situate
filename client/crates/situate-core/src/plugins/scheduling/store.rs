use super::{Definition, Rule};
use crate::plugins::{device_activation, folder};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    path::Path,
};
use uuid::Uuid;

pub(crate) mod portable;

pub(crate) const DEVICES_DIR: &str = "schedule-devices";
const ERROR: &str = "native.scheduling.storageUnavailable";
pub(crate) const ORIGINS_DIR: &str = "schedule-origins";
pub(crate) const LIMIT: u64 = 8 * 1024 * 1024;
const RUNS_PER_ARCHIVE: usize = 256;
type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: Uuid,
    pub name: String,
    #[serde(flatten, default)]
    pub fields: BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    pub definition: Definition,
    pub rule: Rule,
    pub paused: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub withdrawn: bool,
    pub selected: BTreeMap<Uuid, i64>,
    pub epoch: Uuid,
}

impl Schedule {
    pub fn set_devices(&mut self, ids: &[Uuid], now: i64) {
        self.selected.retain(|id, _| ids.contains(id));
        for id in ids {
            self.selected.entry(*id).or_insert(now);
        }
    }
    pub fn set_paused(&mut self, paused: bool, now: i64) {
        if self.paused && !paused {
            self.selected.values_mut().for_each(|since| *since = now);
        }
        self.paused = paused;
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Running,
    Completed,
    Failed,
    Skipped,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub due: i64,
    pub status: Status,
    pub conversation: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub epoch: Option<Uuid>,
    pub cursor: Option<i64>,
    pub runs: Vec<Run>,
    #[serde(default)]
    archives: u64,
}

impl Progress {
    fn archived_runs(&self) -> Result<u64> {
        self.archives
            .checked_mul(RUNS_PER_ARCHIVE as u64)
            .ok_or_else(|| ERROR.into())
    }

    pub(super) fn run_count(&self) -> Result<u64> {
        self.archived_runs()?
            .checked_add(self.runs.len() as u64)
            .ok_or_else(|| ERROR.into())
    }

    pub fn advance(&mut self, epoch: Uuid, run: Run) {
        self.epoch = Some(epoch);
        self.cursor = Some(run.due);
        self.runs.push(run);
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Document<T> {
    version: u32,
    data: T,
}

fn root(path: &Path) -> Result<Dir> {
    let parent = Dir::open_ambient_dir(path.parent().ok_or(ERROR)?, ambient_authority())
        .map_err(|_| ERROR)?;
    parent
        .open_dir_nofollow(path.file_name().ok_or(ERROR)?)
        .map_err(|_| ERROR.into())
}
fn marker(path: &Path) -> Result<Dir> {
    root(path)?
        .open_dir_nofollow(".situate")
        .map_err(|_| ERROR.into())
}
fn sub(dir: &Dir, name: &str, create: bool) -> Result<Option<Dir>> {
    if create {
        match dir.create_dir(name) {
            Ok(()) => crate::durable_storage::sync_directory(dir).map_err(|_| ERROR)?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(_) => return Err(ERROR.into()),
        }
    }
    match dir.open_dir_nofollow(name) {
        Ok(next) => Ok(Some(next)),
        Err(error) if !create && error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(ERROR.into()),
    }
}
fn read<T: DeserializeOwned>(dir: &Dir, name: &str) -> Result<Option<T>> {
    let mut opts = OpenOptions::new();
    opts.read(true).follow(FollowSymlinks::No);
    situate_host::fs::nonblocking_file_options(&mut opts);
    let input = match dir.open_with(name, &opts) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(ERROR.into()),
    };
    let meta = input.metadata().map_err(|_| ERROR)?;
    if !meta.is_file() || meta.len() > LIMIT {
        return Err(ERROR.into());
    }
    let mut data = Vec::new();
    input
        .take(LIMIT + 1)
        .read_to_end(&mut data)
        .map_err(|_| ERROR)?;
    if data.len() as u64 > LIMIT {
        return Err(ERROR.into());
    }
    let decoded: Document<T> = serde_json::from_slice(&data).map_err(|_| ERROR)?;
    if decoded.version != 1 {
        return Err(ERROR.into());
    }
    Ok(Some(decoded.data))
}
fn write<T: Serialize>(dir: &Dir, name: &str, data: T) -> Result<()> {
    let bytes = serde_json::to_vec(&Document { version: 1, data }).map_err(|_| ERROR)?;
    if bytes.len() as u64 > LIMIT {
        return Err(ERROR.into());
    }
    let temporary = format!(".{}.tmp", Uuid::new_v4());
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true).follow(FollowSymlinks::No);
    situate_host::fs::private_file_options(&mut opts);
    let result = (|| -> io::Result<()> {
        let mut file = dir.open_with(&temporary, &opts)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        dir.rename(&temporary, dir, name)?;
        crate::durable_storage::sync_directory(dir)
    })();
    if result.is_err() {
        let _ = dir.remove_file(temporary);
    }
    result.map_err(|_| ERROR.into())
}

fn device_root(path: &Path) -> Result<Dir> {
    match device_activation::local_root(path)? {
        Some(dir) => Ok(dir),
        #[cfg(test)]
        None => marker(path),
        #[cfg(not(test))]
        None => Err(ERROR.into()),
    }
}

pub fn register_device(path: &Path, device: &Device) -> Result<()> {
    let dir = sub(&device_root(path)?, DEVICES_DIR, true)?.ok_or(ERROR)?;
    let name = format!("{}.json", device.id);
    let mut device = device.clone();
    if let Some(existing) = read::<Device>(&dir, &name)? {
        if existing.id != device.id {
            return Err(ERROR.into());
        }
        if existing.name == device.name {
            return Ok(());
        }
        device.fields = existing.fields;
    }
    write(&dir, &name, device)
}

fn registered_devices(root: &Dir) -> Result<Vec<Device>> {
    let Some(dir) = sub(root, DEVICES_DIR, false)? else {
        return Ok(vec![]);
    };
    let mut result = vec![];
    for entry in dir.entries().map_err(|_| ERROR)? {
        let name = entry.map_err(|_| ERROR)?.file_name();
        let Some(id) = name
            .to_str()
            .and_then(|name| name.strip_suffix(".json"))
            .and_then(|id| Uuid::parse_str(id).ok())
        else {
            continue;
        };
        let device = read::<Device>(&dir, name.to_str().ok_or(ERROR)?)?.ok_or(ERROR)?;
        if device.id != id {
            return Err(ERROR.into());
        }
        result.push(device);
    }
    Ok(result)
}

pub fn devices(path: &Path) -> Result<Vec<Device>> {
    let local = device_activation::local_root(path)?;
    let mut result = match &local {
        Some(dir) => registered_devices(dir)?,
        None => registered_devices(&marker(path)?)?,
    };
    if local.is_some() {
        // Activity enumerates streams by device, including devices no longer selected.
        let mut ids = std::collections::BTreeSet::new();
        for (_, runtime) in folder::records(path)? {
            for schedule in read::<Schedules>(&runtime, "schedules.json")?
                .unwrap_or_default()
                .into_values()
            {
                ids.extend(schedule.selected.into_keys());
            }
            for trigger in [Trigger::Scheduled, Trigger::Manual] {
                let Some(dir) = sub(&runtime, trigger.directory(), false)? else {
                    continue;
                };
                for entry in dir.entries().map_err(|_| ERROR)? {
                    let name = entry.map_err(|_| ERROR)?.file_name();
                    if let Some(id) = name.to_str().and_then(portable::progress_device) {
                        ids.insert(id);
                    }
                }
            }
        }
        for known in &result {
            ids.remove(&known.id);
        }
        result.extend(ids.into_iter().map(|id| Device {
            id,
            name: id.to_string(),
            fields: BTreeMap::new(),
        }));
    }
    result.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
    Ok(result)
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivationOrigin {
    pub device: Uuid,
    pub time_zone: Option<String>,
}

fn origin_name(revision: &str) -> Result<String> {
    if !super::super::sources::valid_revision(revision) {
        return Err(ERROR.into());
    }
    Ok(format!("{revision}.json"))
}

fn origin_root(path: &Path, plugin: &str, create: bool) -> Result<Option<Dir>> {
    let Some(local) = device_activation::local_root(path)? else {
        #[cfg(test)]
        return plugin_dir(path, plugin, create);
        #[cfg(not(test))]
        return Err(ERROR.into());
    };
    let Some(incarnation) = folder::existing_incarnation(path, plugin)? else {
        return Ok(None);
    };
    device_activation::owner(&local, plugin, &incarnation, create)
}

pub fn activation_origin(
    path: &Path,
    plugin: &str,
    revision: &str,
) -> Result<Option<ActivationOrigin>> {
    let name = origin_name(revision)?;
    let Some(runtime) = origin_root(path, plugin, false)? else {
        return Ok(None);
    };
    match sub(&runtime, ORIGINS_DIR, false)? {
        Some(dir) => read(&dir, &name),
        None => Ok(None),
    }
}

pub fn remember_activation(
    path: &Path,
    plugin: &str,
    revision: &str,
    origin: &ActivationOrigin,
) -> Result<()> {
    let name = origin_name(revision)?;
    let runtime = origin_root(path, plugin, true)?.ok_or(ERROR)?;
    let dir = sub(&runtime, ORIGINS_DIR, true)?.ok_or(ERROR)?;
    if read::<ActivationOrigin>(&dir, &name)?.is_none() {
        write(&dir, &name, origin)?;
    }
    Ok(())
}

pub type Schedules = BTreeMap<String, Schedule>;
fn plugin_dir(path: &Path, plugin: &str, create: bool) -> Result<Option<Dir>> {
    if !super::super::valid_id(plugin) {
        return Err(ERROR.into());
    }
    let Some(plugins) = sub(&marker(path)?, "plugins", false)? else {
        return Ok(None);
    };
    let Some(plugin) = sub(&plugins, plugin, false)? else {
        return Ok(None);
    };
    sub(&plugin, ".runtime", create)
}
pub fn schedules(path: &Path, plugin: &str) -> Result<Schedules> {
    match plugin_dir(path, plugin, false)? {
        Some(dir) => Ok(read(&dir, "schedules.json")?.unwrap_or_default()),
        None => Ok(BTreeMap::new()),
    }
}
pub fn save_schedules(path: &Path, plugin: &str, data: &Schedules) -> Result<()> {
    let dir = plugin_dir(path, plugin, true)?.ok_or(ERROR)?;
    write(&dir, "schedules.json", data)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Trigger {
    Scheduled,
    Manual,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Stream {
    pub device: Uuid,
    pub trigger: Trigger,
}

impl Stream {
    pub fn scheduled(device: Uuid) -> Self {
        Self {
            device,
            trigger: Trigger::Scheduled,
        }
    }

    pub fn manual(device: Uuid) -> Self {
        Self {
            device,
            trigger: Trigger::Manual,
        }
    }
}

impl Trigger {
    fn directory(self) -> &'static str {
        match self {
            Trigger::Scheduled => "schedule-runs",
            // Older clients rewrite scheduled progress without preserving new fields.
            Trigger::Manual => "schedule-manual-runs",
        }
    }
}

fn progress_name(schedule: &str, device: Uuid) -> Result<String> {
    if !super::super::valid_id(schedule) {
        return Err(ERROR.into());
    }
    Ok(format!("{schedule}-{device}.json"))
}
pub fn progress(path: &Path, plugin: &str, schedule: &str, stream: Stream) -> Result<Progress> {
    let name = progress_name(schedule, stream.device)?;
    let Some(dir) = plugin_dir(path, plugin, false)? else {
        return Ok(Progress::default());
    };
    let Some(dir) = sub(&dir, stream.trigger.directory(), false)? else {
        return Ok(Progress::default());
    };
    Ok(read(&dir, &name)?.unwrap_or_default())
}
pub(super) fn run_tail(
    path: &Path,
    plugin: &str,
    schedule: &str,
    stream: Stream,
    progress: &Progress,
    range: std::ops::Range<u64>,
) -> Result<Vec<Run>> {
    let std::ops::Range { mut start, end } = range;
    if start > end || end > progress.run_count()? {
        return Err(ERROR.into());
    }
    let recent_start = progress.archived_runs()?;
    let archived_end = end.min(recent_start);
    let mut runs = Vec::new();
    if start < archived_end {
        let name = progress_name(schedule, stream.device)?;
        let runtime = plugin_dir(path, plugin, false)?.ok_or(ERROR)?;
        let dir = sub(&runtime, stream.trigger.directory(), false)?.ok_or(ERROR)?;
        let history = sub(&dir, "archive", false)?.ok_or(ERROR)?;
        let size = RUNS_PER_ARCHIVE as u64;
        while start < archived_end {
            let index = start / size;
            let segment = read::<Vec<Run>>(&history, &format!("{name}.{index}.json"))?
                .filter(|segment| segment.len() == RUNS_PER_ARCHIVE)
                .ok_or(ERROR)?;
            let segment_start = index * size;
            let next = archived_end.min(segment_start + size);
            runs.extend_from_slice(
                &segment[(start - segment_start) as usize..(next - segment_start) as usize],
            );
            start = next;
        }
    }
    if end > recent_start {
        runs.extend_from_slice(
            &progress.runs[(start - recent_start) as usize..(end - recent_start) as usize],
        );
    }
    Ok(runs)
}

pub fn save_progress(
    path: &Path,
    plugin: &str,
    schedule: &str,
    stream: Stream,
    state: &Progress,
) -> Result<()> {
    let name = progress_name(schedule, stream.device)?;
    let runtime = plugin_dir(path, plugin, false)?.ok_or(ERROR)?;
    let dir = sub(&runtime, stream.trigger.directory(), true)?.ok_or(ERROR)?;
    if state.runs.len() <= 2 * RUNS_PER_ARCHIVE {
        return write(&dir, &name, state);
    }
    let history = sub(&dir, "archive", true)?.ok_or(ERROR)?;
    let segment = format!("{name}.{}.json", state.archives);
    // If publication is interrupted, the old progress still contains this same segment.
    write(&history, &segment, &state.runs[..RUNS_PER_ARCHIVE])?;
    let recent = Progress {
        runs: state.runs[RUNS_PER_ARCHIVE..].to_vec(),
        archives: state.archives.checked_add(1).ok_or(ERROR)?,
        ..*state
    };
    write(&dir, &name, recent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activation_origin_remains_the_same_when_the_revision_reaches_another_device() {
        let root = tempfile::tempdir().unwrap();
        let copied = tempfile::tempdir().unwrap();
        let relative = Path::new(".situate/plugins/sample/.runtime/schedule-origins");
        std::fs::create_dir_all(root.path().join(".situate/plugins/sample")).unwrap();
        std::fs::create_dir_all(copied.path().join(relative)).unwrap();
        let revision = "a".repeat(40);
        let primary = ActivationOrigin {
            device: Uuid::from_u128(1),
            time_zone: Some("Europe/Berlin".into()),
        };
        let secondary = ActivationOrigin {
            device: Uuid::from_u128(2),
            time_zone: Some("America/New_York".into()),
        };
        assert!(
            activation_origin(copied.path(), "sample", &revision)
                .unwrap()
                .is_none()
        );
        remember_activation(root.path(), "sample", &revision, &primary).unwrap();
        let marker = relative.join(format!("{revision}.json"));
        std::fs::copy(root.path().join(&marker), copied.path().join(&marker)).unwrap();
        remember_activation(copied.path(), "sample", &revision, &secondary).unwrap();
        assert_eq!(
            activation_origin(copied.path(), "sample", &revision).unwrap(),
            Some(primary)
        );
        std::fs::write(copied.path().join(&marker), b"unreadable").unwrap();
        assert!(remember_activation(copied.path(), "sample", &revision, &secondary).is_err());
        assert_eq!(
            std::fs::read(copied.path().join(marker)).unwrap(),
            b"unreadable"
        );
    }

    #[test]
    fn archiving_preserves_the_cursor_and_old_results() {
        let root = tempfile::tempdir().unwrap();
        let plugin = "sample";
        std::fs::create_dir_all(root.path().join(".situate/plugins").join(plugin)).unwrap();
        save_schedules(root.path(), plugin, &Schedules::new()).unwrap();
        let device = Uuid::new_v4();
        let epoch = Uuid::new_v4();
        let mut state = Progress::default();
        for due in 1..=513 {
            state.advance(
                epoch,
                Run {
                    due,
                    status: Status::Completed,
                    conversation: None,
                },
            );
        }
        save_progress(
            root.path(),
            plugin,
            "daily",
            Stream::scheduled(device),
            &state,
        )
        .unwrap();
        let reopened = progress(root.path(), plugin, "daily", Stream::scheduled(device)).unwrap();
        assert_eq!(reopened.cursor, Some(513));
        assert_eq!(reopened.runs, state.runs[256..]);
        let dir = plugin_dir(root.path(), plugin, false).unwrap().unwrap();
        let all = sub(&dir, "schedule-runs", false).unwrap().unwrap();
        let archive = sub(&all, "archive", false).unwrap().unwrap();
        let archived = read::<Vec<Run>>(&archive, &format!("daily-{device}.json.0.json"))
            .unwrap()
            .unwrap();
        assert_eq!(archived, state.runs[..256]);
    }

    #[test]
    fn manual_history_reopens_after_a_published_format_writer_updates_the_schedule() {
        let root = tempfile::tempdir().unwrap();
        let plugin = "sample";
        let device = Uuid::from_u128(1);
        let scheduled = root
            .path()
            .join(".situate/plugins/sample/.runtime/schedule-runs");
        std::fs::create_dir_all(&scheduled).unwrap();
        let scheduled = scheduled.join(format!("daily-{device}.json"));
        const PUBLISHED: &str = r#"{"version":1,"data":{"epoch":"00000000-0000-0000-0000-000000000002","cursor":100,"runs":[{"due":100,"status":"completed","conversation":null}],"archives":0}}"#;
        std::fs::write(&scheduled, PUBLISHED).unwrap();
        let manual = Stream::manual(device);
        let mut history = Progress::default();
        history.runs.extend((1..=513).map(|due| Run {
            due,
            status: if due == 513 {
                Status::Running
            } else {
                Status::Completed
            },
            conversation: None,
        }));
        save_progress(root.path(), plugin, "daily", manual, &history).unwrap();
        assert_eq!(std::fs::read_to_string(&scheduled).unwrap(), PUBLISHED);

        let mut legacy: serde_json::Value = serde_json::from_str(PUBLISHED).unwrap();
        legacy["data"]["cursor"] = serde_json::json!(200);
        legacy["data"]["runs"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({"due":200,"status":"skipped","conversation":null}));
        std::fs::write(&scheduled, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let automated = progress(root.path(), plugin, "daily", Stream::scheduled(device)).unwrap();
        assert_eq!(automated.cursor, Some(200));
        assert_eq!(automated.runs.len(), 2);
        let reopened = progress(root.path(), plugin, "daily", manual).unwrap();
        assert_eq!(reopened.cursor, None);
        assert_eq!(reopened.epoch, None);
        assert_eq!(
            run_tail(root.path(), plugin, "daily", manual, &reopened, 0..513).unwrap(),
            history.runs
        );
    }

    #[test]
    fn devices_are_independent_repeatable_and_unreadable_data_is_preserved() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".situate")).unwrap();
        let local_a = tempfile::tempdir().unwrap();
        let local_b = tempfile::tempdir().unwrap();
        let identity = |profile: &tempfile::TempDir| {
            crate::diagnostics::load_or_create_device_id(&profile.path().join("scheduling"))
                .unwrap()
                .parse::<Uuid>()
                .unwrap()
        };
        let a = Device {
            id: identity(&local_a),
            name: "Studio".into(),
            fields: BTreeMap::from([("future".into(), serde_json::json!(true))]),
        };
        let b = Device {
            id: identity(&local_b),
            name: "Laptop".into(),
            fields: BTreeMap::new(),
        };
        assert_ne!(a.id, b.id);
        assert_eq!(identity(&local_a), a.id);
        assert_eq!(identity(&local_b), b.id);
        register_device(root.path(), &a).unwrap();
        let transferred = tempfile::tempdir().unwrap();
        let source = root.path().join(".situate/schedule-devices");
        let destination = transferred.path().join(".situate/schedule-devices");
        std::fs::create_dir_all(&destination).unwrap();
        let filename = format!("{}.json", a.id);
        std::fs::copy(source.join(&filename), destination.join(filename)).unwrap();
        register_device(transferred.path(), &b).unwrap();
        register_device(transferred.path(), &b).unwrap();
        assert_eq!(
            devices(transferred.path()).unwrap(),
            vec![b.clone(), a.clone()]
        );
        let mut renamed = a.clone();
        renamed.name = "Studio Mac".into();
        renamed.fields.clear();
        register_device(transferred.path(), &renamed).unwrap();
        renamed.fields = a.fields.clone();
        assert_eq!(
            devices(transferred.path()).unwrap(),
            vec![b.clone(), renamed]
        );
        assert_eq!(devices(root.path()).unwrap(), vec![a.clone()]);
        let second_file = format!("{}.json", b.id);
        std::fs::copy(destination.join(&second_file), source.join(second_file)).unwrap();
        assert_eq!(devices(root.path()).unwrap(), vec![b, a.clone()]);
        let device_file = root
            .path()
            .join(format!(".situate/schedule-devices/{}.json", a.id));
        std::fs::write(&device_file, "unreadable").unwrap();
        assert!(register_device(root.path(), &a).is_err());
        assert_eq!(std::fs::read_to_string(device_file).unwrap(), "unreadable");
    }
}
