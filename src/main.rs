//! Homelab dashboard server. Configured by environment variables:
//!
//! - `HD_LISTEN`: address to serve on (default `0.0.0.0:8080`)
//! - `HD_HOST_ROOT`: where the host is visible, read-only: `proc/`, `sys/`, and for Storage `boot/`, the k3s folders
//!   and `var/log/` are read under it, and statfs of it answers for `/` (default `/`; see ADR-0002)
//! - `HD_DB_PATH`: the SQLite file for history (default `/data/dashboard.sqlite`)
//! - `HD_SMART_FILE`: the host's SMART export, `smartctl --json --all` output that a host timer rewrites every 5
//!   minutes, for Drive Health and the SSD's Temperature (default `smart/smartctl.json` under `HD_HOST_ROOT`)
//! - `HD_LIBVIRT_SOCKET`: libvirt's read-only socket, as mounted (default `/var/run/libvirt/libvirt-sock-ro`). It must
//!   be a read-only one: a path whose file name ends in `-sock-ro`.
//! - `HD_VIRSH`: the `virsh` to run (default `virsh`, found on `PATH`)
//! - `HD_USERNAME` and `HD_PASSWORD`: the login every page and the JSON API ask for (HTTP Basic auth; `/health`
//!   stays open). Set both, from a Secret, or neither: without them the dashboard is open to anyone who reaches it
//!   (ADR-0005).

use std::env;
use std::path::PathBuf;
use std::sync::Arc;

use homelab_dashboard::clock::SystemClock;
use homelab_dashboard::sources::{
    DEFAULT_LIBVIRT_SOCKET, HostStorageSource, KubeSource, ProcMachineSource, SmartFileSource,
    Sources, VirshLibvirtSource,
};
use homelab_dashboard::store::Store;
use homelab_dashboard::{Dashboard, Login};

fn setting(name: &str, default: &str) -> String {
    env::var(name).unwrap_or_else(|_| default.to_string())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let listen = setting("HD_LISTEN", "0.0.0.0:8080");
    let host_root = PathBuf::from(setting("HD_HOST_ROOT", "/"));
    let db_path = PathBuf::from(setting("HD_DB_PATH", "/data/dashboard.sqlite"));
    let smart_file = env::var_os("HD_SMART_FILE")
        .map_or_else(|| host_root.join("smart/smartctl.json"), PathBuf::from);
    let libvirt_socket = setting("HD_LIBVIRT_SOCKET", DEFAULT_LIBVIRT_SOCKET);
    let virsh = setting("HD_VIRSH", "virsh");
    let clock = Arc::new(SystemClock);

    let store =
        Store::open(&db_path).map_err(|e| format!("cannot open {}: {e}", db_path.display()))?;
    let sources = Sources {
        machine: Arc::new(ProcMachineSource::new(&host_root)),
        kubernetes: Arc::new(KubeSource::in_cluster()),
        storage: Arc::new(HostStorageSource::new(&host_root)),
        smart: Arc::new(SmartFileSource::new(smart_file, clock.clone())),
        libvirt: Arc::new(VirshLibvirtSource::new(
            virsh,
            &libvirt_socket,
            clock.clone(),
        )?),
    };
    let app = Dashboard::new(sources, store, clock);
    let app = match login()? {
        Some(login) => app.with_login(login),
        None => {
            eprintln!("HD_USERNAME and HD_PASSWORD are not set: the dashboard has no login");
            app
        }
    };

    tokio::spawn(app.clone().run_collector());
    // Folder walks (what fills /) in a task of their own, so they never delay a collector round.
    tokio::spawn(app.clone().run_slow_measurements());

    let listener = tokio::net::TcpListener::bind(&listen).await?;
    eprintln!(
        "homelab-dashboard listening on {listen}, host root {}, history in {}, libvirt at {libvirt_socket}",
        host_root.display(),
        db_path.display()
    );
    axum::serve(listener, app.router())
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}

/// The login from `HD_USERNAME` and `HD_PASSWORD`: none when neither is set, an error when only one is.
fn login() -> Result<Option<Login>, String> {
    match (env::var("HD_USERNAME"), env::var("HD_PASSWORD")) {
        (Ok(username), Ok(password)) => Login::new(&username, &password)
            .map(Some)
            .map_err(|e| format!("HD_USERNAME and HD_PASSWORD: {e}")),
        (Err(_), Err(_)) => Ok(None),
        _ => Err("set both HD_USERNAME and HD_PASSWORD, or neither".into()),
    }
}

/// Resolve on SIGTERM (Kubernetes stopping the Pod) or Ctrl-C.
async fn shutdown() {
    let ctrl_c = async { tokio::signal::ctrl_c().await.ok() };
    #[cfg(unix)]
    let term = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("install SIGTERM handler")
            .recv()
            .await
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<Option<()>>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = term => {},
    }
}
