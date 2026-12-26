//! Process supervision for isolated helper binaries.

mod catalog;
#[cfg(target_os = "linux")]
mod private_display;
mod quarantine;
mod scanner;
mod worker_control;

pub use catalog::{CATALOG_SCHEMA_VERSION, PluginCatalog};
#[cfg(target_os = "linux")]
pub use private_display::{DisplayEnvironment, PrivateDisplay};
pub use quarantine::{
    PersistentQuarantine, PluginFailureKind, QuarantineRecord, QuarantineTable, QuarantinedPlugin,
};
pub use scanner::{
    BundleFingerprint, CachedScan, PluginPlatform, Scanner, discover_vst3_bundles,
    discover_windows_vst3_bundles, fingerprint_bundle, remote_windows_scan,
};
pub use sp_wine::WineLauncher;
pub use worker_control::{
    EditorPreviewPoll, WorkerControlClient, WorkerControlError, WorkerControlLaunch,
    WorkerControlSession,
};

use std::{
    collections::HashMap,
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// How long [`ProcessSupervisor::stop`] waits for a child to exit before it kills the child.
const EXIT_GRACE: Duration = Duration::from_millis(100);

/// The helper executable role managed by the application.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HelperKind {
    /// Hosts a plug-in instance outside the application process.
    PluginWorker,
    /// Inspects plug-in bundles outside the application process.
    PluginScanner,
}

impl HelperKind {
    /// Returns the deployment filename allowed for this helper role.
    #[must_use]
    pub const fn executable_name(self) -> &'static str {
        match self {
            Self::PluginWorker => "sp-plugin-worker",
            Self::PluginScanner => "sp-plugin-scanner",
        }
    }
}

/// Declarative request to start a helper process.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HelperLaunch {
    /// Role performed by the child process.
    pub kind: HelperKind,
    /// Executable selected by deployment configuration.
    pub executable: PathBuf,
    /// Arguments passed without shell expansion.
    pub arguments: Vec<String>,
    /// Runs `executable`, the Windows build of the helper, under Wine.
    pub wine: Option<WineLauncher>,
}

impl HelperLaunch {
    /// A helper that runs natively.
    #[must_use]
    pub fn native(
        kind: HelperKind,
        executable: impl Into<PathBuf>,
        arguments: Vec<String>,
    ) -> Self {
        Self {
            kind,
            executable: executable.into(),
            arguments,
            wine: None,
        }
    }

    /// Validates that a control-plane launch targets its dedicated deployed helper.
    ///
    /// The generic process supervisor also serves development tooling, so this check is
    /// deliberately opt-in for product worker lifecycle code rather than imposed on every helper
    /// invocation.
    /// It rejects PATH lookup and role/executable mismatches before the supervisor can create a
    /// process capable of loading third-party plug-in code.
    ///
    /// # Errors
    ///
    /// Returns `InvalidInput` unless `executable` is an absolute path whose filename exactly
    /// matches the selected helper role: `sp-plugin-worker` natively, `sp-plugin-worker.exe`
    /// under Wine.
    pub fn validate_helper_only(&self) -> std::io::Result<()> {
        if !self.executable.is_absolute() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "helper executable must be an absolute deployment path",
            ));
        }
        let expected = if self.wine.is_some() {
            format!("{}.exe", self.kind.executable_name())
        } else {
            self.kind.executable_name().to_owned()
        };
        let actual_name = self.executable.file_name().and_then(|name| name.to_str());
        if actual_name != Some(expected.as_str()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!(
                    "helper role requires executable `{expected}`, not `{}`",
                    self.executable.display()
                ),
            ));
        }
        Ok(())
    }
}

/// A worker's control channel: the pipes to its stdin and from its stdout.
#[derive(Debug)]
pub struct WorkerPipes {
    /// Requests go here.
    pub stdin: ChildStdin,
    /// Responses come from here.
    pub stdout: ChildStdout,
}

