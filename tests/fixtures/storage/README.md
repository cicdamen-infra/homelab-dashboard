# Storage fixtures

Used by `tests/machine_storage.rs` (Seam 2). Synthetic, with numbers chosen so the expected results can be worked out
by hand. Sizes in `sys/block` count 512-byte sectors.

## Unallocated space: `sys/block`

| Entry | `size` (sectors) | Notes |
|---|---|---|
| `sda` | 1000215216 | the whole 512 GB SSD |
| `sda/sda1`, `sda/sda2` | 2201600, 4194304 | EFI and `/boot`, not LVM |
| `sda/sda3` | 960686720 | the LVM physical volume |
| `dm-0` | 209715200 (100 GiB) | `slaves/sda3`: on sda3 |
| `dm-1` | 20971520 (10 GiB) | `slaves/sda3`: on sda3 |
| `dm-2` | 4194304 | `slaves/sdb1`: on another disk, ignored |
| `sdb`, `sdb/sdb1`, `loop0` | | ignored |

Unallocated = 960686720 − 209715200 − 20971520 = 730000000 sectors × 512 = **373760000000 bytes** (about 374 GB, as on
`homelab`). On the host the `slaves/` entries are symlinks; here they are empty files, as only their names count.

## What fills `/`

The tests build this tree in a temporary root (`root_with_folders`). Each file is whole 4096-byte blocks of data, so
the disk space it takes up (what the breakdown counts, like `du`) is its length on ext4, tmpfs and 9p alike:

- `var/lib/rancher/k3s/agent/containerd/…`: 3 + 2 blocks, so images are **20480** bytes
- `var/lib/rancher/k3s/storage/…`: 1 block, **4096** bytes of Volumes, all in
  `pvc-1234_padel-booker_booker-data`. local-path names each Volume's folder `<PV name>_<namespace>_<PVC name>`; the
  folder-matching test adds `pvc-5678_agents_workspace-agent-personal` (3 blocks) and two entries that aren't a
  Volume's folder (a loose file and `lost+found`), which count towards Volumes but match no Volume
- `var/log/syslog` 2 blocks and `var/log/journal/…` 1, so logs are **12288** bytes
- `var/lib/libvirt/images/haos.qcow2`: 9 blocks, outside the measured folders

Their `SpaceReader` says `/` has 200000 bytes of which 100000 are free, so 100000 used, and other is
100000 − 20480 − 4096 − 12288 = **63136**. Symlinks, a second hard link and a 1 GiB sparse file are added by
individual tests and must not change the sums. The sparse-file test skips itself on a filesystem that can't make
sparse files (gVisor's 9p allocates every block).

Crossing into another filesystem can't be set up without mounting one, so no test covers it; the walk skips any
entry whose device differs from that of `/`.

## Filesystem space

statfs on a fixture folder answers for the real filesystem the tests run on, so those tests give the source fixed
numbers per path instead. One test calls the real statfs and checks only what holds anywhere.
