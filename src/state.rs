use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Debug, Default)]
pub struct RunningGameTracker {
    current_log_path: Option<PathBuf>,
    offset: u64,
    running: HashSet<String>,
    tracked_pids: HashMap<String, HashSet<u32>>,
}

impl RunningGameTracker {
    pub fn refresh(&mut self, log_path: &Path) -> Result<bool> {
        let previous_running = self.running.clone();

        if self.current_log_path.as_deref() != Some(log_path) {
            self.current_log_path = Some(log_path.to_path_buf());
            self.offset = 0;
            self.running.clear();
            self.tracked_pids.clear();
        }

        if !log_path.exists() {
            self.offset = 0;
            self.running.clear();
            self.tracked_pids.clear();
            return Ok(self.running != previous_running);
        }

        let mut file = File::open(log_path)?;
        let metadata = file.metadata()?;
        if metadata.len() < self.offset {
            self.offset = 0;
            self.running.clear();
            self.tracked_pids.clear();
        }

        file.seek(SeekFrom::Start(self.offset))?;
        let mut reader = BufReader::new(file);
        let mut line = String::new();

        loop {
            line.clear();
            let bytes_read = reader.read_line(&mut line)?;
            if bytes_read == 0 {
                break;
            }
            self.apply_line(line.trim_end());
        }

        self.reconcile_live_processes();
        self.offset = reader.stream_position()?;
        Ok(self.running != previous_running)
    }

    pub fn is_running(&self, app_id: &str) -> bool {
        self.running.contains(app_id)
    }

    fn apply_line(&mut self, line: &str) {
        if let Some((app_id, pid)) = parse_tracked_pid(line, "AppID ", " adding PID ") {
            self.running.insert(app_id.to_string());
            self.tracked_pids
                .entry(app_id.to_string())
                .or_default()
                .insert(pid);
            return;
        }

        if let Some((app_id, pid)) = parse_tracked_pid(line, "AppID ", " no longer tracking PID ") {
            if let Some(pids) = self.tracked_pids.get_mut(app_id) {
                pids.remove(&pid);
                if pids.is_empty() {
                    self.tracked_pids.remove(app_id);
                }
            }
            return;
        }

        if let Some(app_id) = parse_app_id(line, "Remove ", " from running list") {
            self.running.remove(app_id);
            self.tracked_pids.remove(app_id);
        }
    }

    fn reconcile_live_processes(&mut self) {
        let mut still_running = HashSet::new();
        self.tracked_pids.retain(|app_id, pids| {
            pids.retain(|pid| process_exists(*pid));
            let keep = !pids.is_empty();
            if keep {
                still_running.insert(app_id.clone());
            }
            keep
        });
        self.running = still_running;
    }
}

fn parse_app_id<'a>(line: &'a str, prefix: &str, suffix: &str) -> Option<&'a str> {
    let start = line.find(prefix)? + prefix.len();
    let rest = &line[start..];
    let end = rest.find(suffix)?;
    let candidate = &rest[..end];
    if candidate.chars().all(|char| char.is_ascii_digit()) {
        Some(candidate)
    } else {
        None
    }
}

fn parse_tracked_pid<'a>(line: &'a str, prefix: &str, suffix: &str) -> Option<(&'a str, u32)> {
    let app_id = parse_app_id(line, prefix, suffix)?;
    let pid_start = line.find(suffix)? + suffix.len();
    let rest = &line[pid_start..];
    let pid = rest
        .split_whitespace()
        .next()
        .and_then(|value| value.parse::<u32>().ok())?;
    Some((app_id, pid))
}

fn process_exists(pid: u32) -> bool {
    std::path::Path::new("/proc").join(pid.to_string()).exists()
}

#[cfg(test)]
mod tests {
    use super::RunningGameTracker;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_log_path(name: &str) -> std::path::PathBuf {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("oasteam_state_{name}_{suffix}.log"))
    }

    #[test]
    fn tracks_running_games_from_log_lines() {
        let mut tracker = RunningGameTracker::default();
        tracker.apply_line(
            "[2026-03-24 13:00:14] AppID 3948120 adding PID 181595 as a tracked process",
        );
        assert!(tracker.is_running("3948120"));
        tracker.apply_line("[2026-03-24 13:20:45] Remove 3948120 from running list");
        assert!(!tracker.is_running("3948120"));
    }

    #[test]
    fn removes_pid_when_process_line_ends_tracking() {
        let mut tracker = RunningGameTracker::default();
        tracker.apply_line(
            "[2026-03-24 13:00:14] AppID 3948120 adding PID 181595 as a tracked process",
        );
        tracker.apply_line(
            "[2026-03-24 13:20:45] AppID 3948120 no longer tracking PID 181595, exit code 0",
        );
        tracker.reconcile_live_processes();
        assert!(!tracker.is_running("3948120"));
    }

    #[test]
    fn resets_tracker_when_log_path_changes() {
        let mut tracker = RunningGameTracker::default();
        let first_log = temp_log_path("first");
        let second_log = temp_log_path("second");

        fs::write(
            &first_log,
            format!(
                "[2026-03-24 13:00:14] AppID 3948120 adding PID {} as a tracked process\n",
                std::process::id()
            ),
        )
        .expect("write first log");
        fs::write(&second_log, "").expect("write second log");

        tracker.refresh(&first_log).expect("refresh first log");
        assert!(tracker.is_running("3948120"));

        let changed = tracker.refresh(&second_log).expect("refresh second log");
        assert!(changed);
        assert!(!tracker.is_running("3948120"));

        let _ = fs::remove_file(first_log);
        let _ = fs::remove_file(second_log);
    }
}