/// Observable lifecycle state of a helper process.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HelperStatus {
    /// The helper has not been started or was stopped deliberately.
    Stopped,
    /// The helper is alive and serving requests.
    Running,
    /// The helper terminated unexpectedly.
    Failed,
}

/// Result of [`ProcessSupervisor::launch_and_wait_silenced`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TimedHelperResult {
    /// The helper exited before the timeout.
    Exited {
        /// Operating-system process identifier.
        process_id: u64,
        /// Platform exit code, or -1 when unavailable.
        code: i32,
    },
    /// The helper was killed after exceeding the timeout.
    TimedOut {
        /// Operating-system process identifier.
        process_id: u64,
    },
}

/// A lifecycle transition observed by [`ProcessSupervisor`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SupervisorEvent {
    /// A helper was launched.
    Started,
    /// A helper exited with its platform exit code, or -1 when unavailable.
    Exited {
        /// Platform exit code, or -1 when the platform does not provide one.
        code: i32,
    },
    /// A helper was deliberately stopped.
    Stopped,
}

struct ManagedChild {
    child: Child,
    stop_requested: bool,
}

/// Local implementation backed by [`std::process::Child`].
pub struct ProcessSupervisor {
    children: HashMap<u64, ManagedChild>,
    statuses: HashMap<u64, HelperStatus>,
    events: Vec<SupervisorEvent>,
    /// Private X server for children on Linux. `None` gives children no display at all.
    #[cfg(target_os = "linux")]
    display: Option<DisplayEnvironment>,
    /// macOS: the socket workers stream their editor windows to, while remote clients watch.
    #[cfg(target_os = "macos")]
    editor_stream: Option<std::path::PathBuf>,
    /// macOS: with a stream, editor windows stay off the desktop.
    #[cfg(target_os = "macos")]
    editors_hidden: bool,
}

impl ProcessSupervisor {
    /// Creates a supervisor with no children.
    pub fn new() -> Self {
        Self {
            children: HashMap::new(),
            statuses: HashMap::new(),
            events: Vec::new(),
            #[cfg(target_os = "linux")]
            display: None,
            #[cfg(target_os = "macos")]
            editor_stream: None,
            #[cfg(target_os = "macos")]
            editors_hidden: false,
        }
    }

    /// Points children launched from now on at a private display, or at none.
    ///
    /// Children never inherit the user's `DISPLAY`, `XAUTHORITY`, or `WAYLAND_DISPLAY`, so a
    /// plug-in cannot open a window on the desktop. Pass [`PrivateDisplay::environment`] again
    /// after the display restarts; running children keep the environment they started with.
    #[cfg(target_os = "linux")]
    pub fn set_display(&mut self, display: Option<DisplayEnvironment>) {
        self.display = display;
    }

    /// macOS: gives children launched from now on the socket that they stream their editor
    /// windows to (`sp_window_stream::EDITOR_STREAM_ENV`), or none.
    #[cfg(target_os = "macos")]
    pub fn set_editor_stream(&mut self, socket: Option<std::path::PathBuf>) {
        self.editor_stream = socket;
    }

    /// macOS: whether children launched from now on keep their editor windows off the desktop
    /// (`sp_window_stream::EDITOR_HIDDEN_ENV`), so the stream is the only view of them. It applies
    /// only with an editor stream. Default: windows show on the desktop.
    #[cfg(target_os = "macos")]
    pub fn set_editors_hidden(&mut self, hidden: bool) {
        self.editors_hidden = hidden;
    }

