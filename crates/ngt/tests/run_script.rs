//! The checkout runner must let Cargo choose and launch its build output.
#![cfg(unix)]

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("ngt-run-script-{name}-{}", std::process::id()));
        std::fs::create_dir_all(root.join("checkout with spaces/scripts")).unwrap();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/run-ngt"),
            root.join("checkout with spaces/scripts/run-ngt"),
        )
        .unwrap();
        // Cargo has already built this artifact. Its location can come from
        // Cargo config or a wrapper; the runner must not guess its path.
        symlink(env!("CARGO_BIN_EXE_ngt"), root.join("artifact")).unwrap();
        Self::script(
            &root.join("bin/cargo"),
            r#"#!/bin/sh
set -eu
command=$1
shift
case "$command" in
    build)
        while [ "$#" -gt 0 ]; do
            if [ "$1" = --target-dir ]; then
                shift
                mkdir -p "$1"
            fi
            shift
        done
        ;;
    run)
        while [ "$1" != -- ]; do shift; done
        shift
        exec "$RUN_SCRIPT_ARTIFACT" "$@"
        ;;
    *) exit 90 ;;
esac
"#,
        );
        Self { root }
    }

    fn script(path: &Path, text: &str) {
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn checkout(&self) -> PathBuf {
        self.root.join("checkout with spaces")
    }

    fn run(&self) -> Output {
        Command::new("/bin/sh")
            .arg(self.checkout().join("scripts/run-ngt"))
            // `-V`: the one line `<name> <semver>` (`--version` adds the
            // commit and the target, NEX-225).
            .args(["cached", "-V"])
            .current_dir(&self.root)
            .env_clear()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.root.join("bin").display()),
            )
            .env("RUN_SCRIPT_ARTIFACT", self.root.join("artifact"))
            .output()
            .unwrap()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn assert_version(output: &Output) {
    assert!(
        output.status.success(),
        "runner failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        format!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn a_collected_target_does_not_override_cargos_placement() {
    let sb = Sandbox::new("collected");
    symlink(
        sb.root.join("collected managed target"),
        sb.checkout().join("target"),
    )
    .unwrap();
    assert_version(&sb.run());
}

#[test]
fn cargo_launches_its_artifact_instead_of_an_old_default_binary() {
    let sb = Sandbox::new("configured");
    std::fs::create_dir_all(sb.checkout().join("target/release")).unwrap();
    Sandbox::script(
        &sb.checkout().join("target/release/ngt"),
        "#!/bin/sh\nprintf 'stale binary\\n'\n",
    );
    assert_version(&sb.run());
}
