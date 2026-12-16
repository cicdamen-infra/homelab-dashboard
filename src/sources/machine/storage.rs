//! The Machine's Storage: filesystem space (statfs), unallocated LVM space (`sys/block`), and what fills `/`
//! (folder walks, read on a slow cadence of its own; see [`crate::SLOW_EVERY`]).

use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::super::{SourceError, StorageSource};

/// The filesystems shown, as mounted on the host. One that is missing, or is not a filesystem of its own (the
/// same device as `/`), is left out.
const FILESYSTEMS: [&str; 3] = ["/", "/boot", "/boot/efi"];

/// The partition holding the LVM volume group.
const LVM_PARTITION: (&str, &str) = ("sda", "sda3");

/// The folders measured for "what fills `/`", relative to the host root. These are the k3s defaults; homelab-k3s
/// sets no `data-dir` or `default-local-storage-path` that would move them.
const IMAGES_FOLDER: &str = "var/lib/rancher/k3s/agent/containerd";
const VOLUMES_FOLDER: &str = "var/lib/rancher/k3s/storage";
const LOGS_FOLDER: &str = "var/log";

/// `sys/block` sizes count 512-byte sectors, whatever the drive's own sector size.
const SECTOR_BYTES: u64 = 512;

/// Used, free and total space of one filesystem.
#[derive(Clone, Debug, PartialEq)]
pub struct FilesystemSpace {
    /// Where it is mounted on the host, such as `/boot/efi`.
    pub mount: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    /// Space a process can still write; like `df`'s "Avail", it leaves out the blocks reserved for root.
    pub free_bytes: u64,
}

impl FilesystemSpace {
    /// How full the filesystem is, 0–100, as `df` computes it: used of used plus free, so the reserved blocks
    /// don't count as free.
    pub fn used_percent(&self) -> f64 {
        let usable = self.used_bytes + self.free_bytes;
        if usable == 0 {
            return 0.0;
        }
        (self.used_bytes as f64 * 100.0) / usable as f64
    }
}

/// Filesystem space and unallocated disk space: cheap to read, so read every round.
#[derive(Clone, Debug, PartialEq)]
pub struct StorageSpace {
    /// `/`, then `/boot` and `/boot/efi` where they are filesystems of their own.
    pub filesystems: Vec<FilesystemSpace>,
    /// The part of the LVM partition no logical volume uses yet. Fails on its own.
    pub unallocated_bytes: Result<u64, SourceError>,
}

/// What fills the root filesystem, in bytes of disk space taken up (allocated blocks, like `du`), so the parts add up
/// against the filesystem's used space even with sparse files.
#[derive(Clone, Debug, PartialEq)]
pub struct RootBreakdown {
    /// The containerd folder: container images and their unpacked layers.
    pub images_bytes: u64,
    /// The k3s local-path storage folder: the Volumes.
    pub volumes_bytes: u64,
    /// `/var/log`.
    pub logs_bytes: u64,
    /// The rest of the used space of `/`.
    pub other_bytes: u64,
    /// Each Volume's own folder in the local-path storage folder, by namespace and claim name.
    pub volume_folders: Vec<VolumeFolder>,
}

/// One Volume's folder in the k3s local-path storage folder, measured like the rest of the breakdown.
///
/// local-path names each folder `<PV name>_<namespace>_<PVC name>`. Namespaces and PVC names can't contain `_`,
/// so the name splits unambiguously, and the folder is matched to its Volume by namespace and claim name.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct VolumeFolder {
    pub namespace: String,
    /// The name of the PersistentVolumeClaim the folder was made for.
    pub claim: String,
    pub used_bytes: u64,
}

