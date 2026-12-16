//! Seam 2: the real Storage source, pointed at fixture folders. Expected values are worked out in
//! `tests/fixtures/storage/README.md`.
//!
//! Filesystem space comes from statfs, which on a fixture folder reports the real filesystem the tests run on. So
//! most tests give the source a [`SpaceReader`] that answers with known numbers for each path (the real one is only
//! a thin call to statfs), and one test checks the real statfs for what must hold anywhere.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use homelab_dashboard::sources::{
    FilesystemSpace, HostStorageSource, RawSpace, RootBreakdown, SpaceReader, StorageSource,
    VolumeFolder,
};

const GIB: u64 = 1024 * 1024 * 1024;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/storage")
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A root folder holding the fixture `sys/block`.
fn root_with_sys_block() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    copy_tree(&fixture(), root.path());
    root
}

/// Answers statfs with fixed numbers per path under a root, as if each were its own filesystem.
struct FixedSpace(HashMap<PathBuf, RawSpace>);

impl FixedSpace {
    fn new(root: &Path, spaces: &[(&str, RawSpace)]) -> Self {
        Self(
            spaces
                .iter()
                .map(|(path, space)| (root.join(path.trim_start_matches('/')), *space))
                .collect(),
        )
    }
}

impl SpaceReader for FixedSpace {
    fn space(&self, path: &Path) -> io::Result<RawSpace> {
        self.0
            .get(path)
            .copied()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, path.display().to_string()))
    }
}

fn raw(device: u64, total: u64, free: u64, available: u64) -> RawSpace {
    RawSpace {
        device,
        total_bytes: total,
        free_bytes: free,
        available_bytes: available,
    }
}

#[test]
fn unallocated_space_is_sda3_minus_the_logical_volumes_on_it() {
    let root = root_with_sys_block();

    let space = HostStorageSource::new(root.path()).space().unwrap();

    assert_eq!(space.unallocated_bytes, Ok(373_760_000_000));
}

#[test]
fn a_missing_lvm_partition_fails_only_the_unallocated_space() {
    let root = tempfile::tempdir().unwrap();

    let space = HostStorageSource::new(root.path()).space().unwrap();

    let error = space.unallocated_bytes.unwrap_err();
    assert!(error.0.contains("sda3"), "{error}");
    assert_eq!(space.filesystems.len(), 1);
}

/// `/` of 100 GiB, 40 GiB in use and 5 GiB of it reserved for root; `/boot` and `/boot/efi` on devices of their own.
fn three_filesystems(root: &Path) -> FixedSpace {
    FixedSpace::new(
        root,
        &[
            ("/", raw(1, 100 * GIB, 60 * GIB, 55 * GIB)),
            ("/boot", raw(2, 2 * GIB, GIB + GIB / 2, GIB + GIB / 2)),
            ("/boot/efi", raw(3, GIB, GIB - GIB / 64, GIB - GIB / 64)),
        ],
    )
}

#[test]
fn reports_used_free_and_total_space_of_root_boot_and_efi() {
    let root = root_with_sys_block();
    fs::create_dir_all(root.path().join("boot/efi")).unwrap();
    let source = HostStorageSource::with_space_reader(
        root.path(),
        std::sync::Arc::new(three_filesystems(root.path())),
    );

    let space = source.space().unwrap();

    assert_eq!(
        space.filesystems,
        vec![
            FilesystemSpace {
                mount: "/".into(),
                total_bytes: 100 * GIB,
                used_bytes: 40 * GIB,
                free_bytes: 55 * GIB,
            },
            FilesystemSpace {
                mount: "/boot".into(),
                total_bytes: 2 * GIB,
                used_bytes: GIB / 2,
                free_bytes: GIB + GIB / 2,
            },
            FilesystemSpace {
                mount: "/boot/efi".into(),
                total_bytes: GIB,
                used_bytes: GIB / 64,
                free_bytes: GIB - GIB / 64,
            },
        ]
    );
    // Like df: 40 GiB used of the 95 GiB not reserved for root.
    let percent = space.filesystems[0].used_percent();
    assert!((percent - 40.0 / 95.0 * 100.0).abs() < 1e-9, "{percent}");
}

