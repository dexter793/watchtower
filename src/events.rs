//! What happened and when: drops, recoveries, motion, recordings.
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::io::Write;
use std::sync::Mutex;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Online,
    Offline,
    Motion,
    Recording,
    Saved,
    Problem,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Event {
    pub at: DateTime<Local>,
    pub cam: u64,
    pub camera: String,
    pub kind: Kind,
    pub text: String,
}

const KEEP: usize = 2000;

pub struct Log {
    items: Mutex<VecDeque<Event>>,
}

impl Log {
    pub fn open() -> Self {
        let path = crate::config::data_dir().join("activity.jsonl");
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let mut v: VecDeque<Event> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
        if v.len() > KEEP {
            v.drain(..v.len() - KEEP);
            let lines: String = v.iter().filter_map(|e| serde_json::to_string(e).ok()).map(|s| s + "\n").collect();
            let _ = std::fs::write(&path, lines);
        }
        Self { items: Mutex::new(v) }
    }

    pub fn add(&self, cam: u64, camera: &str, kind: Kind, text: impl Into<String>) {
        let e = Event { at: Local::now(), cam, camera: camera.into(), kind, text: text.into() };
        let mut items = self.items.lock().unwrap();
        let dir = crate::config::data_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let (Ok(mut f), Ok(s)) =
            (std::fs::OpenOptions::new().create(true).append(true).open(dir.join("activity.jsonl")), serde_json::to_string(&e))
        {
            let _ = writeln!(f, "{s}");
        }
        items.push_back(e);
        if items.len() > KEEP {
            items.pop_front();
        }
    }

    /// Newest first.
    pub fn recent(&self, max: usize, keep: impl Fn(&Event) -> bool) -> Vec<Event> {
        self.items.lock().unwrap().iter().rev().filter(|e| keep(e)).take(max).cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.items.lock().unwrap().len()
    }
}
