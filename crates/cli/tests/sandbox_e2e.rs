//! Checks that the E2E container hides the host. Run with scripts/e2e-docker.sh.

mod common;

use common::{Sandbox, assert_in_e2e_image, assert_network_isolated};
use std::fs;

/// Mount points the container may have. Docker creates `/`, `/proc`, `/dev`, `/sys` and the
/// three `/etc` files itself. `/src` holds the repo, `/cache` and `/target` hold the two
/// volumes. Any other mount comes from the host and fails the test.
const ALLOWED_MOUNTS: &[&str] = &[
    "/",
    "/etc/hosts",
    "/etc/hostname",
    "/etc/resolv.conf",
    "/src",
    "/cache",
    "/target",
];
const ALLOWED_MOUNT_TREES: &[&str] = &["/proc", "/dev", "/sys"];

#[test]
#[ignore = "runs only in the E2E container; use scripts/e2e-docker.sh"]
fn container_mounts_nothing_from_the_host_but_the_repo() {
    assert_in_e2e_image();
    assert_network_isolated();

    let mountinfo = fs::read_to_string("/proc/self/mountinfo").expect("read mountinfo");
    let mut src_options = None;
    for line in mountinfo.lines() {
        let fields: Vec<&str> = line.split(' ').collect();
        let (mount_point, options) = (fields[4], fields[5]);
        let allowed = ALLOWED_MOUNTS.contains(&mount_point)
            || ALLOWED_MOUNT_TREES
                .iter()
                .any(|tree| mount_point == *tree || mount_point.starts_with(&format!("{tree}/")));
        assert!(allowed, "unexpected mount {mount_point}\n{mountinfo}");
        if mount_point == "/src" {
            src_options = Some(options);
        }
    }
    let src_options = src_options.expect("no /src mount for the repo");
    assert!(
        src_options.split(',').any(|opt| opt == "ro"),
        "/src must be read-only, got {src_options}"
    );
}

#[test]
#[ignore = "runs only in the E2E container; use scripts/e2e-docker.sh"]
fn cli_runs_as_a_normal_user_with_an_empty_sandbox_home() {
    let sandbox = Sandbox::new("mockdog-sandbox-");
    let probe = r#"
        echo "uid=$(id -u)"
        echo "home=$HOME"
        echo "home-entries=$(ls -A "$HOME" | tr '\n' ' ')"
        if touch /src/probe 2>/dev/null; then echo "writable=/src"; fi
    "#;
    let out = sandbox
        .command("sh")
        .args(["-c", probe])
        .output()
        .expect("run sh");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let context = format!(
        "status: {}\nstdout: {stdout}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );

    assert!(out.status.success(), "{context}");
    assert!(!stdout.contains("uid=0\n"), "CLI runs as root\n{context}");
    assert!(
        stdout.contains(&format!("home={}\n", sandbox.home().display())),
        "{context}"
    );
    assert!(stdout.contains("home-entries=.config \n"), "{context}");
    assert!(!stdout.contains("writable=/src"), "{context}");
}