impl VolumeFolder {
    /// The Volume a local-path folder named `name` belongs to: `None` for a name local-path doesn't make.
    fn of_folder(name: &str, used_bytes: u64) -> Option<Self> {
        let mut parts = name.split('_');
        let (volume, namespace, claim) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() || [volume, namespace, claim].iter().any(|p| p.is_empty()) {
            return None;
        }
        Some(Self {
            namespace: namespace.to_string(),
            claim: claim.to_string(),
            used_bytes,
        })
    }
}

/// statfs, as the Storage source needs it: what it says about the filesystem holding `path`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawSpace {
    /// The filesystem's device, to tell whether two paths are on the same filesystem.
    pub device: u64,
    pub total_bytes: u64,
    /// Free blocks, including those reserved for root.
    pub free_bytes: u64,
    /// Free blocks a process can use.
    pub available_bytes: u64,
}

/// Where the Storage source gets [`RawSpace`] from: statfs on the real Machine ([`Statfs`]), fixed numbers in
/// tests, which cannot get exact answers from statfs on a fixture folder.
pub trait SpaceReader: Send + Sync {
    fn space(&self, path: &Path) -> io::Result<RawSpace>;
}

/// The real [`SpaceReader`]: `statvfs` and the device from `stat`.
pub struct Statfs;

impl SpaceReader for Statfs {
    fn space(&self, path: &Path) -> io::Result<RawSpace> {
        let device = fs::metadata(path)?.dev();
        let stats = rustix::fs::statvfs(path)?;
        let block = stats.f_frsize;
        Ok(RawSpace {
            device,
            total_bytes: stats.f_blocks * block,
            free_bytes: stats.f_bfree * block,
            available_bytes: stats.f_bavail * block,
        })
    }
}

/// The real Storage source: reads the host's filesystems and `sys/block` under its root folder (a fixture folder in
/// tests). In production that is `/host`, where `boot/`, the k3s folders, `var/log/` and `sys/` are host folders
/// mounted read-only, and statfs of `/host` itself answers for the host's `/` (ADR-0002).
pub struct HostStorageSource {
    root: PathBuf,
    space: Arc<dyn SpaceReader>,
}

impl HostStorageSource {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self::with_space_reader(root, Arc::new(Statfs))
    }

    /// The source with statfs answered by `space`.
    pub fn with_space_reader(root: impl Into<PathBuf>, space: Arc<dyn SpaceReader>) -> Self {
        Self {
            root: root.into(),
            space,
        }
    }

    /// The host path `mount` (`/boot`) under the root.
    fn host_path(&self, mount: &str) -> PathBuf {
        self.root.join(mount.trim_start_matches('/'))
    }

    fn raw_space(&self, mount: &str) -> Result<RawSpace, SourceError> {
        let path = self.host_path(mount);
        self.space
            .space(&path)
            .map_err(|e| SourceError(format!("cannot statfs {}: {e}", path.display())))
    }

    fn filesystems(&self) -> Result<Vec<FilesystemSpace>, SourceError> {
        let root = self.raw_space("/")?;
        let mut filesystems = vec![filesystem_space("/", root)];
        for mount in &FILESYSTEMS[1..] {
            if !self.host_path(mount).is_dir() {
                continue;
            }
            let space = self.raw_space(mount)?;
            if space.device != root.device {
                filesystems.push(filesystem_space(mount, space));
            }
        }
        Ok(filesystems)
    }

    fn unallocated(&self) -> Result<u64, SourceError> {
        let block = self.root.join("sys/block");
        let (disk, partition) = LVM_PARTITION;
        let partition_sectors = read_sectors(&block.join(disk).join(partition).join("size"))?;
        let entries = fs::read_dir(&block)
            .map_err(|e| SourceError(format!("cannot read {}: {e}", block.display())))?;
        let mut volume_sectors = 0;
        for entry in entries.flatten() {
            let name = entry.file_name();
            if !name.to_string_lossy().starts_with("dm-") {
                continue;
            }
            if entry.path().join("slaves").join(partition).exists() {
                volume_sectors += read_sectors(&entry.path().join("size"))?;
            }
        }
        Ok(partition_sectors.saturating_sub(volume_sectors) * SECTOR_BYTES)
    }
}