#[test]
fn boot_is_left_out_when_it_is_not_a_filesystem_of_its_own() {
    let root = root_with_sys_block();
    fs::create_dir_all(root.path().join("boot")).unwrap();
    let same_device = FixedSpace::new(
        root.path(),
        &[
            ("/", raw(1, 100 * GIB, 60 * GIB, 55 * GIB)),
            ("/boot", raw(1, 100 * GIB, 60 * GIB, 55 * GIB)),
        ],
    );
    let source =
        HostStorageSource::with_space_reader(root.path(), std::sync::Arc::new(same_device));

    let mounts: Vec<_> = source
        .space()
        .unwrap()
        .filesystems
        .into_iter()
        .map(|f| f.mount)
        .collect();

    assert_eq!(mounts, ["/"]);
}

#[test]
fn real_statfs_reports_the_filesystem_the_root_is_on() {
    let root = tempfile::tempdir().unwrap();

    let space = HostStorageSource::new(root.path()).space().unwrap();

    let [fs] = space.filesystems.as_slice() else {
        panic!("expected only /: {:?}", space.filesystems);
    };
    assert_eq!(fs.mount, "/");
    assert!(fs.total_bytes > 0, "{fs:?}");
    assert!(fs.used_bytes + fs.free_bytes <= fs.total_bytes, "{fs:?}");
    assert!((0.0..=100.0).contains(&fs.used_percent()), "{fs:?}");
}

/// Filesystem block size the fixture files are sized in, so that the space they take up is their length on any
/// filesystem the tests run on (ext4, tmpfs, 9p).
const BLOCK: usize = 4096;

/// Write a file of `blocks` full blocks of data at `path` under `root`, making its folders.
fn file(root: &Path, path: &str, blocks: usize) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, vec![b'x'; blocks * BLOCK]).unwrap();
}

/// A host root with known folder contents, worked out in the fixture README.
fn root_with_folders() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let r = root.path();
    file(
        r,
        "var/lib/rancher/k3s/agent/containerd/io.containerd.content.v1.content/blobs/sha256/aa",
        3,
    );
    file(
        r,
        "var/lib/rancher/k3s/agent/containerd/io.containerd.snapshotter.v1.overlayfs/snapshots/1/fs/bin/sh",
        2,
    );
    file(
        r,
        "var/lib/rancher/k3s/storage/pvc-1234_padel-booker_booker-data/booker.sqlite",
        1,
    );
    file(r, "var/log/syslog", 2);
    file(r, "var/log/journal/abc/system.journal", 1);
    // Outside the measured folders: part of "other".
    file(r, "var/lib/libvirt/images/haos.qcow2", 9);
    root
}

/// The Storage source on `root`, whose `/` has 100000 bytes in use.
fn source_with_100000_used(root: &Path) -> HostStorageSource {
    let used = FixedSpace::new(root, &[("/", raw(1, 200_000, 100_000, 90_000))]);
    HostStorageSource::with_space_reader(root, std::sync::Arc::new(used))
}

#[test]
fn breakdown_measures_images_volumes_and_logs_and_the_rest_is_other() {
    let root = root_with_folders();

    let breakdown = source_with_100000_used(root.path()).breakdown().unwrap();

    let RootBreakdown {
        images_bytes,
        volumes_bytes,
        logs_bytes,
        other_bytes,
        ..
    } = breakdown;
    assert_eq!(
        (images_bytes, volumes_bytes, logs_bytes, other_bytes),
        (20_480, 4_096, 12_288, 63_136)
    );
}

