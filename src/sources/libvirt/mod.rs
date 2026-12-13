//! The libvirt source: every **VM** with its state, and the Usage of the running ones.
//!
//! It runs `virsh --readonly domstats --raw` against libvirt's read-only socket and parses its output. Read-only is
//! guaranteed twice, and a writable connection is never opened:
//!
//! - every call passes `--readonly`, so libvirt opens the connection with `VIR_CONNECT_RO`, and
//! - the only socket it connects to is a read-only one (`…-sock-ro`): [`ReadOnlySocket`] refuses any other path, and
//!   the connection URI is built from it alone.

mod domstats;

use std::collections::HashMap;
use std::io::Read;
use std::path::{Component, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::{DiskThroughput, NetworkThroughput, SourceError};
use crate::clock::Clock;
use crate::level::Level;

use domstats::Counters;

/// Where libvirt's read-only socket is on a host.
pub const DEFAULT_SOCKET: &str = "/var/run/libvirt/libvirt-sock-ro";

/// How long one `virsh` call may take before it is killed and the round's VMs are "unavailable".
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

/// One VM, running or not.
#[derive(Clone, Debug, PartialEq)]
pub struct Vm {
    pub name: String,
    pub state: VmState,
    /// What the VM takes up on the Machine. Only a running VM has it.
    pub usage: Option<VmUsage>,
}

/// A VM's state, as libvirt reports it (`virDomainState`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VmState {
    Running,
    /// Running, but its vCPUs are waiting on something (`virsh` says "idle"). QEMU never reports it.
    Blocked,
    Paused,
    ShuttingDown,
    ShutOff,
    Crashed,
    /// Suspended by the VM's own power management.
    Suspended,
    /// libvirt reported no state, or one this release doesn't know.
    Unknown,
}

impl VmState {
    pub(super) fn from_libvirt(state: u64) -> Self {
        match state {
            1 => VmState::Running,
            2 => VmState::Blocked,
            3 => VmState::Paused,
            4 => VmState::ShuttingDown,
            5 => VmState::ShutOff,
            6 => VmState::Crashed,
            7 => VmState::Suspended,
            _ => VmState::Unknown,
        }
    }

    /// The state as the owner reads it, in `virsh list`'s words.
    pub fn label(self) -> &'static str {
        match self {
            VmState::Running => "running",
            VmState::Blocked => "idle",
            VmState::Paused => "paused",
            VmState::ShuttingDown => "in shutdown",
            VmState::ShutOff => "shut off",
            VmState::Crashed => "crashed",
            VmState::Suspended => "pmsuspended",
            VmState::Unknown => "no state",
        }
    }

    /// A VM that isn't running is red.
    pub fn level(self) -> Level {
        match self {
            VmState::Running => Level::Normal,
            _ => Level::Red,
        }
    }
}

/// What a running VM takes up on the Machine.
#[derive(Clone, Debug, PartialEq)]
pub struct VmUsage {
    pub vcpus: u32,
    /// Busy % of the VM's own vCPUs, 0–100. `None` on the first read, which has nothing to compare with.
    pub cpu_percent: Option<f64>,
    /// Memory the VM's process holds on the Machine (its resident set).
    pub memory_used_bytes: Option<u64>,
    /// Memory the VM was given.
    pub memory_total_bytes: Option<u64>,
    /// Read and write throughput across all its disks. `None` on the first read.
    pub disk: Option<DiskThroughput>,
    /// Throughput across all its network interfaces, as the VM sees it. `None` on the first read.
    pub network: Option<NetworkThroughput>,
}

/// Reads libvirt: every VM, running or not.
pub trait LibvirtSource: Send + Sync {
    fn read(&self) -> Result<Vec<Vm>, SourceError>;
}

/// A path to one of libvirt's read-only sockets: an absolute path, with no `..`, whose file name ends in `-sock-ro`
/// (`libvirt-sock-ro`, or a modular daemon's such as `virtqemud-sock-ro`). It is the only thing the connection URI is
/// built from, so the source can't be pointed at a writable socket.
#[derive(Clone, Debug, PartialEq)]
struct ReadOnlySocket(PathBuf);

