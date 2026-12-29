use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context as _, Result};
use futures::StreamExt as _;
use serde::Deserialize;
use tokio::{
    sync::mpsc,
    task::JoinSet,
    time::{Instant, sleep, sleep_until, timeout},
};

use crate::{Activity, Connection, LogEntry, Snapshot, Traffic, pipe::Pipe};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connections {
    connections: Option<Vec<Connection>>,
}

#[derive(Deserialize)]
struct Memory {
    inuse: u64,
}

enum Sample {
    Traffic(Traffic),
    Summary(usize),
    Connections(Connections),
    Memory(Memory),
    Log(LogEntry),
    Interrupted(&'static str, String),
    Resumed(&'static str),
}

pub(crate) struct Feeds {
    tasks: JoinSet<()>,
    events: mpsc::Receiver<Sample>,
    failed: BTreeMap<&'static str, String>,
    next_batch: Option<Instant>,
    last_connections: Option<Instant>,
}

impl Feeds {
    pub(crate) fn new(pipe: Option<&Pipe>, activity: Activity) -> Self {
        let (tx, events) = mpsc::channel(128);
        let mut tasks = JoinSet::new();
        if let Some(pipe) = pipe {
            let paths: &[&str] = match activity {
                Activity::Sidebar => &["/traffic", "/memory"],
                Activity::Dashboard | Activity::Connections => &["/traffic", "/memory", "/connections?interval=500"],
                Activity::Logs => &["/traffic", "/memory", "/logs?level=debug"],
                Activity::Hidden => &[],
            };
            for path in paths {
                tasks.spawn(stream(pipe.clone(), path, tx.clone(), activity));
            }
        }
        Self {
            tasks,
            events,
            failed: BTreeMap::new(),
            next_batch: None,
            last_connections: None,
        }
    }

    pub(crate) async fn collect(&mut self, state: &mut Snapshot) {
        if self.tasks.is_empty() {
            return std::future::pending().await;
        }
        if let Some(next) = self.next_batch {
            sleep_until(next).await;
        }
        let Some(first) = self.events.recv().await else {
            return std::future::pending().await;
        };
        self.apply(first, state);
        for _ in 0..127 {
            let Ok(sample) = self.events.try_recv() else { break };
            self.apply(sample, state);
        }
    }

    fn apply(&mut self, sample: Sample, state: &mut Snapshot) {
        match sample {
            Sample::Traffic(rates) => {
                state.upload = rates.up_total;
                state.download = rates.down_total;
                let history = Arc::make_mut(&mut state.traffic);
                history.push_back(rates);
                while history.len() > Traffic::HISTORY_SECONDS + 1
                    || history
                        .front()
                        .is_some_and(|first| rates.time.saturating_sub(first.time) > Traffic::HISTORY_SECONDS as u64)
                {
                    history.pop_front();
                }
            }
            Sample::Memory(data) => state.memory = data.inuse,
            Sample::Summary(count) => state.connection_count = count,
            Sample::Connections(data) => {
                let now = Instant::now();
                let elapsed = self
                    .last_connections
                    .replace(now)
                    .map(|previous| now.duration_since(previous));
                update_connections(data, state, elapsed);
            }
            Sample::Log(entry) => {
                self.next_batch = Some(Instant::now() + Duration::from_millis(50));
                state.logs.push_back(Arc::new(entry));
                if state.logs.len() > 1000 {
                    state.logs.pop_front();
                }
            }
            Sample::Interrupted(path, reason) => {
                self.failed.insert(path, format!("{path} {reason}"));
                state.stream_error = self.failed.get(path).cloned();
            }
            Sample::Resumed(path) => {
                self.failed.remove(path);
                state.stream_error = self.failed.values().next().cloned();
            }
        }
    }
}

fn update_connections(data: Connections, state: &mut Snapshot, elapsed: Option<Duration>) {
    let mut previous: HashMap<_, _> = state.connections.iter().map(|item| (item.id.as_str(), item)).collect();
    let connections = data
        .connections
        .unwrap_or_default()
        .into_iter()
        .map(|mut item| {
            if let Some(old) = previous.remove(item.id.as_str())
                && let Some(interval) = elapsed.filter(|t| !t.is_zero())
            {
                let rate = |amount: u64| (amount as f64 / interval.as_secs_f64()) as u64;
                item.upload_speed = rate(item.upload.saturating_sub(old.upload));
                item.download_speed = rate(item.download.saturating_sub(old.download));
            }
            Arc::new(item)
        })
        .collect::<Vec<_>>();
    state.connection_count = connections.len();
    for item in state
        .connections
        .iter()
        .filter(|item| previous.contains_key(item.id.as_str()))
    {
        state.closed.push_front(Arc::clone(item));
    }
    state.closed.truncate(500);
    state.connections = Arc::new(connections);
}

async fn stream(pipe: Pipe, path: &'static str, sender: mpsc::Sender<Sample>, activity: Activity) {
    let mut backoff = 1;
    while !sender.is_closed() {
        if let Err(error) = read_stream(&pipe, path, &sender, &mut backoff, activity).await {
            if sender.send(Sample::Interrupted(path, error.to_string())).await.is_err() {
                return;
            }
            sleep(Duration::from_secs(backoff)).await;
            backoff = (backoff * 2).min(10);
        }
    }
}

async fn read_stream(
    pipe: &Pipe,
    path: &'static str,
    sender: &mpsc::Sender<Sample>,
    backoff: &mut u64,
    activity: Activity,
) -> Result<()> {
    let mut socket = pipe.subscribe(path).await?;
    let mut resumed = false;
    loop {
        let bytes = if path.starts_with("/logs") {
            socket.next().await
        } else {
            timeout(Duration::from_secs(8), socket.next()).await?
        }
        .context("Stream closed")??;
        let sample = match path {
            "/traffic" => Sample::Traffic(serde_json::from_slice(&bytes)?),
            "/memory" => Sample::Memory(serde_json::from_slice(&bytes)?),
            "/connections?interval=500" if activity == Activity::Dashboard => {
                #[derive(Deserialize)]
                struct Summary {
                    connections: Option<Vec<serde::de::IgnoredAny>>,
                }
                let data: Summary = serde_json::from_slice(&bytes)?;
                Sample::Summary(data.connections.map_or(0, |items| items.len()))
            }
            "/connections?interval=500" => Sample::Connections(serde_json::from_slice(&bytes)?),
            _ => Sample::Log(serde_json::from_slice(&bytes)?),
        };
        if !resumed {
            *backoff = 1;
            sender.send(Sample::Resumed(path)).await?;
            resumed = true;
        }
        sender.send(sample).await?;
    }
}

#[cfg(test)]
mod tests {
    use super::{Activity, Connections, Duration, Feeds, Sample, Snapshot, Traffic, update_connections};

    #[test]
    fn traffic_history_tracks_sample_time_and_drops_stale_entries() {
        let from_core = serde_json::from_str::<Traffic>(r#"{"up":16,"down":32}"#).unwrap();
        assert!(from_core.time > 0);
        let mut feeds = Feeds::new(None, Activity::Dashboard);
        let mut state = Snapshot::default();
        for time in [1, 2, 601, 602] {
            feeds.apply(Sample::Traffic(Traffic { time, ..from_core }), &mut state);
        }
        assert_eq!(state.traffic.front().unwrap().time, 2);
        assert_eq!(state.traffic.len(), 3);
        let snapshot = state.clone();
        feeds.apply(
            Sample::Traffic(Traffic {
                time: 1500,
                ..from_core
            }),
            &mut state,
        );
        assert_eq!(state.traffic.len(), 1);
        assert_eq!(snapshot.traffic.back().unwrap().time, 602);
    }

    #[test]
    fn connection_speed_tracks_ids_and_ignores_counter_resets() {
        let snapshot = |id: &str, upload: u64, download: u64| {
            serde_json::from_value::<Connections>(serde_json::json!({
                "connections": [{
                    "id": id, "metadata": {"sourceIP": "127.0.0.1", "type": "Mixed"},
                    "upload": upload, "download": download, "rule": "Match", "chains": [], "start": ""
                }],
                "uploadTotal": upload, "downloadTotal": download, "memory": 64
            }))
            .unwrap()
        };
        let mut state = Snapshot::default();
        let elapsed = Some(Duration::from_millis(500));
        update_connections(snapshot("a", 128, 100), &mut state, None);
        assert_eq!(state.connections[0].upload_speed, 0);
        update_connections(snapshot("a", 96, 150), &mut state, elapsed);
        let item = &state.connections[0];
        assert_eq!((item.upload_speed, item.download_speed), (0, 100));
        assert_eq!(item.metadata.source_ip, "127.0.0.1");
        update_connections(snapshot("b", 100, 200), &mut state, elapsed);
        assert_eq!(state.closed[0].id, "a");
        assert_eq!(state.connections[0].download_speed, 0);
    }
}