impl StorageSource for HostStorageSource {
    fn space(&self) -> Result<StorageSpace, SourceError> {
        Ok(StorageSpace {
            filesystems: self.filesystems()?,
            unallocated_bytes: self.unallocated(),
        })
    }

    fn breakdown(&self) -> Result<RootBreakdown, SourceError> {
        let root = self.host_path("/");
        let measure = |folder: &str| folder_bytes(&root.join(folder));
        let images_bytes = measure(IMAGES_FOLDER);
        let (volumes_bytes, volume_folders) = volumes(&root.join(VOLUMES_FOLDER));
        let logs_bytes = measure(LOGS_FOLDER);
        let used = filesystem_space("/", self.raw_space("/")?).used_bytes;
        Ok(RootBreakdown {
            images_bytes,
            volumes_bytes,
            logs_bytes,
            other_bytes: used.saturating_sub(images_bytes + volumes_bytes + logs_bytes),
            volume_folders,
        })
    }
}

fn filesystem_space(mount: &str, raw: RawSpace) -> FilesystemSpace {
    FilesystemSpace {
        mount: mount.to_string(),
        total_bytes: raw.total_bytes,
        used_bytes: raw.total_bytes.saturating_sub(raw.free_bytes),
        free_bytes: raw.available_bytes,
    }
}

/// What the local-path storage folder takes up in all, and each Volume folder in it, sorted by namespace and claim.
/// Each entry is walked once: the total is the sum of the entries.
fn volumes(storage: &Path) -> (u64, Vec<VolumeFolder>) {
    let Ok(entries) = fs::read_dir(storage) else {
        return (0, Vec::new());
    };
    let mut total = 0;
    let mut folders = Vec::new();
    for entry in entries.flatten() {
        let bytes = folder_bytes(&entry.path());
        total += bytes;
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        if let Some(folder) = is_dir
            .then(|| VolumeFolder::of_folder(&entry.file_name().to_string_lossy(), bytes))
            .flatten()
        {
            folders.push(folder);
        }
    }
    folders.sort_by(|a, b| (&a.namespace, &a.claim).cmp(&(&b.namespace, &b.claim)));
    (total, folders)
}

fn read_sectors(path: &Path) -> Result<u64, SourceError> {
    let text = fs::read_to_string(path)
        .map_err(|e| SourceError(format!("cannot read {}: {e}", path.display())))?;
    text.trim()
        .parse()
        .map_err(|_| SourceError(format!("bad size {:?} in {}", text.trim(), path.display())))
}

/// The disk space taken up by the files under `folder`, which is 0 when it is missing. Symlinks are not followed,
/// anything on another device than `folder` itself (another filesystem mounted inside) is skipped, a file with several
/// hard links counts once, and what can't be read is skipped.
///
/// The boundary is the folder's own device, not that of `/` under the root: in production each folder is a mount of
/// its own (ADR-0002), so its device differs from that of the container's `/host`.
fn folder_bytes(folder: &Path) -> u64 {
    let Ok(device) = fs::symlink_metadata(folder).map(|m| m.dev()) else {
        return 0;
    };
    let mut total = 0;
    let mut seen_links = HashSet::new();
    let mut pending = vec![folder.to_path_buf()];
    while let Some(path) = pending.pop() {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.dev() != device {
            continue;
        }
        let kind = meta.file_type();
        if kind.is_dir() {
            if let Ok(entries) = fs::read_dir(&path) {
                pending.extend(entries.flatten().map(|e| e.path()));
            }
        } else if kind.is_file() && (meta.nlink() <= 1 || seen_links.insert(meta.ino())) {
            // st_blocks counts 512-byte units, whatever the filesystem's block size.
            total += meta.blocks() * 512;
        }
    }
    total
}