#[test]
fn each_local_path_folder_is_matched_to_its_volume_by_namespace_and_claim_name() {
    let root = root_with_folders();
    let r = root.path();
    file(
        r,
        "var/lib/rancher/k3s/storage/pvc-5678_agents_workspace-agent-personal/home/.bashrc",
        2,
    );
    file(
        r,
        "var/lib/rancher/k3s/storage/pvc-5678_agents_workspace-agent-personal/repo/README.md",
        1,
    );
    // Neither is a Volume's folder: a file of its own, and a folder whose name isn't local-path's.
    file(r, "var/lib/rancher/k3s/storage/notes.txt", 1);
    file(r, "var/lib/rancher/k3s/storage/lost+found/x", 1);

    let breakdown = source_with_100000_used(r).breakdown().unwrap();

    assert_eq!(
        breakdown.volume_folders,
        vec![
            VolumeFolder {
                namespace: "agents".into(),
                claim: "workspace-agent-personal".into(),
                used_bytes: 3 * BLOCK as u64,
            },
            VolumeFolder {
                namespace: "padel-booker".into(),
                claim: "booker-data".into(),
                used_bytes: BLOCK as u64,
            },
        ]
    );
    // Every folder still counts towards what fills /.
    assert_eq!(breakdown.volumes_bytes, 6 * BLOCK as u64);
}

#[test]
fn without_a_local_path_folder_there_are_no_volume_folders() {
    let root = tempfile::tempdir().unwrap();

    let breakdown = source_with_100000_used(root.path()).breakdown().unwrap();

    assert!(breakdown.volume_folders.is_empty());
}

#[test]
fn breakdown_counts_the_space_a_sparse_file_takes_not_its_length() {
    let root = root_with_folders();
    let r = root.path();
    let image = fs::File::create(r.join("var/lib/rancher/k3s/storage/disk.img")).unwrap();
    image.set_len(1 << 30).unwrap();
    if std::os::unix::fs::MetadataExt::blocks(&image.metadata().unwrap()) * 512 >= 1 << 30 {
        eprintln!("skipped: the filesystem the tests run on doesn't make sparse files");
        return;
    }

    let breakdown = source_with_100000_used(r).breakdown().unwrap();

    // A gigabyte long, next to nothing on disk: Volumes stay far below 1 GiB and other still adds up.
    assert!(breakdown.volumes_bytes < 1 << 20, "{breakdown:?}");
    assert!(breakdown.other_bytes > 0, "{breakdown:?}");
}

#[test]
fn breakdown_does_not_follow_symlinks() {
    let root = root_with_folders();
    let r = root.path();
    std::os::unix::fs::symlink(r.join("var/lib/libvirt"), r.join("var/log/libvirt-link")).unwrap();
    std::os::unix::fs::symlink(
        r.join("var/lib/libvirt/images/haos.qcow2"),
        r.join("var/lib/rancher/k3s/storage/haos.qcow2"),
    )
    .unwrap();

    let breakdown = source_with_100000_used(r).breakdown().unwrap();

    assert_eq!(breakdown.logs_bytes, 12_288);
    assert_eq!(breakdown.volumes_bytes, 4_096);
}

#[test]
fn a_hard_linked_file_counts_once() {
    let root = root_with_folders();
    let r = root.path();
    fs::hard_link(r.join("var/log/syslog"), r.join("var/log/syslog.hardlink")).unwrap();

    assert_eq!(
        source_with_100000_used(r).breakdown().unwrap().logs_bytes,
        12_288
    );
}

#[test]
fn missing_folders_measure_zero_and_everything_used_is_other() {
    let root = tempfile::tempdir().unwrap();

    assert_eq!(
        source_with_100000_used(root.path()).breakdown().unwrap(),
        RootBreakdown {
            images_bytes: 0,
            volumes_bytes: 0,
            logs_bytes: 0,
            other_bytes: 100_000,
            volume_folders: Vec::new(),
        }
    );
}