impl ReadOnlySocket {
    fn new(path: impl Into<PathBuf>) -> Result<Self, SourceError> {
        let path = path.into();
        let refuse = |why: &str| {
            Err(SourceError(format!(
                "refusing libvirt socket {}: {why}",
                path.display()
            )))
        };
        let text = path.to_string_lossy();
        if !path.is_absolute() {
            return refuse("not an absolute path");
        }
        if path.components().any(|c| c == Component::ParentDir) {
            return refuse("it contains ..");
        }
        if !text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c))
        {
            return refuse("only letters, digits and / . _ - are allowed");
        }
        if !path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().ends_with("-sock-ro"))
        {
            return refuse("not a read-only socket (its name must end in -sock-ro)");
        }
        Ok(Self(path))
    }

    /// The URI that connects to the system QEMU driver through this socket.
    fn uri(&self) -> String {
        format!("qemu+unix:///system?socket={}", self.0.display())
    }
}

/// The real libvirt source: runs `virsh` read-only against a read-only socket.
pub struct VirshLibvirtSource {
    virsh: PathBuf,
    socket: ReadOnlySocket,
    timeout: Duration,
    clock: Arc<dyn Clock>,
    /// Each VM's counters at the previous read, and when it was, to compute CPU % and throughput from the
    /// difference.
    previous: Mutex<HashMap<String, (Timestamp, Counters)>>,
}

impl VirshLibvirtSource {
    /// A source that runs the `virsh` at `virsh` (a path, or a name looked up on `PATH`) against `socket`, which must
    /// be a read-only one: absolute, with no `..`, named `…-sock-ro`; any other is refused. `clock` times the reads,
    /// for rates.
    pub fn new(
        virsh: impl Into<PathBuf>,
        socket: impl Into<PathBuf>,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, SourceError> {
        Ok(Self {
            virsh: virsh.into(),
            socket: ReadOnlySocket::new(socket)?,
            timeout: DEFAULT_TIMEOUT,
            clock,
            previous: Mutex::new(HashMap::new()),
        })
    }

    /// The same source, giving up on a `virsh` call after `timeout` instead of [`DEFAULT_TIMEOUT`].
    pub fn with_timeout(self, timeout: Duration) -> Self {
        Self { timeout, ..self }
    }

    /// The arguments of every call: read-only, through the read-only socket, never waiting on a busy VM's job lock.
    fn args(&self) -> [String; 6] {
        [
            "--readonly".into(),
            "--connect".into(),
            self.socket.uri(),
            "domstats".into(),
            "--raw".into(),
            "--nowait".into(),
        ]
    }

    fn domstats(&self) -> Result<String, SourceError> {
        let fail = |what: String| SourceError(format!("virsh domstats: {what}"));
        let mut child = Command::new(&self.virsh)
            .args(self.args())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| fail(format!("cannot run {}: {e}", self.virsh.display())))?;

        // Read stdout and stderr on threads of their own, so neither pipe fills up and a hung virsh can be killed
        // after the timeout.
        let errors = read_on_thread(child.stderr.take().unwrap());
        let output = read_on_thread(child.stdout.take().unwrap());
        let out = match output.recv_timeout(self.timeout) {
            Ok(read) => read.map_err(|e| fail(format!("cannot read its output: {e}")))?,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(fail(format!("timed out after {:?}", self.timeout)));
            }
        };
        let status = child
            .wait()
            .map_err(|e| fail(format!("cannot wait for it: {e}")))?;
        if !status.success() {
            let err = errors.recv().ok().and_then(Result::ok).unwrap_or_default();
            let message = err.trim();
            return Err(fail(if message.is_empty() {
                status.to_string()
            } else {
                message.to_string()
            }));
        }
        Ok(out)
    }
}

impl LibvirtSource for VirshLibvirtSource {
    fn read(&self) -> Result<Vec<Vm>, SourceError> {
        let output = self.domstats()?;
        let at = self.clock.now();
        let listed = domstats::parse(&output)?;

        let mut previous = self.previous.lock().unwrap();
        let vms = listed
            .iter()
            .map(|vm| {
                let usage = (vm.state == VmState::Running).then(|| {
                    let before = previous.get(&vm.name).and_then(|(then, counters)| {
                        let seconds = at.duration_since(*then).as_secs_f64();
                        (seconds > 0.0).then_some((counters, seconds))
                    });
                    vm.counters.usage(before)
                });
                Vm {
                    name: vm.name.clone(),
                    state: vm.state,
                    usage,
                }
            })
            .collect();
        *previous = listed
            .into_iter()
            .map(|vm| (vm.name, (at, vm.counters)))
            .collect();
        Ok(vms)
    }
}

/// Read all of `pipe` on a thread of its own; the result arrives on the returned channel.
fn read_on_thread(mut pipe: impl Read + Send + 'static) -> mpsc::Receiver<std::io::Result<String>> {
    let (done, result) = mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = done.send(pipe.read_to_string(&mut text).map(|_| text));
    });
    result
}