    /// Creates a command for `launch` with this supervisor's child environment.
    #[cfg_attr(
        not(any(target_os = "linux", target_os = "macos")),
        expect(
            clippy::unused_self,
            reason = "only Linux and macOS children get editor-display settings"
        )
    )]
    fn command(&self, launch: &HelperLaunch) -> Command {
        let mut command = match &launch.wine {
            Some(wine) => wine.command(&launch.executable),
            None => Command::new(&launch.executable),
        };
        command.args(&launch.arguments);
        #[cfg(target_os = "linux")]
        private_display::apply_display(&mut command, self.display.as_ref());
        #[cfg(target_os = "macos")]
        match &self.editor_stream {
            Some(socket) => command.env(sp_window_stream::EDITOR_STREAM_ENV, socket),
            None => command.env_remove(sp_window_stream::EDITOR_STREAM_ENV),
        };
        #[cfg(target_os = "macos")]
        if self.editor_stream.is_some() && self.editors_hidden {
            command.env(sp_window_stream::EDITOR_HIDDEN_ENV, "1");
        } else {
            command.env_remove(sp_window_stream::EDITOR_HIDDEN_ENV);
        }
        command
    }

    /// Returns the known state for a process ID.
    pub fn status(&self, process_id: u64) -> HelperStatus {
        self.statuses
            .get(&process_id)
            .copied()
            .unwrap_or(HelperStatus::Stopped)
    }

    /// Returns whether a known child has been reaped and no longer owns process resources.
    ///
    /// A child that exited unexpectedly is also reaped, even though its status is `Failed`.
    /// Unknown process IDs return false.
    #[must_use]
    pub fn is_reaped(&self, process_id: u64) -> bool {
        self.statuses.contains_key(&process_id) && !self.children.contains_key(&process_id)
    }

    /// Requests immediate child termination without waiting for process exit.
    ///
    /// The child remains owned by this supervisor. Call [`Self::reap`] until [`Self::is_reaped`]
    /// returns true before reusing resources the child could still access.
    ///
    /// # Errors
    ///
    /// Returns an error when the operating system rejects the kill request.
    pub fn request_stop(&mut self, process_id: u64) -> std::io::Result<()> {
        let Some(managed) = self.children.get_mut(&process_id) else {
            return Ok(());
        };
        if managed.stop_requested {
            return Ok(());
        }
        if managed.child.try_wait()?.is_some() {
            return Ok(());
        }
        match managed.child.kill() {
            Ok(()) => {
                managed.stop_requested = true;
                Ok(())
            }
            Err(error) => {
                if managed.child.try_wait()?.is_some() {
                    Ok(())
                } else {
                    Err(error)
                }
            }
        }
    }

    /// Stops a child. One that is already leaving after its protocol shutdown gets 100 ms to
    /// exit by itself. The child remains owned if termination or reaping fails.
    ///
    /// # Errors
    ///
    /// Returns an error when terminating the child fails.
    pub fn stop(&mut self, process_id: u64) -> std::io::Result<()> {
        let Some(managed) = self.children.get_mut(&process_id) else {
            return Ok(());
        };
        let mut exited = false;
        let deadline = Instant::now() + EXIT_GRACE;
        while Instant::now() < deadline {
            if managed.child.try_wait()?.is_some() {
                exited = true;
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        if !exited {
            if let Err(error) = managed.child.kill()
                && managed.child.try_wait()?.is_none()
            {
                return Err(error);
            }
            managed.child.wait()?;
        }
        self.children.remove(&process_id);
        self.statuses.insert(process_id, HelperStatus::Stopped);
        self.events.push(SupervisorEvent::Stopped);
        Ok(())
    }

    /// Runs a disposable helper with all stdio detached and enforces `timeout`.
    ///
    /// This avoids waiting for pipe EOF when third-party code spawns a descendant that keeps a
    /// standard stream open after the helper exits.
    ///
    /// # Errors
    ///
    /// Returns an error when the helper cannot be started or polled.
    pub fn launch_and_wait_silenced(
        &mut self,
        launch: &HelperLaunch,
        timeout: Duration,
    ) -> std::io::Result<TimedHelperResult> {
        let mut command = self.command(launch);
        command.stdin(Stdio::null());
        command.stdout(Stdio::null());
        command.stderr(Stdio::null());
        let mut child = command.spawn()?;
        let process_id = u64::from(child.id());
        self.statuses.insert(process_id, HelperStatus::Running);
        self.events.push(SupervisorEvent::Started);

        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = child.try_wait()? {
                let code = status.code().unwrap_or(-1);
                self.statuses.insert(process_id, HelperStatus::Failed);
                self.events.push(SupervisorEvent::Exited { code });
                return Ok(TimedHelperResult::Exited { process_id, code });
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                self.statuses.insert(process_id, HelperStatus::Stopped);
                self.events.push(SupervisorEvent::Stopped);
                return Ok(TimedHelperResult::TimedOut { process_id });
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Reaps exited children and returns accumulated events.
    pub fn reap(&mut self) -> Vec<SupervisorEvent> {
        let process_ids: Vec<u64> = self.children.keys().copied().collect();
        for process_id in process_ids {
            let exit = self
                .children
                .get_mut(&process_id)
                .and_then(|managed| managed.child.try_wait().ok().flatten());
            if let Some(exit) = exit
                && let Some(managed) = self.children.remove(&process_id)
            {
                if managed.stop_requested {
                    self.statuses.insert(process_id, HelperStatus::Stopped);
                    self.events.push(SupervisorEvent::Stopped);
                } else {
                    self.statuses.insert(process_id, HelperStatus::Failed);
                    self.events.push(SupervisorEvent::Exited {
                        code: exit.code().unwrap_or(-1),
                    });
                }
            }
        }
        std::mem::take(&mut self.events)
    }

    /// Starts a worker whose stdin and stdout are its control channel, and returns them.
    /// Its stderr stays inherited.
    ///
    /// # Errors
    ///
    /// Returns an error when the executable cannot be spawned.
    pub fn launch_with_pipes(
        &mut self,
        launch: &HelperLaunch,
    ) -> std::io::Result<(u64, WorkerPipes)> {
        let mut command = self.command(launch);
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.spawn()?;
        let process_id = u64::from(child.id());
        let pipes = child
            .stdin
            .take()
            .zip(child.stdout.take())
            .map(|(stdin, stdout)| WorkerPipes { stdin, stdout });
        self.children.insert(
            process_id,
            ManagedChild {
                child,
                stop_requested: false,
            },
        );
        self.statuses.insert(process_id, HelperStatus::Running);
        self.events.push(SupervisorEvent::Started);
        pipes
            .map(|pipes| (process_id, pipes))
            .ok_or_else(|| std::io::Error::other("piped launch returned no pipes"))
    }
}

impl Default for ProcessSupervisor {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, thread, time::Duration};

    use super::{
        HelperKind, HelperLaunch, HelperStatus, ProcessSupervisor, SupervisorEvent,
        TimedHelperResult,
    };

    fn launch(executable: &str, arguments: &[&str]) -> HelperLaunch {
        HelperLaunch::native(
            HelperKind::PluginWorker,
            executable,
            arguments.iter().map(ToString::to_string).collect(),
        )
    }

    #[test]
    fn helper_only_validation_requires_the_deployed_role_binary() {
        let worker = HelperLaunch::native(
            HelperKind::PluginWorker,
            "/Applications/Superposition.app/Contents/Helpers/sp-plugin-worker",
            Vec::new(),
        );
        assert!(worker.validate_helper_only().is_ok());

        let relative = HelperLaunch {
            executable: PathBuf::from("sp-plugin-worker"),
            ..worker.clone()
        };
        assert!(relative.validate_helper_only().is_err());

        let mismatched = HelperLaunch {
            kind: HelperKind::PluginScanner,
            ..worker.clone()
        };
        assert!(mismatched.validate_helper_only().is_err());

        // A Windows worker runs only as the `.exe` build, and only under Wine.
        let windows = HelperLaunch {
            executable: PathBuf::from("/opt/superposition/helpers/windows/sp-plugin-worker.exe"),
            ..worker
        };
        assert!(windows.validate_helper_only().is_err());
    }

    fn reap_until_exit(supervisor: &mut ProcessSupervisor) -> Vec<SupervisorEvent> {
        for _ in 0..50 {
            let events = supervisor.reap();
            if events
                .iter()
                .any(|event| matches!(event, SupervisorEvent::Exited { .. }))
            {
                return events;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("child did not exit")
    }

    #[test]
    fn reaps_short_lived_children() {
        let mut supervisor = ProcessSupervisor::new();
        let (process_id, _pipes) = supervisor
            .launch_with_pipes(&launch("true", &[]))
            .expect("launch true");
        let initial_events = supervisor.reap();
        assert!(initial_events.contains(&SupervisorEvent::Started));
        let events = if initial_events
            .iter()
            .any(|event| matches!(event, SupervisorEvent::Exited { .. }))
        {
            initial_events
        } else {
            reap_until_exit(&mut supervisor)
        };
        assert_eq!(supervisor.status(process_id), HelperStatus::Failed);
        assert!(
            events
                .iter()
                .any(|event| matches!(event, SupervisorEvent::Exited { code: 0 }))
        );
    }

    #[test]
    fn stops_sleeping_child() {
        let mut supervisor = ProcessSupervisor::new();
        let (process_id, _pipes) = supervisor
            .launch_with_pipes(&launch("sleep", &["5"]))
            .expect("launch sleep");
        supervisor.stop(process_id).expect("stop sleep");
        assert_eq!(supervisor.status(process_id), HelperStatus::Stopped);
        assert!(supervisor.reap().contains(&SupervisorEvent::Stopped));
    }

    #[test]
    fn is_reaped_distinguishes_unknown_and_unexpected_exit() {
        let mut supervisor = ProcessSupervisor::new();
        assert!(!supervisor.is_reaped(99));
        let (process_id, _pipes) = supervisor
            .launch_with_pipes(&launch("true", &[]))
            .expect("launch true");
        assert!(!supervisor.is_reaped(process_id));
        let _ = reap_until_exit(&mut supervisor);
        assert_eq!(supervisor.status(process_id), HelperStatus::Failed);
        assert!(supervisor.is_reaped(process_id));
        supervisor
            .request_stop(process_id)
            .expect("already reaped stop is harmless");
        assert!(supervisor.is_reaped(process_id));
    }

    #[test]
    fn stop_request_after_natural_exit_preserves_failure_status() {
        let mut supervisor = ProcessSupervisor::new();
        let (process_id, _pipes) = supervisor
            .launch_with_pipes(&launch("false", &[]))
            .expect("launch failing child");
        let mut exited = false;
        for _ in 0..50 {
            let managed = supervisor
                .children
                .get_mut(&process_id)
                .expect("owned child");
            if managed.child.try_wait().expect("check exit").is_some() {
                exited = true;
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(exited, "child must exit before stop request");
        assert_eq!(supervisor.status(process_id), HelperStatus::Running);
        supervisor
            .request_stop(process_id)
            .expect("already-exited child needs no kill");
        let events = supervisor.reap();
        assert_eq!(supervisor.status(process_id), HelperStatus::Failed);
        assert!(supervisor.is_reaped(process_id));
        assert!(events.contains(&SupervisorEvent::Exited { code: 1 }));
    }

    #[test]
    fn requested_stop_is_reaped_as_stopped() {
        let mut supervisor = ProcessSupervisor::new();
        let (process_id, _pipes) = supervisor
            .launch_with_pipes(&launch("sleep", &["5"]))
            .expect("launch sleep");
        supervisor.request_stop(process_id).expect("request stop");
        assert_eq!(supervisor.status(process_id), HelperStatus::Running);
        let mut stopped = false;
        for _ in 0..50 {
            let events = supervisor.reap();
            if supervisor.status(process_id) == HelperStatus::Stopped {
                assert!(events.contains(&SupervisorEvent::Stopped));
                stopped = true;
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(stopped, "stopped child was not reaped");
    }

    #[test]
    fn silenced_helper_still_obeys_timeout() {
        let mut supervisor = ProcessSupervisor::new();
        let result = supervisor
            .launch_and_wait_silenced(&launch("sleep", &["2"]), Duration::from_millis(50))
            .expect("launch sleep");
        assert!(matches!(result, TimedHelperResult::TimedOut { .. }));
    }
}
