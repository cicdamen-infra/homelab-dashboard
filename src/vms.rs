//! VMs as the dashboard keeps them: the list with states is a snapshot (current state), each running VM's Usage is
//! Series under its own subject (history).

use serde::{Deserialize, Serialize};

use crate::sources::VmState;

/// The name of the libvirt source, under which its status is recorded.
pub const LIBVIRT: &str = "libvirt";

/// The key of the snapshot of every VM and its state, as [`VmListing`]s, in the order libvirt lists them.
pub const VMS_SNAPSHOT: &str = "vms";

/// One VM in the [`VMS_SNAPSHOT`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VmListing {
    pub name: String,
    pub state: VmState,
}

/// The subject under which a VM's Usage is stored.
pub fn vm_subject(name: &str) -> String {
    format!("vm/{name}")
}
